//! Intel GPU model names and engine time reported for visible i915 DRM clients.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::ProcessRow;

#[derive(Default)]
pub(super) struct IntelGpus {
    models: HashMap<u16, String>,
    descriptors: Vec<(PathBuf, PathBuf)>,
    discovered: Option<Instant>,
    previous: Clients,
}

#[derive(Clone, Copy)]
struct Engine {
    busy_ns: u64,
    capacity: u64,
    at: Instant,
}

type Client = (String, u64);
type Engines = HashMap<String, Engine>;
type Clients = HashMap<Client, Engines>;

impl IntelGpus {
    pub(super) fn model(&mut self, device: &Path) -> String {
        let id = fs::read_to_string(device.join("device"))
            .ok()
            .and_then(|s| u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok());
        let Some(id) = id else {
            return "Intel GPU".into();
        };
        self.models
            .entry(id)
            .or_insert_with(|| {
                [
                    "/usr/share/hwdata/pci.ids",
                    "/usr/share/misc/pci.ids",
                    "/usr/share/pci.ids",
                ]
                .into_iter()
                .find_map(|path| {
                    let db = fs::read(path).ok()?;
                    pci_name(&String::from_utf8_lossy(&db), id)
                })
                .unwrap_or_else(|| format!("Intel GPU (8086:{id:04x})"))
            })
            .clone()
    }

    pub(super) fn utilization(
        &mut self,
        processes: &[ProcessRow],
        devices: &[String],
    ) -> HashMap<String, f32> {
        if devices.is_empty() {
            self.discovered = None;
            self.descriptors.clear();
            self.previous.clear();
            return HashMap::new();
        }
        let now = Instant::now();
        if self
            .discovered
            .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(5))
        {
            self.descriptors.clear();
            for p in processes {
                let root = PathBuf::from(format!("/proc/{}", p.pid));
                let Ok(fds) = fs::read_dir(root.join("fd")) else {
                    continue;
                };
                for fd in fds.flatten() {
                    if fs::read_link(fd.path()).is_ok_and(|link| link.starts_with("/dev/dri")) {
                        self.descriptors
                            .push((fd.path(), root.join("fdinfo").join(fd.file_name())));
                    }
                }
            }
            self.discovered = Some(now);
        }
        let records = self.descriptors.iter().filter_map(|(fd, info)| {
            // An fd number can be recycled between discovery passes.
            if fs::read_link(fd).ok()?.starts_with("/dev/dri") {
                fs::read_to_string(info).ok()
            } else {
                None
            }
        });
        let current = visible_clients(records, devices, Instant::now());
        engine_rates(&mut self.previous, current)
    }
}

fn pci_name(database: &str, id: u16) -> Option<String> {
    let mut intel = false;
    for line in database.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            if intel {
                break;
            }
            intel = line.split_whitespace().next() == Some("8086");
        } else if intel
            && !line.starts_with("\t\t")
            && let Some((key, value)) = line[1..].split_once(char::is_whitespace)
            && u16::from_str_radix(key, 16) == Ok(id)
            && !value.trim().is_empty()
        {
            let model = value.trim();
            return Some(
                if model.starts_with("Intel ") || model.starts_with("Intel(") {
                    model.into()
                } else {
                    format!("Intel {model}")
                },
            );
        }
    }
    None
}

fn fdinfo(data: &str, at: Instant) -> Option<(Client, Engines)> {
    let mut driver = None;
    let mut pci = None;
    let mut id = None;
    let mut busy = HashMap::new();
    let mut capacities = HashMap::new();
    for line in data.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "drm-driver" => driver = Some(value),
            "drm-pdev" => pci = Some(value),
            "drm-client-id" => id = value.parse::<u64>().ok(),
            _ => {
                if let Some(engine) = key.strip_prefix("drm-engine-capacity-") {
                    capacities.insert(engine, value.parse::<u64>().unwrap_or(0));
                } else if let Some(engine) = key.strip_prefix("drm-engine-") {
                    let mut fields = value.split_whitespace();
                    if let Some(ns) = fields.next().and_then(|t| t.parse::<u64>().ok())
                        && fields.next() == Some("ns")
                        && fields.next().is_none()
                    {
                        busy.insert(engine, ns);
                    }
                }
            }
        }
    }
    if driver != Some("i915") {
        return None;
    }
    let mut engines = Engines::new();
    for (name, busy_ns) in busy {
        let capacity = capacities.get(name).copied().unwrap_or(1);
        if capacity > 0 && !name.is_empty() {
            engines.insert(
                name.into(),
                Engine {
                    busy_ns,
                    capacity,
                    at,
                },
            );
        }
    }
    (!engines.is_empty()).then_some(((pci?.to_owned(), id?), engines))
}

// A DRM file can be duplicated or shared across processes. Count the client once per PCI device.
fn visible_clients(
    records: impl Iterator<Item = String>,
    devices: &[String],
    at: Instant,
) -> Clients {
    let mut clients = Clients::new();
    for record in records {
        if let Some((key, engines)) = fdinfo(&record, at)
            && devices.contains(&key.0)
        {
            clients.entry(key).or_insert(engines);
        }
    }
    clients
}

fn engine_rates(previous: &mut Clients, mut current: Clients) -> HashMap<String, f32> {
    let mut totals: HashMap<(&str, &str), f64> = HashMap::new();
    let mut incomplete = HashSet::new();
    for (client, engines) in &mut current {
        let Some(old) = previous.get(client) else {
            continue;
        };
        for (name, value) in engines {
            let Some(before) = old.get(name).filter(|e| e.capacity == value.capacity) else {
                continue;
            };
            let Some(delta) = value.busy_ns.checked_sub(before.busy_ns) else {
                // DRM permits small regressions. Keep the high-water mark and its time.
                *value = *before;
                // Other engines can be idle while this unreadable engine is the busiest.
                incomplete.insert(client.0.as_str());
                continue;
            };
            let elapsed = value.at.duration_since(before.at).as_secs_f64();
            if elapsed > 0. {
                *totals.entry((&client.0, name)).or_default() +=
                    delta as f64 / (elapsed * 1e9) / value.capacity as f64 * 100.;
            }
        }
    }
    let mut rates: HashMap<String, f32> = HashMap::new();
    for ((pci, _), total) in totals {
        if incomplete.contains(pci) {
            continue;
        }
        let peak = rates.entry(pci.into()).or_default();
        *peak = peak.max(total.min(100.) as f32);
    }
    *previous = current;
    rates
}

#[cfg(test)]
mod tests {
    use super::*;

    const PCI: &str = "0000:00:02.0";

    fn record(pci: &str, id: u64, counters: &str) -> String {
        format!("drm-driver:\ti915\ndrm-pdev:\t{pci}\ndrm-client-id:\t{id}\n{counters}")
    }

    fn sample(at: Instant, rows: &[(&str, u64, &str)]) -> Clients {
        let records = rows
            .iter()
            .map(|&(pci, id, fields)| record(pci, id, fields));
        visible_clients(records, &[PCI.to_owned(), "0000:03:00.0".to_owned()], at)
    }

    #[test]
    fn pci_lookup_matches_intel_device_without_confusing_subsystems() {
        let database = "1234  Other\n\t1912  Other GPU\n8086  Intel\n\t1234  Intel GPU\n\t\t1912  Subsystem\n\t1912  HD Graphics 530\n9999  Other\n\t0000  Other\n";
        assert_eq!(
            pci_name(database, 0x1912).as_deref(),
            Some("Intel HD Graphics 530")
        );
        assert_eq!(pci_name(database, 0x1234).as_deref(), Some("Intel GPU"));
        assert!(pci_name(database, 0).is_none());
    }

    #[test]
    fn accepts_only_identified_i915_clients_and_valid_engine_times() {
        let at = Instant::now();
        let data = record(
            PCI,
            12,
            "drm-engine-render: 75\tns\ndrm-engine-copy: 55 cycles\ndrm-engine-video: 30 ns\ndrm-engine-capacity-video: 0",
        );
        let (key, engines) = fdinfo(&data, at).unwrap();
        assert_eq!(key, (PCI.into(), 12));
        assert_eq!(engines.len(), 1);
        assert_eq!(engines["render"].busy_ns, 75);
        for bad in [
            data.replace("i915", "amdgpu"),
            data.replace("drm-pdev:", "other:"),
            data.replace("drm-client-id:", "other:"),
            data.replace("75\tns", "75 us"),
        ] {
            assert!(fdinfo(&bad, at).is_none());
        }
    }

    #[test]
    fn counts_shared_clients_once_and_selects_busiest_engine_per_adapter() {
        let at = Instant::now();
        let other = "0000:03:00.0";
        let zero = "drm-engine-render: 0 ns\ndrm-engine-copy: 0 ns\ndrm-engine-capacity-copy: 2";
        let a = "drm-engine-render: 200000000 ns\ndrm-engine-copy: 800000000 ns\ndrm-engine-capacity-copy: 2";
        let b =
            "drm-engine-render: 300000000 ns\ndrm-engine-copy: 0 ns\ndrm-engine-capacity-copy: 2";
        let mut previous = Clients::new();
        assert!(
            engine_rates(
                &mut previous,
                sample(at, &[(PCI, 1, zero), (PCI, 2, zero), (other, 1, zero)])
            )
            .is_empty()
        );
        let next = at + Duration::from_secs(1);
        let rates = engine_rates(
            &mut previous,
            sample(
                next,
                &[(PCI, 1, a), (PCI, 1, a), (PCI, 2, b), (other, 1, a)],
            ),
        );
        assert_eq!(rates[PCI], 50.);
        assert_eq!(rates[other], 40.);
        let idle = engine_rates(
            &mut previous,
            sample(next + Duration::from_secs(1), &[(PCI, 1, a)]),
        );
        assert_eq!(idle[PCI], 0.);
        assert!(!idle.contains_key(other));
    }

    #[test]
    fn regression_on_one_of_four_engines_does_not_report_idle() {
        let start = Instant::now();
        let other = "0000:03:00.0";
        let mut previous = Clients::new();
        for (t, ns, expected) in [
            (0, 100000000, None),
            (1, 90000000, None),
            (2, 300000000, Some(10.)),
        ] {
            let fields = format!(
                "drm-engine-render: {ns} ns\ndrm-engine-copy: 0 ns\ndrm-engine-video: 0 ns\ndrm-engine-video-enhance: 0 ns"
            );
            let rates = engine_rates(
                &mut previous,
                sample(
                    start + Duration::from_secs(t),
                    &[(PCI, 1, &fields), (other, 2, "drm-engine-copy: 0 ns")],
                ),
            );
            assert_eq!(rates.get(PCI).copied(), expected);
            if t > 0 {
                assert_eq!(rates.get(other), Some(&0.));
            }
        }
    }

    #[test]
    fn counter_regression_preserves_high_water_and_missing_clients_reset_baseline() {
        let start = Instant::now();
        let mut previous = Clients::new();
        for (t, ns, expected) in [
            (0, 100000000, None),
            (1, 90000000, None),
            (2, 300000000, Some(10.)),
            (3, 3_000_000_000u64, Some(100.)),
        ] {
            let fields = format!("drm-engine-render: {ns} ns");
            let rates = engine_rates(
                &mut previous,
                sample(start + Duration::from_secs(t), &[(PCI, 1, &fields)]),
            );
            assert_eq!(rates.get(PCI).copied(), expected);
        }
        assert!(engine_rates(&mut previous, Clients::new()).is_empty());
        assert!(
            engine_rates(
                &mut previous,
                sample(
                    start + Duration::from_secs(5),
                    &[(PCI, 1, "drm-engine-render: 0 ns")]
                )
            )
            .is_empty()
        );
    }
}
