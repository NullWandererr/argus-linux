//! Linux CPU, memory, and process snapshots using the proc filesystem.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

mod devices;
mod nvidia;
use crate::{ProcessBirthMs, ProcessRow, Snapshot, SystemStats};
use devices::{DeviceCounters, Transfer};

#[derive(Clone, Copy, Default)]
struct CpuTime {
    total: u64,
    idle: u64,
    kernel: u64,
}

impl CpuTime {
    fn parse(line: &str) -> Option<(Option<u32>, Self)> {
        let mut words = line.split_whitespace();
        let suffix = words.next()?.strip_prefix("cpu")?;
        let id = if suffix.is_empty() {
            None
        } else {
            Some(suffix.parse().ok()?)
        };
        let mut ticks = [0u64; 8];
        for (slot, word) in ticks.iter_mut().zip(words) {
            *slot = word.parse().ok()?;
        }
        Some((
            id,
            Self {
                total: ticks.iter().sum(),
                idle: ticks[3] + ticks[4],
                kernel: ticks[2] + ticks[5] + ticks[6],
            },
        ))
    }

    fn load(self, previous: Self) -> Option<(f32, f32)> {
        let total = self.total.checked_sub(previous.total)?;
        if total == 0 {
            return None;
        }
        let busy = total.saturating_sub(self.idle.saturating_sub(previous.idle));
        let kernel = self.kernel.saturating_sub(previous.kernel).min(busy);
        Some((percent(busy, total), percent(kernel, total)))
    }
}

struct ProcessStat<'a> {
    name: &'a str,
    ppid: u32,
    ticks: u64,
    birth: u64,
    threads: u32,
    rss_pages: u64,
}

impl<'a> ProcessStat<'a> {
    fn parse(data: &'a str) -> Option<Self> {
        // comm can contain spaces and closing parentheses.
        let (_, after_open) = data.split_once('(')?;
        let (name, rest) = after_open.rsplit_once(')')?;
        let mut fields = rest.split_whitespace();
        let ppid = fields.nth(1)?.parse().ok()?;
        let user: u64 = fields.nth(9)?.parse().ok()?;
        let system: u64 = fields.next()?.parse().ok()?;
        let threads = fields.nth(4)?.parse().ok()?;
        let birth = fields.nth(1)?.parse().ok()?;
        let rss: i64 = fields.nth(1)?.parse().ok()?;
        Some(Self {
            name,
            ppid,
            ticks: user.saturating_add(system),
            birth,
            threads,
            rss_pages: rss.max(0) as u64,
        })
    }
}

#[derive(Default)]
struct PreviousProcess {
    birth: u64,
    ticks: u64,
    path: Option<Arc<str>>,
    disk: Option<Transfer>,
}

pub struct LinuxCollector {
    ticks_per_second: u64,
    page_size: u64,
    cpu_total: Option<CpuTime>,
    cores: BTreeMap<u32, CpuTime>,
    processes: HashMap<u32, PreviousProcess>,
    devices: DeviceCounters,
    previous_sample: Option<Instant>,
    seq: u64,
}

impl LinuxCollector {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            ticks_per_second: system_value(libc::_SC_CLK_TCK)?,
            page_size: system_value(libc::_SC_PAGESIZE)?,
            cpu_total: None,
            cores: BTreeMap::new(),
            processes: HashMap::new(),
            devices: DeviceCounters::new(),
            previous_sample: None,
            seq: 0,
        })
    }

    pub fn sample(&mut self) -> io::Result<Snapshot> {
        let proc = Path::new("/proc");
        let stat = fs::read_to_string(proc.join("stat"))?;
        let meminfo = fs::read_to_string(proc.join("meminfo"))?;
        let entries = fs::read_dir(proc)?;
        let started = Instant::now();
        let elapsed = self
            .previous_sample
            .replace(started)
            .map(|before| started.duration_since(before).as_secs_f64());
        let boot = stat
            .lines()
            .find_map(|line| line.strip_prefix("btime ")?.parse::<u64>().ok())
            .unwrap_or_default();
        let new_total = stat
            .lines()
            .find_map(|line| match CpuTime::parse(line) {
                Some((None, time)) => Some(time),
                _ => None,
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing CPU counters"))?;
        let interval = self
            .cpu_total
            .map_or(0, |previous| new_total.total.saturating_sub(previous.total));
        let (cpu, cpu_kernel) = self
            .cpu_total
            .replace(new_total)
            .and_then(|previous| new_total.load(previous))
            .unwrap_or_default();
        let cores: BTreeMap<_, _> = stat
            .lines()
            .filter_map(CpuTime::parse)
            .filter_map(|(id, time)| Some((id?, time)))
            .collect();
        let (core_load, core_kernel) = cores
            .iter()
            .map(|(id, time)| time.load(*self.cores.get(id)?))
            .map(|load| (load.map(|(busy, _)| busy), load.map(|(_, kernel)| kernel)))
            .unzip();
        let logical_cpus = cores.len() as u32;
        self.cores = cores;
        let mut previous = HashMap::with_capacity(self.processes.len());
        let mut processes = Vec::with_capacity(self.processes.len());
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let dir = entry.path();
            let Ok(bytes) = fs::read(dir.join("stat")) else {
                continue;
            };
            let data = String::from_utf8_lossy(&bytes);
            let Some(row) = ProcessStat::parse(&data) else {
                continue;
            };
            let old = self
                .processes
                .get(&pid)
                .filter(|old| old.birth == row.birth);
            let path = match old {
                Some(old) => old.path.clone(),
                None => fs::read_link(dir.join("exe"))
                    .ok()
                    .map(|path| Arc::from(path.to_string_lossy().as_ref())),
            };
            let cpu = old.map_or(0., |old| {
                percent(row.ticks.saturating_sub(old.ticks), interval)
            });
            let rss = row.rss_pages.saturating_mul(self.page_size);
            let disk = fs::read_to_string(dir.join("io"))
                .ok()
                .and_then(|io| Transfer::process(&io));
            let disk_rate = disk
                .zip(old.and_then(|previous| previous.disk))
                .zip(elapsed)
                .and_then(|((now, before), seconds)| now.rates(before, seconds));
            processes.push(ProcessRow {
                pid,
                ppid: row.ppid,
                create_time: ProcessBirthMs((boot * 1000 + self.millis(row.birth)) as i64),
                instance_key: Some(Arc::from(format!("{pid}:{}", row.birth))),
                name: Arc::from(row.name),
                path: path.clone(),
                cpu,
                cpu_time: self.millis(row.ticks),
                working_set: rss,
                threads: row.threads,
                disk_read: disk_rate.map(|rate| rate.read),
                disk_write: disk_rate.map(|rate| rate.write),
                ..ProcessRow::default()
            });
            previous.insert(
                pid,
                PreviousProcess {
                    birth: row.birth,
                    ticks: row.ticks,
                    path,
                    disk,
                },
            );
        }
        self.processes = previous;
        let mut system = SystemStats {
            cpu,
            cpu_kernel,
            cores: core_load,
            core_kernel,
            logical_cpus,
            ..memory(&meminfo)
        };
        system.uptime_ms = fs::read_to_string(proc.join("uptime"))
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
            .map_or(0, |seconds| (seconds * 1000.) as u64);
        system.finish_with_processes(None, None, &processes);
        self.seq += 1;
        let hardware = self.devices.sample(elapsed, &mut processes);
        Ok(Snapshot {
            seq: self.seq,
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
            system,
            processes,
            hardware,
            ..Snapshot::default()
        })
    }

    fn millis(&self, ticks: u64) -> u64 {
        ticks.saturating_mul(1000) / self.ticks_per_second
    }
}

fn system_value(name: libc::c_int) -> io::Result<u64> {
    // sysconf returns a positive value for the two Linux constants used here.
    let value = unsafe { libc::sysconf(name) };
    if value > 0 {
        Ok(value as u64)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn percent(part: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        100. * part.min(total) as f32 / total as f32
    }
}

fn memory(data: &str) -> SystemStats {
    let values: HashMap<_, _> = data
        .lines()
        .filter_map(|line| {
            let (field, value) = line.split_once(':')?;
            let kib = value.split_whitespace().next()?.parse::<u64>().ok()?;
            Some((field, kib.saturating_mul(1024)))
        })
        .collect();
    let get = |name| values.get(name).copied().unwrap_or_default();
    let mem_total = get("MemTotal");
    let mem_available = values
        .get("MemAvailable")
        .copied()
        .unwrap_or_else(|| get("MemFree"));
    SystemStats {
        mem_total,
        mem_used: mem_total.saturating_sub(mem_available),
        mem_available,
        cached: get("Cached"),
        commit_used: get("Committed_AS"),
        commit_limit: get("CommitLimit"),
        ..SystemStats::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{CpuTime, ProcessStat};

    #[test]
    fn parses_process_names_containing_parentheses() {
        let row = ProcessStat::parse(
            "42 (test process) name)) R 1 0 0 0 0 0 0 0 0 0 10 5 0 0 20 0 3 0 144 4096 12",
        )
        .unwrap();
        assert_eq!(row.name, "test process) name)");
        assert_eq!(
            (row.ppid, row.ticks, row.threads, row.birth, row.rss_pages),
            (1, 15, 3, 144, 12)
        );
    }

    #[test]
    fn cpu_usage_uses_counter_deltas_not_guest_ticks() {
        let (_, before) = CpuTime::parse("cpu  10 0 10 100 0 0 0 0 5 0").unwrap();
        let (_, after) = CpuTime::parse("cpu  20 0 20 180 0 0 0 0 8 0").unwrap();
        assert_eq!(after.load(before), Some((20., 10.)));
    }
}
