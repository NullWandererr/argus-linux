//! Linux CPU, memory, and process snapshots using the proc filesystem.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

mod devices;
mod intel;
mod task_tree;
pub use task_tree::TaskTree;
mod nvidia;
mod xe;
use crate::{ProcessBirthMs, ProcessRow, Snapshot, SystemStats};
use devices::{DeviceCounters, Transfer};

#[derive(Clone, Copy, Default)]
struct CpuTime {
    busy: u64,
    idle: u64,
    iowait: u64,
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
                busy: ticks[0] + ticks[1] + ticks[2] + ticks[5] + ticks[6] + ticks[7],
                idle: ticks[3],
                iowait: ticks[4],
                kernel: ticks[2] + ticks[5] + ticks[6],
            },
        ))
    }

    fn load(self, previous: Self) -> Option<(f32, f32, u64)> {
        let busy = self.busy.checked_sub(previous.busy)?;
        let idle = self.idle.checked_sub(previous.idle)?;
        // Linux may revise iowait down. It must not cancel work or idle time
        // observed in the other counters, including the process CPU denominator.
        let total = busy + idle + self.iowait.saturating_sub(previous.iowait);
        if total == 0 {
            return None;
        }
        let kernel = self.kernel.saturating_sub(previous.kernel).min(busy);
        Some((percent(busy, total), percent(kernel, total), total))
    }
}

struct ProcessStat<'a> {
    name: &'a str,
    flags: u64,
    state: &'a str,
    ppid: u32,
    ticks: u64,
    birth: u64,
    threads: u32,
    rss_pages: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EndTaskAccess {
    Available,
    Protected,
    Denied,
    #[default]
    Unavailable,
}

impl<'a> ProcessStat<'a> {
    fn end_task_access(&self, pid: u32) -> EndTaskAccess {
        const PF_KTHREAD: u64 = 0x0020_0000;
        if pid <= 1 || pid == std::process::id() || self.flags & PF_KTHREAD != 0 {
            return EndTaskAccess::Protected;
        }
        if matches!(self.state, "Z" | "X" | "x") {
            return EndTaskAccess::Unavailable;
        }
        // Signal zero checks the caller's permission without delivering a signal.
        if unsafe { libc::kill(pid as i32, 0) } == 0 {
            EndTaskAccess::Available
        } else if io::Error::last_os_error().kind() == io::ErrorKind::PermissionDenied {
            EndTaskAccess::Denied
        } else {
            EndTaskAccess::Unavailable
        }
    }

    fn instance_key(&self, pid: u32) -> String {
        format!("{pid}:{}", self.birth)
    }

    fn parse(data: &'a str) -> Option<Self> {
        // comm can contain spaces and closing parentheses.
        let (_, after_open) = data.split_once('(')?;
        let (name, rest) = after_open.rsplit_once(')')?;
        let mut fields = rest.split_whitespace();
        let state = fields.next()?;
        let ppid = fields.next()?.parse().ok()?;
        let flags = fields.nth(4)?.parse().ok()?;
        let user: u64 = fields.nth(4)?.parse().ok()?;
        let system: u64 = fields.next()?.parse().ok()?;
        let threads = fields.nth(4)?.parse().ok()?;
        let birth = fields.nth(1)?.parse().ok()?;
        let rss: i64 = fields.nth(1)?.parse().ok()?;
        Some(Self {
            name,
            flags,
            state,
            ppid,
            ticks: user.saturating_add(system),
            birth,
            threads,
            rss_pages: rss.max(0) as u64,
        })
    }
}

/// Request termination of the exact process instance displayed in a Linux snapshot.
pub fn terminate_task(pid: u32, expected_key: &str) -> io::Result<()> {
    signal_task(&open_task(pid, expected_key)?.0)
}

fn open_task(pid: u32, expected_key: &str) -> io::Result<(OwnedFd, u32)> {
    if pid <= 1 || pid == std::process::id() {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    }
    let pid = i32::try_from(pid).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // Bind the signal target before checking /proc, so PID reuse cannot redirect it.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // pidfd_open returned a new descriptor owned by this invocation.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    let stat = fs::read(format!("/proc/{pid}/stat"))?;
    let stat = String::from_utf8_lossy(&stat);
    let task =
        ProcessStat::parse(&stat).ok_or_else(|| io::Error::from_raw_os_error(libc::ESRCH))?;
    if task.instance_key(pid as u32) != expected_key {
        return Err(io::Error::from_raw_os_error(libc::ESRCH));
    }
    match task.end_task_access(pid as u32) {
        EndTaskAccess::Available => {}
        EndTaskAccess::Unavailable => return Err(io::Error::from_raw_os_error(libc::ESRCH)),
        _ => return Err(io::Error::from_raw_os_error(libc::EPERM)),
    }
    Ok((fd, task.ppid))
}

fn signal_task(fd: &OwnedFd) -> io::Result<()> {
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            libc::SIGTERM,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// Flatpak creates per-instance systemd scopes. Other app and terminal scopes
// do not identify their children as the same application.
fn flatpak_scope_id(groups: &str) -> Option<String> {
    let path = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
    path.split('/').rev().find_map(|part| {
        let scope = part.strip_prefix("app-flatpak-")?.strip_suffix(".scope")?;
        let (id, instance) = scope.rsplit_once('-')?;
        let id = id.replace(r"\x2d", "-");
        (id.contains('.')
            && !instance.is_empty()
            && instance.bytes().all(|c| c.is_ascii_digit())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-')))
        .then(|| format!("flatpak:{id}"))
    })
}

#[derive(Default)]
struct PreviousProcess {
    birth: u64,
    ticks: u64,
    path: Option<Arc<str>>,
    flatpak: Option<Arc<str>>,
    disk: Option<(Transfer, Instant)>,
}

pub struct LinuxCollector {
    ticks_per_second: u64,
    page_size: u64,
    cpu_total: Option<CpuTime>,
    cores: BTreeMap<u32, CpuTime>,
    processes: HashMap<u32, PreviousProcess>,
    devices: DeviceCounters,
    previous_boot_ticks: Option<u64>,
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
            previous_boot_ticks: None,
            seq: 0,
        })
    }

    pub fn sample(&mut self) -> io::Result<Snapshot> {
        let proc = Path::new("/proc");
        let stat = fs::read_to_string(proc.join("stat"))?;
        let meminfo = fs::read_to_string(proc.join("meminfo"))?;
        let entries = fs::read_dir(proc)?;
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
        // Process start times use the boot clock, including time spent suspended.
        let mut boot_time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let uptime = (unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut boot_time) } == 0)
            .then(|| std::time::Duration::new(boot_time.tv_sec as u64, boot_time.tv_nsec as u32));
        let boot_ticks = uptime.map(|time| {
            (time.as_nanos() * u128::from(self.ticks_per_second) / 1_000_000_000) as u64
        });
        let previous_boot_ticks = std::mem::replace(&mut self.previous_boot_ticks, boot_ticks);
        let (cpu, cpu_kernel, interval) = self
            .cpu_total
            .replace(new_total)
            .and_then(|previous| new_total.load(previous))
            .unwrap_or_default();
        let cores: BTreeMap<_, _> = stat
            .lines()
            .filter_map(CpuTime::parse)
            .filter_map(|(id, time)| Some((id?, time)))
            .collect();
        // Keep the CPU number as the index even while a lower-numbered CPU is offline.
        let slots = cores.last_key_value().map_or(0, |(&id, _)| id as usize + 1);
        let mut core_load = vec![None; slots];
        let mut core_kernel = vec![None; slots];
        for (&id, time) in &cores {
            if let Some((busy, kernel, _)) = self.cores.get(&id).and_then(|old| time.load(*old)) {
                core_load[id as usize] = Some(busy);
                core_kernel[id as usize] = Some(kernel);
            }
        }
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
            // execve preserves the PID and birth time but can replace the executable.
            let link = fs::read_link(dir.join("exe")).ok();
            let path: Option<Arc<str>> = link
                .as_deref()
                .and_then(|path| executable_name(&dir, path))
                .map(|name| {
                    old.and_then(|p| p.path.as_ref())
                        .filter(|path| path.as_ref() == name)
                        .cloned()
                        .unwrap_or_else(|| Arc::from(name))
                });
            let flatpak = match old {
                Some(prev) if prev.path == path => prev.flatpak.clone(),
                _ => fs::read_to_string(dir.join("cgroup"))
                    .ok()
                    .and_then(|groups| flatpak_scope_id(&groups).map(Arc::from)),
            };
            let cpu = percent(
                process_tick_delta(
                    row.ticks,
                    row.birth,
                    old.map(|p| p.ticks),
                    previous_boot_ticks,
                ),
                interval,
            );
            let rss = row.rss_pages.saturating_mul(self.page_size);
            let disk = fs::read_to_string(dir.join("io"))
                .ok()
                .and_then(|io| Transfer::process(&io))
                .map(|counts| (counts, Instant::now()));
            let disk_rate = disk.zip(old.and_then(|previous| previous.disk)).and_then(
                |((now, at), (before, previous_at))| {
                    now.rates(before, (at - previous_at).as_secs_f64())
                },
            );
            processes.push(ProcessRow {
                pid,
                end_task_access: row.end_task_access(pid),
                ppid: row.ppid,
                create_time: ProcessBirthMs((boot * 1000 + self.millis(row.birth)) as i64),
                instance_key: Some(Arc::from(row.instance_key(pid))),
                name: Arc::from(row.name),
                path: path.clone(),
                app_id: flatpak.clone(),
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
                    flatpak,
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
        system.uptime_ms = uptime.map_or(0, |time| time.as_millis() as u64);
        system.finish_with_processes(None, None, &processes);
        self.seq += 1;
        let hardware = self.devices.sample(&mut processes);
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

// Only interpret the kernel's suffix when it is not part of the actual filename.
fn executable_name<'a>(proc_dir: &Path, link: &'a Path) -> Option<&'a str> {
    use std::os::unix::fs::MetadataExt;
    let name = link.to_str()?;
    let Some(original) = name.strip_suffix(" (deleted)") else {
        return Some(name);
    };
    let Ok(running) = fs::metadata(proc_dir.join("exe")) else {
        return Some(name);
    };
    if running.nlink() == 0 {
        return Some(original);
    }
    // A hard-linked executable may still have another name after this one was removed.
    let Ok(relative) = link.strip_prefix("/") else {
        return Some(name);
    };
    match fs::metadata(proc_dir.join("root").join(relative)) {
        Ok(file) if (file.dev(), file.ino()) != (running.dev(), running.ino()) => Some(original),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(original),
        _ => Some(name),
    }
}

fn process_tick_delta(ticks: u64, birth: u64, old: Option<u64>, since: Option<u64>) -> u64 {
    match old {
        Some(previous) => ticks.saturating_sub(previous),
        // A birth in the same clock tick as the baseline has ambiguous ordering.
        None if since.is_some_and(|baseline| birth > baseline) => ticks,
        None => 0,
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
    use super::{CpuTime, ProcessStat, process_tick_delta};

    #[test]
    fn new_process_counts_only_ticks_known_to_be_in_the_interval() {
        assert_eq!(process_tick_delta(30, 501, None, Some(500)), 30);
        assert_eq!(process_tick_delta(30, 500, None, Some(500)), 0);
        assert_eq!(process_tick_delta(30, 450, None, Some(500)), 0);
        assert_eq!(process_tick_delta(30, 501, None, None), 0);
        assert_eq!(process_tick_delta(30, 450, Some(20), Some(500)), 10);
    }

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
    fn falling_iowait_does_not_cancel_elapsed_busy_or_idle_ticks() {
        let (_, before) = CpuTime::parse("cpu  10 0 10 100 30 0 0 0").unwrap();
        let (_, after) = CpuTime::parse("cpu  25 0 15 120 10 0 0 0").unwrap();
        assert_eq!(after.load(before), Some((50., 12.5, 40)));
    }

    #[test]
    fn cpu_usage_uses_counter_deltas_not_guest_ticks() {
        let (_, before) = CpuTime::parse("cpu  10 0 10 100 0 0 0 0 5 0").unwrap();
        let (_, after) = CpuTime::parse("cpu  20 0 20 180 0 0 0 0 8 0").unwrap();
        assert_eq!(after.load(before), Some((20., 10., 100)));
    }
}
