use super::motion::{Clock, Mode};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use argus_core::{Snapshot, hardware::GpuStats, i18n::text, tr};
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
    gpu_index: usize,
}

impl Device {
    fn all(snapshot: &Snapshot) -> impl Iterator<Item = Self> {
        let count = snapshot.hardware.gpus.len().max(1);
        Meter::ALL.into_iter().flat_map(move |meter| {
            (0..if meter == Meter::Gpu { count } else { 1 })
                .map(move |gpu_index| Self { meter, gpu_index })
        })
    }

    pub(super) fn gpu(self, s: &Snapshot) -> Option<&GpuStats> {
        if self.meter == Meter::Gpu {
            s.hardware.gpus.get(self.gpu_index)
        } else {
            None
        }
    }

    fn slot(self) -> usize {
        self.meter as usize + self.gpu_index
    }

    fn label(self, s: &Snapshot) -> String {
        if self.meter == Meter::Gpu && s.hardware.gpus.len() > 1 {
            format!("{} {}", self.meter.label(), self.gpu_index)
        } else {
            self.meter.label()
        }
    }

    fn context(self, s: &Snapshot) -> String {
        self.gpu(s)
            .map_or_else(|| self.meter.context(s), |gpu| gpu.info.name.clone())
    }

    fn reading(self, s: &Snapshot) -> String {
        if let Some(gpu) = self.gpu(s) {
            gpu_level(gpu).map_or_else(|| "—".into(), |v| format!("{v:.1} %"))
        } else {
            self.meter.reading(s)
        }
    }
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

type Frame = (i64, [Option<f64>; 5], Vec<(String, Option<f64>)>);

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
        if self.frames.back().is_some_and(|f| f.0 > snapshot.timestamp) {
            self.frames.clear();
        }
        // Keep enough history for the delayed live edge, including a ten-second sampling interval.
        while self
            .frames
            .front()
            .is_some_and(|f| snapshot.timestamp - f.0 > 95_000)
        {
            self.frames.pop_front();
        }
        self.frames.push_back((
            snapshot.timestamp,
            Meter::ALL.map(|meter| meter.level(snapshot)),
            snapshot
                .hardware
                .gpus
                .iter()
                .map(|g| (g.info.id.clone(), gpu_level(g)))
                .collect(),
        ));
    }

    pub fn count(&self, meter: Meter) -> usize {
        self.frames
            .iter()
            .filter(|(_, levels, _)| levels[meter as usize].is_some())
            .count()
    }

    fn series(&self, device: Device, snapshot: &Snapshot) -> Vec<(f32, Option<f64>)> {
        let latest = self.frames.back().map_or(0, |frame| frame.0);
        let gpu = device.gpu(snapshot);
        self.frames
            .iter()
            .map(|(time, levels, gpus)| {
                (
                    1. - (latest - time) as f32 / 60_000.,
                    match gpu {
                        Some(gpu) => gpus
                            .iter()
                            .find(|(id, _)| id == &gpu.info.id)
                            .and_then(|(_, level)| *level),
                        None => levels[device.meter as usize],
                    },
                )
            })
            .collect()
    }
}

fn axis(meter: Meter, series: &[(f32, Option<f64>)], snapshot: &Snapshot) -> (f64, String) {
    if meter == Meter::Memory {
        return (100., amount(snapshot.system.mem_total));
    }
    if meter.percent_axis() {
        return (100., "100 %".into());
    }
    let peak = series
        .iter()
        .filter_map(|(_, data)| *data)
        .fold(0., f64::max);
    let max = (peak.ceil() as u64).max(1024).next_power_of_two();
    (max as f64, rate(max))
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

#[derive(Default)]
pub(super) struct LivePlot {
    input: Option<(u64, Device, bool, bool, bool, bool)>,
    series: Rc<[(f32, Option<f64>)]>,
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
        let end = if moving {
            if !paused && clock.moving() && self.series.len() >= 2 {
                if self.grid || band {
                    window.request_animation_frame();
                } else if !self.timer_pending {
                    // In the device rail, 125 ms advances the curve by less than a fifth of a pixel.
                    self.timer_pending = true;
                    cx.spawn(async move |this, cx| {
                        smol::Timer::after(std::time::Duration::from_millis(125)).await;
                        let _ = this.update(cx, |this, cx| {
                            this.timer_pending = false;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            clock.end(Instant::now())
        } else {
            self.latest as f64
        };
        // Expand the initial time axis continuously between samples.
        let span_ms = if band {
            (end - self.first as f64).clamp(5_000., 60_000.)
        } else {
            60_000.
        };
        let scale = (60_000. / span_ms) as f32;
        let shift = ((self.latest as f64 - end) / span_ms) as f32;
        draw_plot(
            self.series.clone(),
            self.max,
            device.meter.color(dark),
            self.grid,
            move |x| 1. + (x - 1.) * scale + shift,
            band,
        )
    }
}
impl Desktop {
    fn live_plot(
        &self,
        device: Device,
        series: Vec<(f32, Option<f64>)>,
        max: f64,
        grid: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = &self.plots[if grid { 0 } else { 1 + device.slot() }];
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
                    .map_or(self.snapshot.timestamp, |f| f.0);
                plot.series = series.into();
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
        let dark = self.dark;
        let compact = window.viewport_size().width < px(900.);
        let side_chart = window.viewport_size().width >= px(1200.);
        panel(dark)
            .flex_row()
            .min_h(px(100.))
            .flex_shrink_0()
            .overflow_hidden()
            .children(Device::all(&self.snapshot).map(|device| {
                let meter = device.meter;
                let series = self.meters.series(device, &self.snapshot);
                let (max, bound) = axis(meter, &series, &self.snapshot);
                let color = meter.color(dark);
                let (figure, unit, context) = band_reading(device, &self.snapshot);
                let tip = [device.context(&self.snapshot), context.clone()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                div()
                    .id(("vitals-meter", device.slot()))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .border_color(token("stroke", dark))
                    .when(
                        meter != Meter::Gpu
                            || device.gpu_index + 1 < self.snapshot.hardware.gpus.len(),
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
                            .child(self.live_plot(device, series, max, false, cx)),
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_device(device);
                        cx.notify();
                    }))
            }))
    }

    pub fn performance_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let device = Device {
            meter: self.device,
            gpu_index: self
                .snapshot
                .hardware
                .gpus
                .iter()
                .position(|g| Some(&g.info.id) == self.selected_gpu.as_ref())
                .unwrap_or(0),
        };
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
            .children(Device::all(&self.snapshot).map(|entry| {
                let color = entry.meter.color(dark);
                let series = self.meters.series(entry, &self.snapshot);
                let (max, _) = axis(entry.meter, &series, &self.snapshot);
                div()
                    .id(("performance-device", entry.slot()))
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
                                    entry.slot(),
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
                            .child(self.live_plot(entry, series, max, false, cx)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_device(entry);
                        cx.notify();
                    }))
            }));
        let series = self.meters.series(device, &self.snapshot);
        let (max, bound) = axis(meter, &series, &self.snapshot);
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .p(px(2.))
                            .rounded_md()
                            .border_1()
                            .border_color(token("stroke", dark))
                            .children([false, true].map(|details| {
                                let name = if details { "details" } else { "overview" };
                                div()
                                    .id(name)
                                    .px_3()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .when(self.device_details == details, |d| {
                                        d.bg(token("control-checked", dark))
                                    })
                                    .hover(|d| d.bg(token("hover", dark)))
                                    .child(text(&format!("performance.cpu.page.{name}")))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.device_details = details;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .truncate()
                            .text_color(token("ink-2", dark))
                            .child(device.context(&self.snapshot)),
                    ),
            )
            .when(!self.device_details, |d| {
                d.child(
                    div()
                        .flex()
                        .justify_between()
                        .text_color(token("ink-2", dark))
                        .child(if meter == Meter::Memory {
                            text("performance.memory.usage")
                        } else if meter.percent_axis() {
                            text("performance.cpu.utilization")
                        } else {
                            meter.label()
                        })
                        .child(bound),
                )
                .child(
                    div()
                        .h(px(240.))
                        .rounded_md()
                        .border_1()
                        .border_color(Hsla { a: 0.5, ..color })
                        .child(self.live_plot(device, series, max, true, cx)),
                )
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .text_xs()
                        .text_color(token("ink-2", dark))
                        .child(tr!("performance.span.seconds", count = 60))
                        .child("0"),
                )
            })
            .child(self.device_readings(device));
        div().size_full().flex().gap_4().child(sidebar).child(main)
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
            Meter::Cpu if self.device_details => s
                .cores
                .iter()
                .enumerate()
                .map(|(index, load)| {
                    (
                        format!("CPU {index}"),
                        load.map(|v| format!("{v:.1} %"))
                            .unwrap_or_else(|| "—".into()),
                    )
                })
                .collect(),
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
            Meter::Disk => self
                .snapshot
                .hardware
                .disks
                .iter()
                .map(|disk| {
                    let value = disk
                        .read
                        .zip(disk.write)
                        .map(|(read, write)| format!("{} / {}", rate(read), rate(write)))
                        .unwrap_or_else(|| "—".into());
                    (disk.info.model.clone(), value)
                })
                .collect(),
            Meter::Network => self
                .snapshot
                .hardware
                .nics
                .iter()
                .map(|nic| {
                    (
                        nic.info.name.clone(),
                        format!("↓ {}  ↑ {}", rate(nic.rx), rate(nic.tx)),
                    )
                })
                .collect(),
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
                    if self.device_details {
                        if let Some(driver) = &gpu.info.driver_version {
                            values.push((text("performance.gpu.driverVersion"), driver.clone()));
                        }
                        values.push(("PCI".to_owned(), gpu.info.id.clone()));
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
