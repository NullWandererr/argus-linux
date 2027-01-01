use super::motion::{Clock, Mode};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use argus_core::{
    Snapshot,
    hardware::{GpuStats, GpuUtilSource},
    i18n::text,
    tr,
};
use gpui_kit::{
    component::plot::{Curve, Grid, shape::Area},
    gpui::{Background, linear_color_stop, linear_gradient},
    prelude::FluentBuilder as _,
    *,
};

use super::desktop::{Desktop, amount, duration, icon, panel, rate};
use crate::{chrome::dimension, product_theme::token};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Meter {
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

impl Meter {
    pub const ALL: [Self; 5] = [
        Self::Cpu,
        Self::Memory,
        Self::Disk,
        Self::Network,
        Self::Gpu,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Disk => "disk",
            Self::Network => "network",
            Self::Gpu => "gpu",
        }
    }

    pub fn label(self) -> String {
        text(&format!("common.resource.{}", self.key()))
    }

    pub(super) fn color(self, dark: bool) -> Hsla {
        token(
            match self {
                Self::Cpu => "cpu",
                Self::Memory => "mem",
                Self::Disk => "io",
                Self::Network => "net",
                Self::Gpu => "gpu",
            },
            dark,
        )
    }

    pub(super) fn level(self, snapshot: &Snapshot) -> Option<f64> {
        let system = &snapshot.system;
        match self {
            Self::Cpu => (snapshot.seq > 1).then_some(system.cpu as f64),
            Self::Memory => (system.mem_total > 0)
                .then(|| system.mem_used as f64 * 100. / system.mem_total as f64),
            Self::Disk => {
                let mut rates = snapshot
                    .hardware
                    .disks
                    .iter()
                    .flat_map(|disk| [disk.read, disk.write])
                    .flatten()
                    .peekable();
                rates.peek()?;
                Some(rates.sum::<u64>() as f64)
            }
            Self::Network => (!snapshot.hardware.nics.is_empty()).then(|| {
                snapshot
                    .hardware
                    .nics
                    .iter()
                    .map(|nic| nic.rx + nic.tx)
                    .sum::<u64>() as f64
            }),
            Self::Gpu => busiest_gpu(snapshot).map(|g| g.util as f64),
        }
    }

    pub(super) fn percent_axis(self) -> bool {
        !matches!(self, Self::Disk | Self::Network)
    }

    pub(super) fn reading(self, snapshot: &Snapshot) -> String {
        match self {
            Self::Memory if snapshot.system.mem_total > 0 => amount(snapshot.system.mem_used),
            _ => self
                .level(snapshot)
                .map(|load| {
                    if self.percent_axis() {
                        format!("{load:.1} %")
                    } else {
                        rate(load as u64)
                    }
                })
                .unwrap_or_else(|| "—".into()),
        }
    }

    fn context(self, snapshot: &Snapshot) -> String {
        match self {
            Self::Cpu => snapshot.hardware.cpu.name.clone(),
            Self::Memory => amount(snapshot.system.mem_total),
            Self::Disk => list_names(
                snapshot
                    .hardware
                    .disks
                    .iter()
                    .map(|disk| disk.info.model.as_str()),
            ),
            Self::Network => list_names(
                snapshot
                    .hardware
                    .nics
                    .iter()
                    .map(|nic| nic.info.name.as_str()),
            ),
            Self::Gpu => list_names(
                snapshot
                    .hardware
                    .gpus
                    .iter()
                    .map(|gpu| gpu.info.name.as_str()),
            ),
        }
    }
}

fn busiest_gpu(snapshot: &Snapshot) -> Option<&GpuStats> {
    snapshot
        .hardware
        .gpus
        .iter()
        .filter(|gpu| gpu.util_source != argus_core::hardware::GpuUtilSource::Unavailable)
        .max_by(|a, b| a.util.total_cmp(&b.util))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Device {
    pub meter: Meter,
    index: Option<usize>,
}

impl Device {
    fn all(snapshot: &Snapshot, individual: bool) -> impl Iterator<Item = Self> {
        let hw = &snapshot.hardware;
        Meter::ALL.into_iter().flat_map(move |meter| {
            let count = match meter {
                Meter::Disk if individual => hw.disks.len(),
                Meter::Network if individual => hw.nics.len(),
                Meter::Gpu => hw.gpus.len(),
                _ => 0,
            };
            (0..count.max(1)).map(move |index| Self {
                meter,
                index: (count > 0).then_some(index),
            })
        })
    }

    pub(super) fn gpu(self, s: &Snapshot) -> Option<&GpuStats> {
        if self.meter == Meter::Gpu {
            s.hardware.gpus.get(self.index?)
        } else {
            None
        }
    }

    pub(super) fn identity(self, s: &Snapshot) -> Option<&str> {
        let i = self.index?;
        match self.meter {
            Meter::Disk => Some(&s.hardware.disks.get(i)?.info.model),
            Meter::Network => Some(&s.hardware.nics.get(i)?.info.id),
            Meter::Gpu => Some(&s.hardware.gpus.get(i)?.info.id),
            _ => None,
        }
    }

    fn slot(self, s: &Snapshot) -> usize {
        let extra = 4 + s.hardware.gpus.len().max(1);
        match (self.meter, self.index) {
            (Meter::Disk, Some(i)) => extra + i,
            (Meter::Network, Some(i)) => extra + s.hardware.disks.len() + i,
            (_, i) => self.meter as usize + i.unwrap_or(0),
        }
    }

    fn label(self, s: &Snapshot) -> String {
        if self.meter == Meter::Gpu && s.hardware.gpus.len() > 1 {
            format!("{} {}", self.meter.label(), self.index.unwrap_or(0))
        } else {
            self.meter.label()
        }
    }

    fn context(self, s: &Snapshot) -> String {
        if matches!(self.meter, Meter::Disk | Meter::Network)
            && let Some(id) = self.identity(s)
        {
            return id.to_owned();
        }
        self.gpu(s)
            .map_or_else(|| self.meter.context(s), |gpu| gpu.info.name.clone())
    }

    fn reading(self, s: &Snapshot) -> String {
        if self.index.is_some() && matches!(self.meter, Meter::Disk | Meter::Network) {
            return transfer(self, s)
                .total()
                .map_or_else(|| "—".into(), |v| rate(v as u64));
        }
        if let Some(gpu) = self.gpu(s) {
            gpu_level(gpu).map_or_else(|| "—".into(), |v| format!("{v:.1} %"))
        } else {
            self.meter.reading(s)
        }
    }
}

// Allow half a refresh of scheduling jitter before displaying a separate interval.
fn slower_gpu_interval(gpu: &GpuStats, refresh_seconds: u64) -> Option<String> {
    let ms = gpu.util_sample_interval_ms?;
    (gpu.util_source == GpuUtilSource::LinuxXeGtResidency
        && ms >= refresh_seconds.saturating_mul(1500))
    .then(|| argus_view_logic::regional::decimal(ms as f64 / 1000., 1))
}

fn gpu_level(gpu: &GpuStats) -> Option<f64> {
    (gpu.util_source != argus_core::hardware::GpuUtilSource::Unavailable).then_some(gpu.util as f64)
}

fn band_reading(device: Device, s: &Snapshot) -> (String, String, String) {
    let meter = device.meter;
    let hw = &s.hardware;
    let detail = match meter {
        Meter::Cpu => {
            let temp = hw
                .cpu_sensors
                .as_ref()
                .and_then(|v| v.package_celsius.or(v.control_celsius));
            [
                hw.cpu_mhz.map(|v| format!("{:.2} GHz", v as f32 / 1000.)),
                temp.map(|v| format!("{v:.0} °C")),
                hw.power.package.map(|v| format!("{v:.0} W")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("  ")
        }
        Meter::Memory if s.system.mem_total > 0 => {
            let gib = 1024_f64.powi(3);
            return (
                format!("{:.1}", s.system.mem_used as f64 / gib),
                format!("/ {:.1} GiB", s.system.mem_total as f64 / gib),
                format!(
                    "{:.0} %",
                    100. * s.system.mem_used as f64 / s.system.mem_total as f64
                ),
            );
        }
        Meter::Disk => hw
            .disks
            .iter()
            .filter_map(|d| d.active)
            .reduce(f32::max)
            .map(|v| tr!("processes.vitals.diskActive", value = v.round() as u64))
            .unwrap_or_default(),
        Meter::Network if !hw.nics.is_empty() => tr!(
            "processes.vitals.netRates",
            received = rate(hw.nics.iter().map(|n| n.rx).sum()),
            sent = rate(hw.nics.iter().map(|n| n.tx).sum())
        ),
        Meter::Gpu => device
            .gpu(s)
            .map(|g| {
                [
                    g.temperature.map(|v| format!("{v:.0} °C")),
                    g.board_power.map(|v| format!("{v:.0} W")),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("  ")
            })
            .unwrap_or_default(),
        _ => String::new(),
    };
    let reading = device.reading(s);
    let (figure, unit) = reading.split_once(' ').unwrap_or((&reading, ""));
    (figure.to_owned(), unit.to_owned(), detail)
}

fn list_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

#[derive(Clone, Copy, Default)]
struct Transfer {
    incoming: Option<u64>,
    outgoing: Option<u64>,
}

impl Transfer {
    fn total(self) -> Option<f64> {
        Some(self.incoming? as f64 + self.outgoing? as f64)
    }
}

fn transfer(device: Device, s: &Snapshot) -> Transfer {
    match (device.meter, device.index) {
        (Meter::Disk, Some(i)) => {
            let disk = &s.hardware.disks[i];
            Transfer {
                incoming: disk.read,
                outgoing: disk.write,
            }
        }
        (Meter::Network, Some(i)) => {
            let nic = &s.hardware.nics[i];
            Transfer {
                incoming: Some(nic.rx),
                outgoing: Some(nic.tx),
            }
        }
        _ => Transfer::default(),
    }
}

struct Frame {
    time: i64,
    levels: [Option<f64>; 5],
    gpus: Vec<(String, Option<f64>)>,
    cores: Vec<Option<f32>>,
    transfers: Vec<(Meter, String, Transfer)>,
}

impl Frame {
    fn transfer(&self, meter: Meter, id: &str) -> Transfer {
        self.transfers
            .iter()
            .find(|(kind, name, _)| *kind == meter && name == id)
            .map(|(_, _, v)| *v)
            .unwrap_or_default()
    }
}

pub(super) struct Meters {
    frames: VecDeque<Frame>,
    clock: Rc<RefCell<Clock>>,
}

impl Default for Meters {
    fn default() -> Self {
        Self {
            frames: VecDeque::new(),
            clock: Rc::new(RefCell::new(Clock::new(Mode::Fluid))),
        }
    }
}
impl Meters {
    pub fn pause(&self, paused: bool) {
        self.clock.borrow_mut().set_paused(paused);
    }

    pub fn record(&mut self, snapshot: &Snapshot, seconds: u64) {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.;
        self.clock.borrow_mut().accept(
            snapshot.timestamp as f64,
            seconds as f64 * 1000.,
            Instant::now(),
            wall,
        );
        if self
            .frames
            .back()
            .is_some_and(|f| f.time > snapshot.timestamp)
        {
            self.frames.clear();
        }
        // Keep enough history for the delayed live edge, including a ten-second sampling interval.
        while self
            .frames
            .front()
            .is_some_and(|f| snapshot.timestamp - f.time > 95_000)
        {
            self.frames.pop_front();
        }
        self.frames.push_back(Frame {
            time: snapshot.timestamp,
            levels: Meter::ALL.map(|meter| meter.level(snapshot)),
            cores: snapshot.system.cores.clone(),
            transfers: Device::all(snapshot, true)
                .filter(|d| matches!(d.meter, Meter::Disk | Meter::Network))
                .filter_map(|d| {
                    Some((
                        d.meter,
                        d.identity(snapshot)?.to_owned(),
                        transfer(d, snapshot),
                    ))
                })
                .collect(),
            gpus: snapshot
                .hardware
                .gpus
                .iter()
                .map(|g| (g.info.id.clone(), gpu_level(g)))
                .collect(),
        });
    }

    pub fn count(&self, meter: Meter) -> usize {
        self.frames
            .iter()
            .filter(|f| f.levels[meter as usize].is_some())
            .count()
    }

    fn series(&self, device: Device, snapshot: &Snapshot) -> Vec<(f32, Option<f64>)> {
        let id = device.identity(snapshot);
        self.samples(|f| match (device.meter, id) {
            (Meter::Gpu, Some(id)) => f
                .gpus
                .iter()
                .find(|(name, _)| name == id)
                .and_then(|(_, level)| *level),
            (Meter::Disk | Meter::Network, Some(id)) => f.transfer(device.meter, id).total(),
            _ => f.levels[device.meter as usize],
        })
    }

    fn visible_from(&self, moving: bool, latest: i64) -> f32 {
        if moving {
            ((self.clock.borrow().end(Instant::now()) - latest as f64) / 60_000.) as f32
        } else {
            0.
        }
    }

    fn samples(&self, value: impl Fn(&Frame) -> Option<f64>) -> Vec<(f32, Option<f64>)> {
        let latest = self.frames.back().map_or(0, |f| f.time);
        self.frames
            .iter()
            .map(|f| (1. - (latest - f.time) as f32 / 60_000., value(f)))
            .collect()
    }
}

fn axis(
    meter: Meter,
    series: &[(f32, Option<f64>)],
    snapshot: &Snapshot,
    left: f32,
) -> (f64, String) {
    if meter == Meter::Memory {
        return (100., amount(snapshot.system.mem_total));
    }
    if meter.percent_axis() {
        return (100., "100 %".into());
    }
    // Retain the single point whose segment crosses the left edge.
    let first = series.partition_point(|(x, _)| *x < left).saturating_sub(1);
    let peak = series[first..]
        .iter()
        .filter_map(|(_, data)| *data)
        .fold(0., f64::max);
    let max = (peak.ceil() as u64)
        .max(1024)
        .checked_next_power_of_two()
        .unwrap_or(u64::MAX);
    (max as f64, rate(max))
}

#[cfg(test)]
mod tests {
    #[test]
    fn separate_gpu_interval_requires_a_slower_xe_measurement() {
        use argus_core::hardware::{GpuStats, GpuUtilSource};
        let shown = |source, ms, seconds| {
            let gpu = GpuStats {
                util_source: source,
                util_sample_interval_ms: ms,
                ..Default::default()
            };
            super::slower_gpu_interval(&gpu, seconds).is_some()
        };
        let xe = GpuUtilSource::LinuxXeGtResidency;
        assert!(shown(xe, Some(2030), 1));
        assert!(!shown(xe, Some(2030), 2));
        assert!(!shown(xe, Some(1060), 1));
        assert!(!shown(xe, None, 1));
        for other in [
            GpuUtilSource::LinuxSysfs,
            GpuUtilSource::LinuxDrmFdinfo,
            GpuUtilSource::Nvml,
            GpuUtilSource::Unavailable,
        ] {
            assert!(!shown(other, Some(2030), 1));
        }
    }

    use super::{Device, Meter, Meters};
    use argus_core::{
        Snapshot,
        hardware::{DiskInfo, DiskStats},
    };

    #[test]
    fn old_transfer_bursts_leave_the_visible_scale() {
        let series = [
            (-0.15, Some(300_000_000.)),
            (-0.01, Some(40_000.)),
            (0.50, Some(40_000.)),
        ];
        let scale = |left| super::axis(Meter::Disk, &series, &Snapshot::default(), left).0;
        assert_eq!(scale(-0.16), 536_870_912.);
        assert_eq!(scale(0.), 65_536.);
    }

    #[test]
    fn small_band_steps_can_share_a_bounded_frame_deadline() {
        use super::{band_period, next_band_frame};
        use std::time::{Duration, Instant};

        assert_eq!(band_period(5_000., 1280.), None);
        assert_eq!(band_period(60_000., 3840.), None);
        let period = band_period(60_000., 1280.).unwrap();
        assert_eq!(period, Duration::from_millis(50));
        assert!(period.as_secs_f64() * 256. / 60. <= 0.25);
        let now = Instant::now();
        let deadline = next_band_frame(period, now);
        assert_eq!(
            next_band_frame(period, deadline - Duration::from_millis(1)),
            deadline
        );
        assert_eq!(next_band_frame(period, deadline), deadline + period);
    }

    #[test]
    fn disk_history_follows_the_device_across_reordering_and_missing_samples() {
        let disk = |name: &str, read, write| {
            let mut info = DiskInfo::default();
            info.model = name.into();
            DiskStats {
                info: info.into(),
                read,
                write,
                ..Default::default()
            }
        };
        let mut meters = Meters::default();
        let mut snapshot = Snapshot::default();
        for disks in [
            vec![
                disk("sda", Some(11), Some(4)),
                disk("sdb", Some(80), Some(2)),
            ],
            vec![disk("sdb", Some(81), Some(3))],
            vec![disk("sdb", Some(82), Some(4)), disk("sda", None, Some(0))],
        ] {
            snapshot.hardware.disks = disks;
            snapshot.timestamp += 1000;
            meters.record(&snapshot, 1);
        }
        let selected = Device::all(&snapshot, true)
            .find(|d| d.identity(&snapshot) == Some("sda"))
            .unwrap();
        let totals: Vec<_> = meters
            .series(selected, &snapshot)
            .into_iter()
            .map(|(_, v)| v)
            .collect();
        assert_eq!(totals, [Some(15.), None, None]);
        let writes: Vec<_> = meters
            .frames
            .iter()
            .map(|f| f.transfer(Meter::Disk, "sda").outgoing)
            .collect();
        assert_eq!(writes, [Some(4), None, Some(0)]);
    }
}

// Keep the fade anchored to the card even when only part of its history is present.
fn band_gradient(color: Hsla, left: f32, right: f32) -> Background {
    const START: f32 = 0.22;
    const END: f32 = 0.66;
    let opacity = |x: f32| ((x - START) / (END - START)).clamp(0., 1.);
    if right <= left || opacity(left) == opacity(right) {
        return color.opacity(opacity(right)).into();
    }
    let position = |x: f32| ((x - left) / (right - left)).clamp(0., 1.);
    linear_gradient(
        90.,
        linear_color_stop(color.opacity(opacity(left)), position(START)),
        linear_color_stop(color.opacity(opacity(right)), position(END)),
    )
}

pub(super) fn plot(
    series: Vec<(f32, Option<f64>)>,
    max: f64,
    color: Hsla,
    grid: bool,
) -> impl IntoElement {
    draw_plot(series.into(), max, color, grid, |x| x, false)
}

fn draw_plot(
    series: Rc<[(f32, Option<f64>)]>,
    max: f64,
    color: Hsla,
    grid: bool,
    project_x: impl Fn(f32) -> f32 + Copy + 'static,
    band: bool,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            if grid {
                Grid::new()
                    .x((1..6).map(|i| px(i as f32 * width / 6.)))
                    .y((1..4).map(|i| px(i as f32 * height / 4.)))
                    .stroke(Hsla { a: 0.13, ..color })
                    .paint(&bounds, window);
            }
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for segment in series.split(|(_, y)| y.is_none()) {
                    if segment.is_empty() {
                        continue;
                    }
                    let paint = |color: Hsla| {
                        if band {
                            band_gradient(
                                color,
                                project_x(segment[0].0),
                                project_x(segment[segment.len() - 1].0),
                            )
                        } else {
                            color.into()
                        }
                    };
                    Area::new()
                        .curve(Curve::Linear)
                        .data(segment.iter().copied())
                        .x(move |&(x, value)| value.map(|_| project_x(x) * width))
                        .y0(height)
                        .y1(move |&(_, value)| {
                            value.map(|value| (1. - (value / max).clamp(0., 1.) as f32) * height)
                        })
                        .fill(paint(color.opacity(0.13)))
                        .stroke(paint(color))
                        .paint(&bounds, window);
                }
            });
        },
    )
    .size_full()
}

// The band cards share the window width equally. Use an upper bound on the width
// of one card so adding devices cannot increase the distance between paints.
fn band_period(span_ms: f64, window_width_px: f64) -> Option<Duration> {
    let card_width = (window_width_px / Meter::ALL.len() as f64).max(1.);
    let quarter_pixel_ms = 0.25 * span_ms / card_width;
    (quarter_pixel_ms >= 32.).then(|| Duration::from_millis(quarter_pixel_ms.min(50.) as u64))
}

// All cards aim for the same deadline, even when GPUI renders them separately.
fn next_band_frame(period: Duration, now: Instant) -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let elapsed = now.saturating_duration_since(*EPOCH.get_or_init(|| now));
    let remainder = (elapsed.as_nanos() % period.as_nanos()) as u64;
    now + period - Duration::from_nanos(remainder)
}

#[derive(Default)]
pub(super) struct LivePlot {
    input: Option<(u64, Device, bool, bool, bool, bool)>,
    series: Rc<[(f32, Option<f64>)]>,
    secondary: Option<Rc<[(f32, Option<f64>)]>>,
    max: f64,
    latest: i64,
    first: i64,
    clock: Option<Rc<RefCell<Clock>>>,
    grid: bool,
    timer_pending: bool,
}
impl Render for LivePlot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, device, dark, moving, paused, band) = self.input.expect("configured plot");
        let clock = self.clock.as_ref().unwrap().borrow();
        let now = Instant::now();
        let end = if moving {
            clock.end(now)
        } else {
            self.latest as f64
        };
        // Expand the initial time axis continuously between samples.
        let span_ms = if band {
            (end - self.first as f64).clamp(5_000., 60_000.)
        } else {
            60_000.
        };
        if moving && !paused && clock.moving() && self.series.len() >= 2 {
            let deadline = if band {
                let width = f32::from(window.viewport_size().width) * window.scale_factor();
                band_period(span_ms, width.into()).map(|period| next_band_frame(period, now))
            } else if self.grid {
                None
            } else {
                Some(now + Duration::from_millis(125))
            };
            if let Some(deadline) = deadline {
                if !self.timer_pending {
                    self.timer_pending = true;
                    cx.spawn(async move |this, cx| {
                        smol::Timer::at(deadline).await;
                        let _ = this.update(cx, |this, cx| {
                            this.timer_pending = false;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            } else {
                window.request_animation_frame();
            }
        }
        let scale = (60_000. / span_ms) as f32;
        let shift = ((self.latest as f64 - end) / span_ms) as f32;
        let project = move |x| 1. + (x - 1.) * scale + shift;
        div()
            .relative()
            .size_full()
            .child(draw_plot(
                self.series.clone(),
                self.max,
                device.meter.color(dark),
                self.grid,
                project,
                band,
            ))
            .when_some(self.secondary.clone(), |d, line| {
                d.child(div().absolute().inset_0().child(draw_plot(
                    line,
                    self.max,
                    secondary_color(device.meter, dark),
                    false,
                    project,
                    false,
                )))
            })
    }
}

fn secondary_color(meter: Meter, dark: bool) -> Hsla {
    if meter == Meter::Disk {
        Meter::Network.color(dark)
    } else {
        Meter::Disk.color(dark)
    }
}
impl Desktop {
    fn live_plot(
        &self,
        device: Device,
        series: Vec<(f32, Option<f64>)>,
        secondary: Option<Vec<(f32, Option<f64>)>>,
        max: f64,
        grid: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = &self.plots[if grid {
            0
        } else {
            1 + device.slot(&self.snapshot)
        }];
        let band = self.page == argus_view_logic::page::Page::Processes;
        let key = (
            self.snapshot.seq,
            device,
            self.dark,
            self.prefs.chart_motion && !cx.reduce_motion(),
            self.paused,
            band,
        );
        if view.read(cx).input != Some(key) {
            view.update(cx, |plot, cx| {
                plot.input = Some(key);
                plot.first = self
                    .meters
                    .frames
                    .front()
                    .map_or(self.snapshot.timestamp, |f| f.time);
                plot.series = series.into();
                plot.secondary = secondary.map(Into::into);
                plot.max = max;
                plot.latest = self.snapshot.timestamp;
                plot.clock = Some(self.meters.clock.clone());
                plot.grid = grid;
                cx.notify();
            });
        }
        view.clone().cached(StyleRefinement::default().size_full())
    }
    pub fn vitals(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = self.meters.visible_from(
            self.prefs.chart_motion && !cx.reduce_motion(),
            self.snapshot.timestamp,
        );
        let dark = self.dark;
        let compact = window.viewport_size().width < px(900.);
        let side_chart = window.viewport_size().width >= px(1200.);
        panel(dark)
            .flex_row()
            .min_h(px(100.))
            .flex_shrink_0()
            .overflow_hidden()
            .children(Device::all(&self.snapshot, false).map(|device| {
                let meter = device.meter;
                let series = self.meters.series(device, &self.snapshot);
                let (max, bound) = axis(meter, &series, &self.snapshot, left);
                let color = meter.color(dark);
                let (figure, unit, context) = band_reading(device, &self.snapshot);
                let tip = [device.context(&self.snapshot), context.clone()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                div()
                    .id(("vitals-meter", device.slot(&self.snapshot)))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .border_color(token("stroke", dark))
                    .when(
                        meter != Meter::Gpu
                            || device.index.unwrap_or(0) + 1 < self.snapshot.hardware.gpus.len(),
                        |d| d.border_r_1(),
                    )
                    .overflow_hidden()
                    .px_2()
                    .py_2()
                    .cursor_pointer()
                    .when(!tip.is_empty(), |d| {
                        d.tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                        })
                    })
                    .hover(|d| d.bg(token("hover", dark)))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom(px(3.))
                            .h(px(if side_chart { 61. } else { 28. }))
                            .child(self.live_plot(device, series, None, max, false, cx)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(!side_chart, |d| d.pb(px(29.)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_color(token("ink-2", dark))
                                    .child(
                                        icon(
                                            match meter {
                                                Meter::Cpu => "CpuIcon",
                                                Meter::Memory => "MemoryIcon",
                                                Meter::Disk => "DiskIcon",
                                                Meter::Network => "NetworkIcon",
                                                Meter::Gpu => "GpuIcon",
                                            },
                                            dark,
                                        )
                                        .size(px(14.))
                                        .flex_shrink_0()
                                        .text_color(color),
                                    )
                                    .child(device.label(&self.snapshot))
                                    .child(div().flex_1().h(px(1.)).bg(band_gradient(
                                        color.opacity(0.45),
                                        0.,
                                        1.,
                                    )))
                                    .child(div().text_xs().flex_shrink_0().child(bound)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(if compact { 20. } else { 28. }))
                                            .line_height(px(if compact { 25. } else { 32. }))
                                            .child(figure),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(token("ink-2", dark))
                                            .child(unit),
                                    ),
                            )
                            .when(!context.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(token("ink-2", dark))
                                        .when(side_chart, |d| d.max_w(relative(0.46)))
                                        .child(context),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.navigate(argus_view_logic::page::Page::Performance, window, cx);
                        this.show_device(device);
                        cx.notify();
                    }))
            }))
    }

    pub fn performance_page(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = self.meters.visible_from(
            self.prefs.chart_motion && !cx.reduce_motion(),
            self.snapshot.timestamp,
        );
        let dark = self.dark;
        let mut candidates = Device::all(&self.snapshot, true).filter(|d| d.meter == self.device);
        let first = candidates.next().expect("each resource has a rail entry");
        let device = candidates
            .find(|d| d.identity(&self.snapshot) == self.selected_device.as_deref())
            .unwrap_or(first);
        let meter = device.meter;
        let sidebar = div()
            .id("performance-sidebar")
            .min_h_0()
            .overflow_y_scroll()
            .w(dimension("deviceRailWidth"))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .children(Device::all(&self.snapshot, true).map(|entry| {
                let color = entry.meter.color(dark);
                let series = self.meters.series(entry, &self.snapshot);
                let (max, _) = axis(entry.meter, &series, &self.snapshot, left);
                div()
                    .id(("performance-device", entry.slot(&self.snapshot)))
                    .relative()
                    .h(px(69.))
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .rounded_md()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if device == entry {
                        token("stroke", dark)
                    } else {
                        transparent_black()
                    })
                    .when(device == entry, |d| {
                        d.bg(token("layer", dark)).child(
                            div().absolute().left_0().h_4().w(px(3.)).child(
                                self.movement.device.indicator(
                                    entry.slot(&self.snapshot),
                                    token("accent", dark),
                                    self.prefs.motion,
                                ),
                            ),
                        )
                    })
                    .hover(|d| d.bg(token("hover", dark)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(entry.label(&self.snapshot))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(token("ink-2", dark))
                                    .child(entry.context(&self.snapshot)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(token("ink-2", dark))
                                    .child(entry.reading(&self.snapshot)),
                            ),
                    )
                    .child(
                        div()
                            .w(px(77.))
                            .h(px(40.))
                            .flex_shrink_0()
                            .rounded_sm()
                            .border_1()
                            .border_color(Hsla { a: 0.45, ..color })
                            .child(self.live_plot(entry, series, None, max, false, cx)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_device(entry);
                        cx.notify();
                    }))
            }));
        let directions = match meter {
            Meter::Disk => Some(["performance.disk.read", "performance.disk.write"]),
            Meter::Network => Some(["performance.network.receive", "performance.network.send"]),
            _ => None,
        };
        let (series, secondary) = match (directions, device.identity(&self.snapshot)) {
            (Some(_), id) => (
                self.meters
                    .samples(|f| f.transfer(meter, id?).incoming.map(|v| v as f64)),
                Some(
                    self.meters
                        .samples(|f| f.transfer(meter, id?).outgoing.map(|v| v as f64)),
                ),
            ),
            _ => (self.meters.series(device, &self.snapshot), None),
        };
        let (mut max, mut bound) = axis(meter, &series, &self.snapshot, left);
        if let Some(other) = &secondary {
            let other_axis = axis(meter, other, &self.snapshot, left);
            if other_axis.0 > max {
                (max, bound) = other_axis;
            }
        }
        let color = meter.color(dark);
        let main = panel(dark)
            .id("performance-content")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_5()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(dimension("pageTitleSize"))
                            .font_weight(FontWeight::MEDIUM)
                            .child(device.label(&self.snapshot)),
                    )
                    .when(meter == Meter::Cpu, |header| {
                        header.child(
                            div()
                                .flex()
                                .items_center()
                                .p(px(2.))
                                .rounded_md()
                                .border_1()
                                .border_color(token("stroke", dark))
                                .children([false, true].map(|logical| {
                                    let name = if logical {
                                        "performance.cpu.logicalProcessors"
                                    } else {
                                        "performance.cpu.total"
                                    };
                                    div()
                                        .id(name)
                                        .px_3()
                                        .py_1()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .when(self.logical_cpu_view == logical, |d| {
                                            d.bg(token("control-checked", dark))
                                        })
                                        .hover(|d| d.bg(token("hover", dark)))
                                        .child(text(name))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.logical_cpu_view = logical;
                                            cx.notify();
                                        }))
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .truncate()
                            .text_color(token("ink-2", dark))
                            .child(device.context(&self.snapshot)),
                    ),
            )
            .when(meter != Meter::Cpu || !self.logical_cpu_view, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_4()
                        .text_color(token("ink-2", dark))
                        .when_some(directions, |row, labels| {
                            row.children(
                                [
                                    (labels[0], color),
                                    (labels[1], secondary_color(meter, dark)),
                                ]
                                .map(|(key, ink)| {
                                    div()
                                        .flex()
                                        .gap_1()
                                        .items_center()
                                        .child(div().w(px(16.)).h(px(3.)).bg(ink))
                                        .child(text(key))
                                }),
                            )
                        })
                        .when(directions.is_none(), |row| {
                            if let Some(gpu) = device.gpu(&self.snapshot)
                                && gpu.util_source == GpuUtilSource::LinuxXeGtResidency
                            {
                                return row.child(
                                    div()
                                        .id("xe-activity-legend")
                                        .child(text(
                                            "performance.gpu.utilSource.linuxXeGtResidency",
                                        ))
                                        .tooltip(|w, cx| {
                                            gpui_kit::component::tooltip::Tooltip::element(
                                                |_, _| {
                                                    div().w(px(320.)).child(text(
                                                        "performance.gpu.xeActivityHint",
                                                    ))
                                                },
                                            )
                                            .build(w, cx)
                                        }),
                                );
                            }
                            row.child(if meter == Meter::Memory {
                                text("performance.memory.usage")
                            } else if let Some(gpu) = device.gpu(&self.snapshot) {
                                match gpu.util_source {
                                    GpuUtilSource::LinuxDrmFdinfo => {
                                        text("performance.gpu.utilSource.linuxDrmFdinfo")
                                    }
                                    _ => text("performance.cpu.utilization"),
                                }
                            } else if meter.percent_axis() {
                                text("performance.cpu.utilization")
                            } else {
                                meter.label()
                            })
                        })
                        .child(div().flex_1())
                        .child(bound),
                )
                .child(
                    div()
                        .h(px(240.))
                        .flex_shrink_0()
                        .rounded_md()
                        .border_1()
                        .border_color(Hsla { a: 0.5, ..color })
                        .child(self.live_plot(device, series, secondary, max, true, cx)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_xs()
                        .text_color(token("ink-2", dark))
                        .child(tr!("performance.span.seconds", count = 60))
                        .when_some(
                            device
                                .gpu(&self.snapshot)
                                .and_then(|gpu| slower_gpu_interval(gpu, self.prefs.seconds)),
                            |row, seconds| {
                                row.child(tr!(
                                    "performance.gpu.xeSampleInterval",
                                    seconds = seconds
                                ))
                            },
                        )
                        .child("0"),
                )
            })
            .when(meter == Meter::Cpu && self.logical_cpu_view, |d| {
                d.child(self.logical_charts(color, window))
            })
            .when(
                meter == Meter::Memory && self.snapshot.system.mem_total > 0,
                |d| {
                    let s = &self.snapshot.system;
                    let used = (s.mem_used as f64 / s.mem_total as f64).clamp(0., 1.) as f32;
                    d.child(
                        div()
                            .flex()
                            .justify_between()
                            .text_xs()
                            .child(text("performance.memory.inUse"))
                            .child(text("performance.memory.available")),
                    )
                    .child(
                        div()
                            .h(px(12.))
                            .flex_shrink_0()
                            .rounded_sm()
                            .overflow_hidden()
                            .bg(color.opacity(0.18))
                            .child(div().h_full().w(relative(used)).bg(color)),
                    )
                },
            )
            .child(self.device_readings(device))
            .when_some(device.gpu(&self.snapshot), |d, gpu| {
                d.child(
                    div()
                        .id("gpu-information")
                        .cursor_pointer()
                        .self_start()
                        .text_color(token("ink-2", dark))
                        .child(format!(
                            "{} {}",
                            if self.gpu_info_open { "▾" } else { "▸" },
                            text("performance.disk.device")
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.gpu_info_open = !this.gpu_info_open;
                            cx.notify();
                        })),
                )
                .when(self.gpu_info_open, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_4()
                            .child(format!("PCI  {}", gpu.info.id))
                            .when_some(gpu.info.driver_version.as_ref(), |d, driver| {
                                d.child(format!(
                                    "{}  {driver}",
                                    text("performance.gpu.driverVersion")
                                ))
                            }),
                    )
                })
            });
        div().size_full().flex().gap_4().child(sidebar).child(main)
    }

    fn logical_charts(&self, color: Hsla, window: &Window) -> impl IntoElement {
        use argus_view_logic::model::{CoreGrid, core_grid_columns};
        let viewport = window.viewport_size();
        let rail = f32::from(dimension("deviceRailWidth"));
        let grid = CoreGrid {
            count: self.snapshot.system.cores.len(),
            width: f32::from(viewport.width) - rail - 82. - if self.prefs.side { 48. } else { 0. },
            height: (f32::from(viewport.height) * 0.45).max(140.),
            caption_width: 92.,
            short_caption_width: 92.,
            plot_width: 92.,
            plot_height: 42.,
            header_height: 22.,
            gap: 8.,
        };
        let layout = core_grid_columns(&grid, 0);
        div()
            .grid()
            .grid_cols(layout.columns as u16)
            .gap_2()
            .children(
                self.snapshot
                    .system
                    .cores
                    .iter()
                    .enumerate()
                    .map(|(index, current)| {
                        let series = self.meters.samples(|frame| {
                            frame.cores.get(index).copied().flatten().map(f64::from)
                        });
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .text_xs()
                                    .child(format!("CPU {index}"))
                                    .child(
                                        current.map_or_else(|| "—".into(), |v| format!("{v:.0} %")),
                                    ),
                            )
                            .child(
                                div()
                                    .h(px(42.))
                                    .border_1()
                                    .border_color(color.opacity(0.45))
                                    .child(plot(series, 100., color, false)),
                            )
                    }),
            )
    }

    fn device_readings(&self, device: Device) -> impl IntoElement {
        let meter = device.meter;
        let s = &self.snapshot.system;
        let usage = || {
            (
                text("performance.cpu.utilization"),
                meter.reading(&self.snapshot),
            )
        };
        let values = match meter {
            Meter::Cpu => vec![
                usage(),
                (
                    text("performance.cpu.processes"),
                    s.process_count.to_string(),
                ),
                (text("performance.cpu.threads"), s.thread_count.to_string()),
                (
                    text("performance.cpu.logicalProcessors"),
                    s.logical_cpus.to_string(),
                ),
                (text("performance.cpu.uptime"), duration(s.uptime_ms)),
            ],
            Meter::Memory => vec![
                (text("performance.memory.usage"), amount(s.mem_used)),
                (
                    text("performance.memory.available"),
                    amount(s.mem_available),
                ),
                (text("performance.memory.cached"), amount(s.cached)),
                (
                    text("performance.memory.committed"),
                    format!("{} / {}", amount(s.commit_used), amount(s.commit_limit)),
                ),
            ],
            Meter::Disk | Meter::Network => {
                let pair = transfer(device, &self.snapshot);
                let keys = if meter == Meter::Disk {
                    ["performance.disk.readSpeed", "performance.disk.writeSpeed"]
                } else {
                    ["performance.network.receive", "performance.network.send"]
                };
                let mut values: Vec<_> = keys
                    .into_iter()
                    .zip([pair.incoming, pair.outgoing])
                    .map(|(key, v)| (text(key), v.map_or_else(|| "—".into(), rate)))
                    .collect();
                if meter == Meter::Disk
                    && let Some(i) = device.index
                {
                    values.push((
                        text("performance.disk.activeTime"),
                        self.snapshot.hardware.disks[i]
                            .active
                            .map_or_else(|| "—".into(), |v| format!("{v:.1} %")),
                    ));
                }
                values
            }
            Meter::Gpu => device
                .gpu(&self.snapshot)
                .into_iter()
                .flat_map(|gpu| {
                    let mut values = vec![(
                        gpu.info.name.clone(),
                        if gpu.util_source == argus_core::hardware::GpuUtilSource::Unavailable {
                            "—".to_owned()
                        } else {
                            format!("{:.1} %", gpu.util)
                        },
                    )];
                    if gpu.info.dedicated_total > 0 {
                        values.push((
                            text("performance.gpu.dedicatedMemory"),
                            format!(
                                "{} / {}",
                                amount(gpu.dedicated_used),
                                amount(gpu.info.dedicated_total)
                            ),
                        ));
                    }
                    if let Some(t) = gpu.temperature {
                        values.push((text("performance.gpu.temperature"), format!("{t:.0} °C")));
                    }
                    if let Some(p) = gpu.board_power {
                        values.push((text("performance.gpu.power"), format!("{p:.1} W")));
                    }
                    if let Some(f) = gpu.clock_mhz {
                        values.push((text("performance.gpu.coreClock"), format!("{f:.0} MHz")));
                    }
                    values
                })
                .collect(),
        };
        let dark = self.dark;
        div()
            .flex()
            .flex_wrap()
            .gap_4()
            .pt_2()
            .when(values.is_empty(), |d| d.child("—"))
            .children(values.into_iter().map(|(label, value)| {
                div()
                    .min_w(px(125.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_color(token("ink-2", dark)).child(label))
                    .child(div().text_size(dimension("metricSize")).child(value))
            }))
    }
}
