//! Estimate activity from time spent outside RC6/MC6 by the busiest Intel Xe GT.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    path::Path,
    time::{Duration, Instant},
};

type Residency = BTreeMap<(u32, u32), u64>;

#[derive(Default)]
pub(super) struct GtActivity {
    previous: Option<(Instant, Residency)>,
    suspended_ms: Option<u64>,
    last_limited_poll: Option<Instant>,
    reading: Option<(f32, Duration)>,
}

impl GtActivity {
    // The caller only keeps this sampler for an awake, present Xe adapter.
    pub(super) fn sample(&mut self, device: &Path, now: Instant) -> Option<(f32, Duration)> {
        let power = device.join("power");
        // The adapter might have slept and resumed between polls.
        let suspended = read_ms(&power.join("runtime_suspended_time"));
        if self.suspended_ms != suspended {
            *self = Self::default();
            self.suspended_ms = suspended;
        }

        // Reading residency takes a runtime-PM reference in xe. After the initial
        // pair, leave an autosuspend window between reads on managed devices.
        if let Some(last) = self.last_limited_poll
            && fs::read_to_string(power.join("control")).is_ok_and(|s| s.trim() == "auto")
            && let Some(delay) = read_ms(&power.join("autosuspend_delay_ms"))
            && now.saturating_duration_since(last)
                < Duration::from_millis(delay).saturating_add(Duration::from_secs(1))
        {
            return self.reading;
        }

        let current = read_residency(device);
        let previous = self.previous.take();
        self.reading = match (&previous, &current) {
            (Some((at, before)), Some(after)) => {
                let elapsed = now.saturating_duration_since(*at);
                busiest_gt(before, after, elapsed).map(|percent| (percent, elapsed))
            }
            _ => None,
        };
        self.last_limited_poll = (previous.is_some() || current.is_none()).then_some(now);
        self.previous = current.map(|reading| (now, reading));
        self.reading
    }
}

fn read_ms(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn index(name: &OsStr, prefix: &str) -> Option<u32> {
    let digits = name.to_str()?.strip_prefix(prefix)?;
    if !digits.as_bytes().first()?.is_ascii_digit() {
        return None;
    }
    digits.parse().ok()
}

fn read_residency(device: &Path) -> Option<Residency> {
    let mut readings = Residency::new();
    for tile in fs::read_dir(device).ok()? {
        let tile = tile.ok()?;
        let Some(tile_id) = index(&tile.file_name(), "tile") else {
            continue;
        };
        for gt in fs::read_dir(tile.path()).ok()? {
            let gt = gt.ok()?;
            let Some(gt_id) = index(&gt.file_name(), "gt") else {
                continue;
            };
            let ms = read_ms(&gt.path().join("gtidle/idle_residency_ms"))?;
            readings.insert((tile_id, gt_id), ms);
        }
    }
    (!readings.is_empty()).then_some(readings)
}

fn busiest_gt(before: &Residency, after: &Residency, elapsed: Duration) -> Option<f32> {
    let ms = elapsed.as_secs_f64() * 1000.0;
    if ms < 1.0 || after.is_empty() || before.keys().ne(after.keys()) {
        return None;
    }
    let mut busiest = 0.0_f64;
    for (&old_idle, &new_idle) in before.values().zip(after.values()) {
        let delta = new_idle.checked_sub(old_idle)? as f64;
        // The counters have millisecond resolution and are read sequentially.
        if delta > ms + 2.0 {
            return None;
        }
        busiest = busiest.max((1.0 - delta / ms) * 100.0);
    }
    Some(busiest as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_matching_gts_over_the_real_interval() {
        let start = Residency::from([((0, 0), 800), ((0, 1), 200), ((1, 0), 90)]);
        let dt = Duration::from_millis(250);
        let sample = |delta: [u64; 3]| {
            let mut end = start.clone();
            for (counter, ms) in end.values_mut().zip(delta) {
                *counter += ms;
            }
            busiest_gt(&start, &end, dt)
        };
        assert_eq!(sample([225, 75, 250]), Some(70.0));
        assert_eq!(sample([250, 251, 252]), Some(0.0));
        assert_eq!(sample([250, 250, 253]), None);
        assert_eq!(sample([0, 100, 200]), Some(100.0));
        assert_eq!(sample([30, 20, 500]), None);
        assert_eq!(busiest_gt(&start, &start, Duration::ZERO), None);
        assert_eq!(busiest_gt(&Residency::new(), &Residency::new(), dt), None);

        let mut changed = start.clone();
        changed.insert((0, 0), 799);
        assert_eq!(busiest_gt(&start, &changed, dt), None);
        changed.remove(&(0, 0));
        assert_eq!(busiest_gt(&start, &changed, dt), None);
        changed.insert((1, 1), 800);
        assert_eq!(busiest_gt(&start, &changed, dt), None);
    }
}
