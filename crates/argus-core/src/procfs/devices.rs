//! Device counters exposed by Linux without opening the devices themselves.

use std::{collections::HashMap, fs, path::Path, sync::Arc};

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
    disks: HashMap<String, DiskCounters>,
    net: HashMap<String, Transfer>,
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
            disks: HashMap::new(),
            net: HashMap::new(),
        }
    }

    pub(super) fn sample(
        &mut self,
        elapsed: Option<f64>,
        processes: &mut [crate::ProcessRow],
    ) -> Hardware {
        let mut disks = Vec::new();
        let mut next_disks = HashMap::new();
        if let Ok(data) = fs::read_to_string("/proc/diskstats") {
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
        Hardware {
            cpu: self.cpu.clone(),
            disks,
            nics,
            gpus: gpu_usage(processes),
            ..Hardware::default()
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

fn gpu_usage(processes: &mut [crate::ProcessRow]) -> Vec<GpuStats> {
    let Ok(cards) = fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut nvml = None;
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
            let model = format!("{} ({name})", driver.as_deref().unwrap_or(&id));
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
            if matches!(runtime.trim(), "active" | "unsupported") {
                if let Some(util) = fs::read_to_string(device.join("gpu_busy_percent"))
                    .ok()
                    .and_then(|s| s.trim().parse::<f32>().ok())
                    .filter(|v| (0. ..=100.).contains(v))
                {
                    gpu.util = util;
                    gpu.util_source = GpuUtilSource::LinuxSysfs;
                }
                if vendor.trim() == "0x10de"
                    && driver.as_deref() == Some("nvidia")
                    && let Some(session) = nvml
                        .get_or_insert_with(super::nvidia::Session::open)
                        .as_ref()
                {
                    session.read(&id, &mut gpu, processes);
                }
            }
            Some(gpu)
        })
        .collect();
    gpus.sort_by(|a, b| a.info.id.cmp(&b.info.id));
    gpus
}
