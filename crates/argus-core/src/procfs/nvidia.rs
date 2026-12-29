//! Read telemetry through the NVML library shipped with the active NVIDIA driver.
use crate::{
    ProcessRow,
    gpu_process::GpuEngineUsage,
    hardware::{GpuPowerSource, GpuStats, GpuUtilSource},
};
use libloading::Library;
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    sync::{Arc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

type Device = *mut c_void;
type Status = i32;
type Lifecycle = unsafe extern "C" fn() -> Status;
type Handle = unsafe extern "C" fn(*const c_char, *mut Device) -> Status;
type Get<T> = unsafe extern "C" fn(Device, *mut T) -> Status;
type GetKind = unsafe extern "C" fn(Device, u32, *mut u32) -> Status;
type Name = unsafe extern "C" fn(Device, *mut c_char, u32) -> Status;
type Driver = unsafe extern "C" fn(*mut c_char, u32) -> Status;
type Samples = unsafe extern "C" fn(Device, *mut Sample, *mut u32, u64) -> Status;

// These structures match the unversioned C calls below (bytes, percent, microseconds).
#[repr(C)]
#[derive(Default)]
struct Util {
    gpu: u32,
    memory: u32,
}
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sample {
    pid: u32,
    time: u64,
    sm: u32,
    memory: u32,
    encoder: u32,
    decoder: u32,
}

struct Api {
    init: Lifecycle,
    shutdown: Lifecycle,
    by_pci: Handle,
    name: Name,
    driver: Driver,
    usage: Get<Util>,
    memory: Get<Memory>,
    temperature: GetKind,
    clock: GetKind,
    power: Get<u32>,
    samples: Option<Samples>,
    _library: Library,
}
impl Api {
    fn load() -> Option<Self> {
        // All symbols use NVML's C ABI. Keep the library loaded while any pointer is in use.
        unsafe {
            let lib = Library::new("libnvidia-ml.so.1").ok()?;
            Some(Self {
                init: *lib.get(b"nvmlInit_v2\0").ok()?,
                shutdown: *lib.get(b"nvmlShutdown\0").ok()?,
                by_pci: *lib.get(b"nvmlDeviceGetHandleByPciBusId_v2\0").ok()?,
                name: *lib.get(b"nvmlDeviceGetName\0").ok()?,
                driver: *lib.get(b"nvmlSystemGetDriverVersion\0").ok()?,
                usage: *lib.get(b"nvmlDeviceGetUtilizationRates\0").ok()?,
                memory: *lib.get(b"nvmlDeviceGetMemoryInfo\0").ok()?,
                temperature: *lib.get(b"nvmlDeviceGetTemperature\0").ok()?,
                clock: *lib.get(b"nvmlDeviceGetClockInfo\0").ok()?,
                power: *lib.get(b"nvmlDeviceGetPowerUsage\0").ok()?,
                samples: lib
                    .get::<Samples>(b"nvmlDeviceGetProcessUtilization\0")
                    .ok()
                    .map(|s| *s),
                _library: lib,
            })
        }
    }
}
pub(super) struct Session(&'static Api);
impl Session {
    pub fn open() -> Option<Self> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        let api = API.get_or_init(Api::load).as_ref()?;
        (unsafe { (api.init)() } == 0)
            .then_some(())
            .map(|_| Self(api))
    }
    pub fn read(&self, pci: &str, gpu: &mut GpuStats, processes: &mut [ProcessRow]) -> bool {
        let Ok(address) = CString::new(pci) else {
            return false;
        };
        let mut dev = std::ptr::null_mut();
        let api = self.0;
        if unsafe { (api.by_pci)(address.as_ptr(), &mut dev) } != 0 || dev.is_null() {
            return false;
        }
        let string = |fill: &dyn Fn(*mut c_char, u32) -> Status| {
            let mut buf = [0u8; 96];
            (fill(buf.as_mut_ptr().cast(), buf.len() as u32) == 0)
                .then(|| {
                    CStr::from_bytes_until_nul(&buf)
                        .ok()
                        .map(|s| s.to_string_lossy().into_owned())
                })
                .flatten()
        };
        let info = Arc::make_mut(&mut gpu.info);
        if let Some(name) = string(&|buf, len| unsafe { (api.name)(dev, buf, len) }) {
            info.name = name;
        }
        info.driver_version = string(&|buf, len| unsafe { (api.driver)(buf, len) });
        let mut mem = Memory::default();
        if unsafe { (api.memory)(dev, &mut mem) } == 0 && mem.total > 0 && mem.used <= mem.total {
            info.dedicated_total = mem.total;
            gpu.dedicated_used = mem.used;
        }
        let mut util = Util::default();
        if unsafe { (api.usage)(dev, &mut util) } == 0 && util.gpu <= 100 {
            gpu.util = util.gpu as f32;
            gpu.util_source = GpuUtilSource::Nvml;
        }
        let mut value = 0;
        if unsafe { (api.temperature)(dev, 0, &mut value) } == 0 {
            gpu.temperature = Some(value as f32);
        }
        if unsafe { (api.clock)(dev, 0, &mut value) } == 0 {
            gpu.clock_mhz = Some(value as f32);
        }
        if unsafe { (api.power)(dev, &mut value) } == 0 {
            gpu.board_power = Some(value as f32 / 1000.);
            gpu.power_source = Some(GpuPowerSource::Nvml);
        }
        if let Some(query) = api.samples {
            process_usage(query, dev, pci, processes);
        }
        true
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        unsafe { (self.0.shutdown)() };
    }
}

fn process_usage(query: Samples, dev: Device, id: &str, processes: &mut [ProcessRow]) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64;
    let since = now.saturating_sub(2_000_000);
    let mut buffer = vec![Sample::default(); 64];
    let mut count = buffer.len() as u32;
    let mut status = unsafe { query(dev, buffer.as_mut_ptr(), &mut count, since) };
    if status == 7 && count <= 65_536 && count as usize > buffer.len() {
        buffer.resize(count as usize, Sample::default());
        status = unsafe { query(dev, buffer.as_mut_ptr(), &mut count, since) };
    }
    if status != 0 {
        return;
    }
    let mut latest = HashMap::<u32, Sample>::new();
    for s in buffer
        .into_iter()
        .take(count as usize)
        .filter(|s| s.time >= since && s.time <= now && s.sm <= 100)
    {
        let row = latest.entry(s.pid).or_insert(s);
        if row.time < s.time {
            *row = s;
        }
    }
    if latest.is_empty() {
        return;
    }
    let engine_id: Arc<str> = format!("pci:{id}:sm").into();
    let name: Arc<str> = format!("{id} · SM").into();
    for p in processes {
        if let Some(sample) = latest.get(&p.pid)
            && (sample.time / 1000) as i64 >= p.create_time.0
        {
            record_engine(p, &engine_id, &name, sample.sm as f32);
        }
    }
}

fn record_engine(p: &mut ProcessRow, id: &Arc<str>, name: &Arc<str>, util: f32) {
    p.gpu_engines.push(GpuEngineUsage {
        id: id.clone(),
        name: name.clone(),
        util,
    });
    if p.gpu_engine.is_none() || util > p.gpu {
        p.gpu = util;
        p.gpu_engine = Some(name.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::{ProcessRow, record_engine};

    #[test]
    fn keeps_both_adapters_for_group_totals_and_the_busiest_for_the_process() {
        let mut p = ProcessRow::default();
        for (pci, util) in [("0000:01:00.0", 70.), ("0000:02:00.0", 30.)] {
            record_engine(
                &mut p,
                &format!("pci:{pci}:sm").into(),
                &format!("{pci} · SM").into(),
                util,
            );
        }
        assert_eq!(p.gpu, 70.);
        assert_eq!(p.gpu_engine.as_deref(), Some("0000:01:00.0 · SM"));
        let engines: Vec<_> = p
            .gpu_engines
            .iter()
            .map(|e| (e.id.as_ref(), e.util))
            .collect();
        assert_eq!(
            engines,
            [("pci:0000:01:00.0:sm", 70.), ("pci:0000:02:00.0:sm", 30.)]
        );
    }
}
