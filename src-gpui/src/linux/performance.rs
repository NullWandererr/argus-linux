use super::motion::{Clock, Mode};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use argus_core::{Snapshot, i18n::text, tr};
use gpui_kit::{
    component::plot::{Curve, Grid, shape::Area},
    prelude::FluentBuilder as _,
    *,
};

use super::desktop::{Desktop, amount, duration, panel, rate};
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
            Self::Gpu => snapshot
                .hardware
                .gpus
                .iter()
                .filter(|gpu| gpu.util_source != argus_core::hardware::GpuUtilSource::Unavailable)
                .map(|gpu| gpu.util as f64)
                .reduce(f64::max),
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

fn list_names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

type Frame = (i64, [Option<f64>; 5]);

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
        ));
    }

    pub fn count(&self, meter: Meter) -> usize {
        self.frames
            .iter()
            .filter(|(_, levels)| levels[meter as usize].is_some())
            .count()
    }

    fn series(&self, meter: Meter) -> Vec<(f32, Option<f64>)> {
        let latest = self.frames.back().map_or(0, |(time, _)| *time);
        self.frames
            .iter()
            .map(|(time, levels)| {
                (
                    1. - (latest - time) as f32 / 60_000.,
                    levels[meter as usize],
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

pub(super) fn plot(
    series: Vec<(f32, Option<f64>)>,
    max: f64,
    color: Hsla,
    grid: bool,
) -> impl IntoElement {
    draw_plot(series.into(), max, color, grid, 0.)
}

fn draw_plot(
    series: Rc<[(f32, Option<f64>)]>,
    max: f64,
    color: Hsla,
    grid: bool,
    shift: f32,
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
                    Area::new()
                        .curve(Curve::Linear)
                        .data(segment.iter().copied())
                        .x(move |&(x, value)| value.map(|_| (x + shift) * width))
                        .y0(height)
                        .y1(move |&(_, value)| {
                            value.map(|value| (1. - (value / max).clamp(0., 1.) as f32) * height)
                        })
                        .fill(Hsla { a: 0.15, ..color })
                        .stroke(color)
                        .paint(&bounds, window);
                }
            });
        },
    )
    .size_full()
}

#[derive(Default)]
pub(super) struct LivePlot {
    input: Option<(u64, Meter, bool, bool, bool)>,
    series: Rc<[(f32, Option<f64>)]>,
    max: f64,
    latest: i64,
    clock: Option<Rc<RefCell<Clock>>>,
    grid: bool,
    timer_pending: bool,
}
impl Render for LivePlot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (_, meter, dark, moving, paused) = self.input.expect("configured plot");
        let clock = self.clock.as_ref().unwrap().borrow();
        let shift = if moving {
            if !paused && clock.moving() && self.series.len() >= 2 {
                if self.grid {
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
            ((self.latest as f64 - clock.end(Instant::now())) / 60000.) as f32
        } else {
            0.
        };
        draw_plot(
            self.series.clone(),
            self.max,
            meter.color(dark),
            self.grid,
            shift,
        )
    }
}
impl Desktop {
    fn live_plot(
        &self,
        meter: Meter,
        series: Vec<(f32, Option<f64>)>,
        max: f64,
        grid: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let view = &self.plots[if grid { 5 } else { meter as usize }];
        let key = (
            self.snapshot.seq,
            meter,
            self.dark,
            self.prefs.chart_motion && !cx.reduce_motion(),
            self.paused,
        );
        if view.read(cx).input != Some(key) {
            view.update(cx, |plot, cx| {
                plot.input = Some(key);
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
    pub fn vitals(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        panel(dark)
            .flex_row()
            .h(dimension("vitalsHeight"))
            .flex_shrink_0()
            .overflow_hidden()
            .children(Meter::ALL.map(|meter| {
                let series = self.meters.series(meter);
                let (max, bound) = axis(meter, &series, &self.snapshot);
                let color = meter.color(dark);
                let reading = meter.reading(&self.snapshot);
                let context = meter.context(&self.snapshot);
                div()
                    .id(("vitals-meter", meter as usize))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .border_color(token("stroke", dark))
                    .when(meter != Meter::Gpu, |d| d.border_r_1())
                    .p_3()
                    .cursor_pointer()
                    .hover(|d| d.bg(token("hover", dark)))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(77.))
                            .child(self.live_plot(meter, series, max, false, cx)),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_color(token("ink-2", dark))
                                    .child(div().size(px(5.)).rounded_full().bg(color))
                                    .child(meter.label())
                                    .child(div().flex_1())
                                    .child(div().text_xs().child(bound)),
                            )
                            .child(
                                div()
                                    .text_size(dimension("figureSize"))
                                    .truncate()
                                    .child(reading),
                            )
                            .when(!context.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(token("ink-2", dark))
                                        .truncate()
                                        .child(context),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.show_device(meter);
                        cx.notify();
                    }))
            }))
    }

    pub fn performance_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let meter = self.device;
        let sidebar = div()
            .w(dimension("deviceRailWidth"))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .children(Meter::ALL.map(|entry| {
                let color = entry.color(dark);
                let series = self.meters.series(entry);
                let (max, _) = axis(entry, &series, &self.snapshot);
                div()
                    .id(("performance-device", entry as usize))
                    .relative()
                    .h(px(69.))
                    .px_3()
                    .gap_2()
                    .rounded_md()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if meter == entry {
                        token("stroke", dark)
                    } else {
                        transparent_black()
                    })
                    .when(meter == entry, |d| {
                        d.bg(token("layer", dark)).child(
                            div().absolute().left_0().h_4().w(px(3.)).child(
                                self.movement.device.indicator(
                                    entry as usize,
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
                            .child(entry.label())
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
        let series = self.meters.series(meter);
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
                            .child(meter.label()),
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
                            .child(meter.context(&self.snapshot)),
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
                        .child(self.live_plot(meter, series, max, true, cx)),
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
            .child(self.device_readings(meter));
        div().size_full().flex().gap_4().child(sidebar).child(main)
    }

    fn device_readings(&self, meter: Meter) -> impl IntoElement {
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
            Meter::Gpu => self
                .snapshot
                .hardware
                .gpus
                .iter()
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
