//! Device counters exposed by Linux without opening the devices themselves.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use crate::hardware::{
    CpuInfo, DiskInfo, DiskStats, GpuInfo, GpuStats, GpuUtilSource, Hardware, NicInfo, NicStats,
};

#[derive(Clone, Copy)]
pub(super) struct Transfer {
    pub read: u64,
    pub write: u64,
}

impl Transfer {
    pub(super) fn process(data: &str) -> Option<Self> {
        let value = |field: &str| {
            data.lines()
                .find_map(|line| line.strip_prefix(field)?.trim().parse().ok())
        };
        Some(Self {
            read: value("read_bytes:")?,
            write: value("write_bytes:")?,
        })
    }

    pub(super) fn rates(self, before: Self, seconds: f64) -> Option<Self> {
        if seconds <= 0. {
            return None;
        }
        Some(Self {
            read: (self.read.checked_sub(before.read)? as f64 / seconds) as u64,
            write: (self.write.checked_sub(before.write)? as f64 / seconds) as u64,
        })
    }
}

struct DiskCounters {
    transfer: Transfer,
    busy_ms: u64,
}

pub(super) struct DeviceCounters {
    cpu: Arc<CpuInfo>,
    sensors: CpuReadings,
    disks: HashMap<String, DiskCounters>,
    net: HashMap<String, Transfer>,
    disks_at: Option<Instant>,
    net_at: Option<Instant>,
    nvml: Option<super::nvidia::Session>,
    intel: super::intel::IntelGpus,
    xe: HashMap<String, super::xe::GtActivity>,
}

impl DeviceCounters {
    pub(super) fn new() -> Self {
        let mut cpu = CpuInfo::default();
        if let Ok(data) = fs::read_to_string("/proc/cpuinfo") {
            cpu.name = data
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    matches!(key.trim(), "model name" | "Hardware").then(|| value.trim().to_owned())
                })
                .unwrap_or_default();
        }
        Self {
            cpu: Arc::new(cpu),
            sensors: CpuReadings::discover(),
            disks: HashMap::new(),
            net: HashMap::new(),
            disks_at: None,
            net_at: None,
            nvml: None,
            intel: super::intel::IntelGpus::default(),
            xe: HashMap::new(),
        }
    }

    pub(super) fn sample(&mut self, processes: &mut [crate::ProcessRow]) -> Hardware {
        let mut disks = Vec::new();
        let mut next_disks = HashMap::new();
        if let Ok(data) = fs::read_to_string("/proc/diskstats") {
            let now = Instant::now();
            let elapsed = self
                .disks_at
                .replace(now)
                .map(|old| (now - old).as_secs_f64());
            for line in data.lines() {
                let Some((name, counters)) = disk_line(line) else {
                    continue;
                };
                let block = Path::new("/sys/class/block").join(name);
                // Whole disks only. Partition, dm, loop and RAM-disk counters overlap.
                if !block.join("device").exists() || block.join("partition").exists() {
                    continue;
                }
                let before = self.disks.get(name).zip(elapsed);
                let transfer = before
                    .and_then(|(old, seconds)| counters.transfer.rates(old.transfer, seconds));
                let active = before.and_then(|(old, seconds)| {
                    (seconds > 0.).then_some(
                        (counters.busy_ms.checked_sub(old.busy_ms)? as f64 / (seconds * 10.))
                            .min(100.) as f32,
                    )
                });
                disks.push(DiskStats {
                    info: Arc::new(DiskInfo {
                        model: name.into(),
                        ..DiskInfo::default()
                    }),
                    active,
                    read: transfer.map(|rate| rate.read),
                    write: transfer.map(|rate| rate.write),
                    ..DiskStats::default()
                });
                next_disks.insert(name.into(), counters);
            }
        }
        self.disks = next_disks;

        let mut nics = Vec::new();
        let mut next_net = HashMap::new();
        if let Ok(data) = fs::read_to_string("/proc/net/dev") {
            let now = Instant::now();
            let elapsed = self
                .net_at
                .replace(now)
                .map(|old| (now - old).as_secs_f64());
            for (name, counts) in data.lines().filter_map(network_line) {
                if name == "lo" {
                    continue;
                }
                // Physical interfaces avoid counting a tunnel and its uplink twice.
                if !Path::new("/sys/class/net")
                    .join(name)
                    .join("device")
                    .exists()
                {
                    continue;
                }
                let rate = self
                    .net
                    .get(name)
                    .zip(elapsed)
                    .and_then(|(&old, seconds)| counts.rates(old, seconds));
                if let Some(rate) = rate {
                    nics.push(NicStats {
                        info: Arc::new(NicInfo {
                            id: name.into(),
                            name: name.into(),
                            ..NicInfo::default()
                        }),
                        rx: rate.read,
                        tx: rate.write,
                    });
                }
                next_net.insert(name.into(), counts);
            }
        }
        self.net = next_net;
        let mut hw = Hardware {
            cpu: self.cpu.clone(),
            disks,
            nics,
            gpus: gpu_usage(
                processes,
                &mut self.nvml,
                &mut self.intel,
                &mut self.xe,
                Path::new("/sys/class/drm"),
            ),
            ..Hardware::default()
        };
        self.sensors.sample(&mut hw);
        hw
    }
}

#[derive(Default)]
struct CpuReadings {
    clocks: Vec<PathBuf>,
    package_temp: Vec<PathBuf>,
    control_temp: Vec<PathBuf>,
    socket_energy: Vec<PathBuf>,
    last_energy: Option<(u64, Instant)>,
}

impl CpuReadings {
    fn discover() -> Self {
        let mut inputs = Self::default();
        for policy in fs::read_dir("/sys/devices/system/cpu/cpufreq")
            .into_iter()
            .flatten()
            .flatten()
        {
            if policy.file_name().to_string_lossy().starts_with("policy") {
                inputs.clocks.push(policy.path().join("scaling_cur_freq"));
            }
        }
        for chip in fs::read_dir("/sys/class/hwmon")
            .into_iter()
            .flatten()
            .flatten()
        {
            let dir = chip.path();
            let driver = fs::read_to_string(dir.join("name")).unwrap_or_default();
            if !matches!(driver.trim(), "coretemp" | "k10temp" | "zenergy") {
                continue;
            }
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let Some(stem) = name.to_str().and_then(|n| n.strip_suffix("_label")) else {
                    continue;
                };
                let label = fs::read_to_string(entry.path()).unwrap_or_default();
                let target = match (driver.trim(), label.trim()) {
                    ("coretemp", s) if s.starts_with("Package id ") => &mut inputs.package_temp,
                    ("k10temp", "Tdie") => &mut inputs.package_temp,
                    ("k10temp", "Tctl") => &mut inputs.control_temp,
                    ("zenergy", s) if s.starts_with("Esocket") => &mut inputs.socket_energy,
                    _ => continue,
                };
                target.push(dir.join(format!("{stem}_input")));
            }
        }
        inputs
    }

    fn sample(&mut self, hw: &mut Hardware) {
        use crate::hardware::{CpuSensors, SensorState};
        let read = |p: &PathBuf| fs::read_to_string(p).ok();
        let mut khz = self
            .clocks
            .iter()
            .filter_map(|p| read(p)?.trim().parse::<u64>().ok())
            .filter(|v| *v > 0)
            .peekable();
        if khz.peek().is_some() {
            let (total, count) = khz.fold((0, 0), |(sum, n), v| (sum + v, n + 1));
            hw.cpu_mhz = Some((total / (count * 1000)) as u32);
        }
        let hottest = |paths: &[PathBuf]| {
            paths
                .iter()
                .filter_map(|p| read(p)?.trim().parse::<i32>().ok())
                .max()
                .map(|v| v as f32 / 1000.)
        };
        let package_celsius = hottest(&self.package_temp);
        let control_celsius = hottest(&self.control_temp);
        if package_celsius.is_some() || control_celsius.is_some() {
            hw.cpu_sensors = Some(CpuSensors {
                state: SensorState::Ready,
                package_celsius,
                control_celsius,
                ..Default::default()
            });
        }
        if !self.socket_energy.is_empty() {
            let current = self
                .socket_energy
                .iter()
                .map(|p| read(p)?.trim().parse::<u64>().ok())
                .sum::<Option<u64>>();
            let at = Instant::now();
            let previous =
                std::mem::replace(&mut self.last_energy, current.map(|value| (value, at)));
            if let (Some(now), Some((last, before))) = (current, previous) {
                let seconds = (at - before).as_secs_f64();
                if seconds > 0. {
                    hw.power.package = now
                        .checked_sub(last)
                        .map(|uj| (uj as f64 / (1_000_000. * seconds)) as f32);
                }
            }
        }
    }
}

fn disk_line(line: &str) -> Option<(&str, DiskCounters)> {
    let mut fields = line.split_whitespace();
    let name = fields.nth(2)?;
    let sectors_read = fields.nth(2)?.parse::<u64>().ok()?;
    let sectors_written = fields.nth(3)?.parse::<u64>().ok()?;
    let busy_ms = fields.nth(2)?.parse::<u64>().ok()?;
    Some((
        name,
        DiskCounters {
            transfer: Transfer {
                read: sectors_read.saturating_mul(512),
                write: sectors_written.saturating_mul(512),
            },
            busy_ms,
        },
    ))
}

fn network_line(line: &str) -> Option<(&str, Transfer)> {
    let (name, counters) = line.split_once(':')?;
    let mut values = counters.split_whitespace();
    Some((
        name.trim(),
        Transfer {
            read: values.next()?.parse().ok()?,
            write: values.nth(7)?.parse().ok()?,
        },
    ))
}

fn amd_model(device: &Path) -> Option<String> {
    static NAMES: std::sync::OnceLock<HashMap<(u16, u16), String>> = std::sync::OnceLock::new();
    let number = |file| {
        let value = fs::read_to_string(device.join(file)).ok()?;
        u16::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok()
    };
    let key = (number("device")?, number("revision")?);
    NAMES
        .get_or_init(|| {
            fs::read_to_string("/usr/share/libdrm/amdgpu.ids")
                .unwrap_or_default()
                .lines()
                .filter_map(|line| {
                    let mut fields = line.splitn(3, ',').map(str::trim);
                    let device = u16::from_str_radix(fields.next()?, 16).ok()?;
                    let revision = u16::from_str_radix(fields.next()?, 16).ok()?;
                    Some(((device, revision), fields.next()?.to_owned()))
                })
                .collect()
        })
        .get(&key)
        .cloned()
}

fn persistent_nvml(power_control: &str, driver_power: &str) -> bool {
    power_control.trim() == "on"
        || driver_power
            .lines()
            .filter_map(|line| line.split_once(':'))
            .any(|(key, value)| {
                key.trim() == "Runtime D3 status"
                    && matches!(
                        value.trim(),
                        "Not supported" | "Disabled" | "Disabled by default"
                    )
            })
}

fn gpu_usage(
    processes: &mut [crate::ProcessRow],
    cached: &mut Option<super::nvidia::Session>,
    intel: &mut super::intel::IntelGpus,
    xe: &mut HashMap<String, super::xe::GtActivity>,
    drm: &Path,
) -> Vec<GpuStats> {
    let mut previous_xe = std::mem::take(xe);
    let Ok(cards) = fs::read_dir(drm) else {
        *cached = None;
        intel.utilization(processes, &[]);
        return Vec::new();
    };
    let mut nvml = cached.take().map(Some);
    let mut can_retain = true;
    let mut active_nvidia = false;
    let mut intel_clients = Vec::new();
    let mut gpus: Vec<_> = cards
        .flatten()
        .filter_map(|card| {
            let name = card.file_name().into_string().ok()?;
            name.strip_prefix("card")?.parse::<u32>().ok()?;
            let device = fs::canonicalize(card.path().join("device")).ok()?;
            let id = device.file_name()?.to_str()?.to_owned();
            let vendor = fs::read_to_string(device.join("vendor")).unwrap_or_default();
            let driver = fs::read_link(device.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            let model = if vendor.trim() == "0x8086" {
                intel.model(&device)
            } else if vendor.trim() == "0x1002" {
                amd_model(&device).unwrap_or_else(|| format!("AMD ({name})"))
            } else {
                format!("{} ({name})", driver.as_deref().unwrap_or(&id))
            };
            let runtime =
                fs::read_to_string(device.join("power/runtime_status")).unwrap_or_default();
            let mut gpu = GpuStats {
                info: Arc::new(GpuInfo {
                    id: id.clone(),
                    name: model,
                    ..Default::default()
                }),
                util_source: GpuUtilSource::Unavailable,
                low_power: runtime.trim() == "suspended",
                ..Default::default()
            };
            let awake = matches!(runtime.trim(), "active" | "unsupported");
            let nvidia = vendor.trim() == "0x10de" && driver.as_deref() == Some("nvidia");
            if nvidia {
                active_nvidia |= awake;
                // An open NVML handle can keep a hybrid laptop awake. Only retain it when
                // every NVIDIA adapter explicitly rules out runtime power management.
                can_retain &= awake
                    && persistent_nvml(
                        &fs::read_to_string(device.join("power/control")).unwrap_or_default(),
                        &fs::read_to_string(format!("/proc/driver/nvidia/gpus/{id}/power"))
                            .unwrap_or_default(),
                    );
            }
            if awake {
                if let Some(util) = fs::read_to_string(device.join("gpu_busy_percent"))
                    .ok()
                    .and_then(|s| s.trim().parse::<f32>().ok())
                    .filter(|v| (0. ..=100.).contains(v))
                {
                    gpu.util = util;
                    gpu.util_source = GpuUtilSource::LinuxSysfs;
                } else if vendor.trim() == "0x8086" && driver.as_deref() == Some("i915") {
                    intel_clients.push(id.clone());
                } else if vendor.trim() == "0x8086" && driver.as_deref() == Some("xe") {
                    let mut activity = previous_xe.remove(&id).unwrap_or_default();
                    if let Some((rate, elapsed)) = activity.sample(&device, Instant::now()) {
                        gpu.util = rate;
                        gpu.util_sample_interval_ms = u64::try_from(elapsed.as_millis()).ok();
                        gpu.util_source = GpuUtilSource::LinuxXeGtResidency;
                    }
                    xe.insert(id.clone(), activity);
                }
                if nvidia
                    && let Some(session) = nvml
                        .get_or_insert_with(super::nvidia::Session::open)
                        .as_ref()
                {
                    can_retain &= session.read(&id, &mut gpu, processes);
                }
            }
            Some(gpu)
        })
        .collect();
    if can_retain && active_nvidia {
        *cached = nvml.flatten();
    }
    let rates = intel.utilization(processes, &intel_clients);
    for gpu in &mut gpus {
        if let Some(&rate) = rates.get(&gpu.info.id) {
            gpu.util = rate;
            gpu.util_source = GpuUtilSource::LinuxDrmFdinfo;
        }
    }
    gpus.sort_by(|a, b| a.info.id.cmp(&b.info.id));
    gpus
}

#[cfg(test)]
mod tests {
    use super::persistent_nvml;

    #[test]
    fn nvml_retention_allows_sleeping_and_unknown_hardware_to_power_down() {
        for status in [
            "Enabled (fine-grained)",
            "Enabled (coarse-grained)",
            "Unknown",
            "",
        ] {
            assert!(!persistent_nvml(
                "auto",
                &format!("Runtime D3 status: {status}")
            ));
        }
        assert!(persistent_nvml("on", ""));
        assert!(persistent_nvml(
            "auto",
            "Runtime D3 status:          Not supported\n"
        ));
        assert!(persistent_nvml(
            "auto",
            "Runtime D3 status: Disabled by default\n"
        ));
    }
}

#[cfg(test)]
mod xe_tests {
    use super::*;
    use std::{
        os::unix::fs::symlink,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn xe_samples_follow_the_pci_device_power_state_and_counter_availability() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("argus-xe-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let card = root.join("card2");
        let device = root.join("0000:00:02.0");
        let gt = device.join("tile0/gt0/gtidle");
        let counter = gt.join("idle_residency_ms");
        fs::create_dir(&card).unwrap();
        fs::create_dir_all(&gt).unwrap();
        fs::create_dir(device.join("power")).unwrap();
        symlink(&device, card.join("device")).unwrap();
        symlink("/sys/bus/pci/drivers/xe", device.join("driver")).unwrap();
        fs::write(device.join("vendor"), "0x8086\n").unwrap();
        fs::write(device.join("power/runtime_status"), "active\n").unwrap();
        fs::write(&counter, "10\n").unwrap();
        let mut nvml = None;
        let mut intel = super::super::intel::IntelGpus::default();
        let mut xe = HashMap::new();
        let mut sample = || gpu_usage(&mut [], &mut nvml, &mut intel, &mut xe, &root).remove(0);
        assert_eq!(sample().util_source, GpuUtilSource::Unavailable);
        std::thread::sleep(Duration::from_millis(5));
        let gpu = sample();
        assert_eq!(gpu.info.id, "0000:00:02.0");
        assert_eq!(gpu.util_source, GpuUtilSource::LinuxXeGtResidency);
        assert_eq!(gpu.util, 100.0);
        assert!(gpu.util_sample_interval_ms.is_some_and(|ms| ms >= 5));

        fs::write(device.join("power/runtime_status"), "suspended").unwrap();
        let gpu = sample();
        assert!(gpu.low_power);
        assert_eq!(gpu.util_sample_interval_ms, None);
        assert_eq!(gpu.util_source, GpuUtilSource::Unavailable);
        fs::write(device.join("power/runtime_status"), "active").unwrap();
        assert_eq!(sample().util_source, GpuUtilSource::Unavailable);
        fs::write(&counter, "not a counter").unwrap();
        assert_eq!(sample().util_source, GpuUtilSource::Unavailable);
        fs::remove_file(&counter).unwrap();
        assert_eq!(sample().util_source, GpuUtilSource::Unavailable);
        fs::write(&counter, "20").unwrap();
        assert_eq!(sample().util_source, GpuUtilSource::Unavailable);

        fs::write(device.join("gpu_busy_percent"), "27").unwrap();
        let gpu = sample();
        assert_eq!(gpu.util_source, GpuUtilSource::LinuxSysfs);
        assert_eq!(gpu.util, 27.0);
        assert_eq!(gpu.util_sample_interval_ms, None);
        fs::remove_file(device.join("gpu_busy_percent")).unwrap();
        assert_eq!(sample().util_source, GpuUtilSource::Unavailable);

        let mut activity = super::super::xe::GtActivity::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        fs::write(device.join("power/control"), "auto").unwrap();
        fs::write(device.join("power/autosuspend_delay_ms"), "1000").unwrap();
        fs::write(device.join("power/runtime_suspended_time"), "19").unwrap();
        assert_eq!(activity.sample(&device, at(0)), None);
        fs::write(&counter, "70").unwrap();
        assert_eq!(
            activity.sample(&device, at(250)),
            Some((80.0, Duration::from_millis(250)))
        );
        fs::remove_file(&counter).unwrap();
        assert_eq!(
            activity.sample(&device, at(500)),
            Some((80.0, Duration::from_millis(250)))
        );
        fs::write(&counter, "1195").unwrap();
        assert_eq!(
            activity.sample(&device, at(2500)),
            Some((50.0, Duration::from_millis(2250)))
        );
        assert_eq!(
            activity.sample(&device, at(2525)),
            Some((50.0, Duration::from_millis(2250)))
        );
        fs::write(&counter, "75").unwrap();
        fs::write(device.join("power/runtime_suspended_time"), "1000").unwrap();
        assert_eq!(activity.sample(&device, at(2550)), None);
        fs::write(&counter, "175").unwrap();
        assert_eq!(
            activity.sample(&device, at(2650)),
            Some((0.0, Duration::from_millis(100)))
        );
        fs::write(&counter, "10").unwrap();
        assert_eq!(activity.sample(&device, at(4650)), None);
        fs::write(&counter, "1010").unwrap();
        assert_eq!(
            activity.sample(&device, at(6650)),
            Some((50.0, Duration::from_secs(2)))
        );
        fs::remove_file(&counter).unwrap();
        assert_eq!(activity.sample(&device, at(8650)), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
