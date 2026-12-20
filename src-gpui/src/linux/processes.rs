use argus_core::{ProcessRow, i18n::text, tr};
use argus_view_logic::{columns::ProcessColumn, model::Row};
use gpui_kit::{prelude::FluentBuilder as _, *};

use super::desktop::{Desktop, amount, duration, icon, panel, rate, tool};
use crate::{chrome::dimension, product_theme::token};

#[derive(Clone, Copy)]
struct Column {
    key: &'static str,
    sort: Option<ProcessColumn>,
    width: f32,
}

const COLUMNS: [Column; 7] = [
    Column {
        key: "pid",
        sort: Some(ProcessColumn::Pid),
        width: 63.,
    },
    Column {
        key: "cpu",
        sort: Some(ProcessColumn::Cpu),
        width: 68.,
    },
    Column {
        key: "mem",
        sort: Some(ProcessColumn::WorkingSet),
        width: 94.,
    },
    Column {
        key: "diskRead",
        sort: Some(ProcessColumn::DiskRead),
        width: 108.,
    },
    Column {
        key: "diskWrite",
        sort: Some(ProcessColumn::DiskWrite),
        width: 108.,
    },
    Column {
        key: "net",
        sort: None,
        width: 110.,
    },
    Column {
        key: "gpu",
        sort: Some(ProcessColumn::Gpu),
        width: 54.,
    },
];

impl Column {
    fn caption(self) -> String {
        text(&format!("processes.column.{}.label", self.key))
    }

    fn value(self, row: &Row) -> String {
        match self.sort {
            Some(ProcessColumn::Pid) => row.pid().map(|pid| pid.to_string()),
            Some(ProcessColumn::Cpu) => row
                .metric(ProcessColumn::Cpu)
                .map(|cpu| format!("{cpu:.1} %")),
            Some(ProcessColumn::WorkingSet) => row
                .metric(ProcessColumn::WorkingSet)
                .map(|bytes| amount(bytes as u64)),
            Some(ProcessColumn::Gpu) => row
                .members()
                .filter(|p| p.gpu_engine.is_some())
                .map(|p| p.gpu)
                .reduce(|a, b| a + b)
                .map(|v| format!("{:.0} %", v.min(100.))),
            Some(ProcessColumn::DiskRead | ProcessColumn::DiskWrite) => self
                .sort
                .and_then(|sort| row.metric(sort))
                .map(|bytes| rate(bytes as u64)),
            _ => None,
        }
        .unwrap_or_else(|| "—".into())
    }

    fn heat(self, row: &Row) -> f32 {
        let Some(sort) = self.sort else { return 0. };
        let scale = match sort {
            ProcessColumn::Cpu | ProcessColumn::Gpu => 40.,
            ProcessColumn::WorkingSet => 2. * 1024. * 1024. * 1024.,
            ProcessColumn::DiskRead | ProcessColumn::DiskWrite => 20. * 1024. * 1024.,
            _ => return 0.,
        };
        row.metric(sort)
            .map_or(0., |value| (value / scale).clamp(0., 1.) as f32 * 0.29)
    }
}

impl Desktop {
    pub fn processes_page(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = super::animation::value(
            "process-details-width",
            self.details_open as u8 as f32,
            self.prefs.motion,
            window,
            cx,
        );
        let wide = window.viewport_size().width >= px(1100.);
        let dark = self.dark;
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .when(self.prefs.vitals, |d| d.child(self.vitals(cx)))
            .child(
                panel(dark)
                    .flex_1()
                    .min_h_0()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.process_table(wide, cx))
                    .when(pane > 0. && wide, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .h_full()
                                .w(dimension("detailsWidth") * pane)
                                .overflow_hidden()
                                .child(self.process_details(cx)),
                        )
                    }),
            )
    }

    fn process_table(&self, wide: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let count = self.snapshot.system.process_count;
        let system = &self.snapshot.system;
        let totals = [
            String::new(),
            format!("{:.0} %", system.cpu),
            format!(
                "{:.0} %",
                100. * system.mem_used as f64 / system.mem_total.max(1) as f64
            ),
            sum_disk(&self.snapshot.hardware.disks, |disk| disk.read),
            sum_disk(&self.snapshot.hardware.disks, |disk| disk.write),
            nonempty_rate(&self.snapshot.hardware.nics, |nic| nic.rx + nic.tx),
            self.snapshot
                .hardware
                .gpus
                .iter()
                .filter(|gpu| gpu.util_source != argus_core::hardware::GpuUtilSource::Unavailable)
                .map(|gpu| gpu.util)
                .reduce(f32::max)
                .map(|value| format!("{value:.0} %"))
                .unwrap_or_else(|| "—".into()),
        ];
        let mut header = div()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(token("stroke", dark))
            .py_2()
            .flex_shrink_0()
            .child(
                div()
                    .id("sort-name")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_3()
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .min_h(px(20.))
                            .truncate()
                            .child(tr!("processes.total", count = count)),
                    )
                    .child(self.column_label(
                        text("processes.column.name.label"),
                        Some(ProcessColumn::Name),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.sort_by(ProcessColumn::Name, cx))),
            );
        for (index, column) in visible_columns(wide) {
            header = header.child(
                div()
                    .id(column.key)
                    .w(px(column.width))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .text_right()
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .min_h(px(20.))
                            .truncate()
                            .child(totals[index].clone()),
                    )
                    .child(self.column_label(column.caption(), column.sort))
                    .when_some(column.sort, |d, sort| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.sort_by(sort, cx);
                            }))
                    }),
            );
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(header)
            .child(
                uniform_list(
                    "process-list",
                    self.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                        range
                            .map(|index| {
                                let row = &this.rows[index];
                                let place = super::animation::value(
                                    (ElementId::Name(row.key.clone().into()), "process-position"),
                                    index as f32,
                                    this.prefs.motion,
                                    window,
                                    cx,
                                );
                                let delta = place - index as f32;
                                let offset = if delta.abs() < 12. { delta * 31. } else { 0. };
                                super::shift::shifted(
                                    this.process_row(index, wide, cx),
                                    point(px(0.), px(offset)),
                                    1.,
                                )
                            })
                            .collect()
                    }),
                )
                .w_full()
                .flex_1()
                .min_h_0(),
            )
    }

    fn sort_by(&mut self, column: ProcessColumn, cx: &mut Context<Self>) {
        self.descending = if self.order == column {
            !self.descending
        } else {
            column != ProcessColumn::Name && column != ProcessColumn::Pid
        };
        self.order = column;
        self.rebuild(cx);
        cx.notify();
    }

    fn column_label(&self, label: String, sort: Option<ProcessColumn>) -> Div {
        let arrow = if sort == Some(self.order) {
            if self.descending { " ↓" } else { " ↑" }
        } else {
            ""
        };
        div()
            .truncate()
            .text_xs()
            .text_color(token("ink-2", self.dark))
            .child(format!("{label}{arrow}"))
    }

    fn process_row(&self, index: usize, wide: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = &self.rows[index];
        let dark = self.dark;
        let key = row.key.clone();
        let selected = self.selected.as_ref() == Some(&key);
        let can_select = row.primary_process().is_some();
        let expand_key = key.clone();
        let expander = div()
            .id("expand")
            .flex_shrink_0()
            .size_4()
            .when(row.expandable, |d| {
                d.cursor_pointer()
                    .child(super::animation::Chevron {
                        open: row.expanded,
                        dark,
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&expand_key) {
                            this.expanded.insert(expand_key.clone());
                        }
                        this.rebuild(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
            });
        div()
            .id(SharedString::from(key.clone()))
            .relative()
            .w_full()
            .flex()
            .items_center()
            .h(px(31.))
            .hover(|d| d.bg(token("hover", dark)))
            .when(selected, |d| {
                d.bg(Hsla {
                    a: 0.15,
                    ..token("accent", dark)
                })
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .h_4()
                        .w(px(3.))
                        .rounded_full()
                        .bg(token("accent", dark)),
                )
            })
            .when(can_select, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = (this.selected.as_ref() != Some(&key)).then(|| key.clone());
                        if this.selected.is_some() {
                            this.details_open = true;
                        }
                        cx.notify();
                    }))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .pl(px(8. + row.depth.min(20) as f32 * 16.))
                    .gap_2()
                    .child(expander)
                    .when(can_select, |d| d.child(icon("GenericAppIcon", dark)))
                    .child(div().truncate().child(row.title.clone())),
            )
            .children(visible_columns(wide).map(|(_, column)| {
                let heat = row.primary_process().map_or(0., |_| column.heat(row));
                div()
                    .w(px(column.width))
                    .h_full()
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_end()
                    .when(heat > 0., |d| {
                        d.bg(Hsla {
                            a: heat,
                            ..token("io", dark)
                        })
                    })
                    .child(column.value(row))
            }))
    }

    fn process_details(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let process = self
            .selected
            .as_ref()
            .and_then(|key| self.rows.iter().find(|row| row.key == *key))
            .and_then(Row::primary_process);
        let title = process.map_or_else(|| text("details.overview.title"), |p| p.name.to_string());
        let glyph = if process.is_some() {
            "GenericAppIcon"
        } else {
            "ComputerIcon"
        };
        div()
            .id("process-details-pane")
            .w(dimension("detailsWidth"))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .border_l_1()
            .border_color(token("stroke", dark))
            .overflow_y_scroll()
            .p_4()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(glyph, dark))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(dimension("metricSize"))
                            .child(title),
                    )
                    .child(
                        tool(
                            "close-process-details",
                            "DismissIcon",
                            text("common.close"),
                            false,
                            dark,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.details_open = false;
                            cx.notify();
                        })),
                    ),
            )
            .when_some(
                process
                    .filter(|_| self.prefs.history)
                    .and_then(|p| p.instance_key.clone()),
                |d, key| {
                    d.child(
                        div()
                            .id("observe-process")
                            .rounded_md()
                            .border_1()
                            .border_color(token("stroke", dark))
                            .p_2()
                            .cursor_pointer()
                            .child(text("history.watch.start"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.timeline.watching = Some(key.to_string());
                                this.timeline.watch_page = true;
                                this.navigate(argus_view_logic::page::Page::History, w, cx);
                            })),
                    )
                },
            )
            .child(match process {
                Some(process) => self.selected_details(process).into_any_element(),
                None => self.system_details().into_any_element(),
            })
    }

    fn selected_details(&self, p: &ProcessRow) -> impl IntoElement {
        let parent = self
            .snapshot
            .processes
            .iter()
            .find(|process| process.pid == p.ppid);
        let parent = parent.map_or_else(
            || p.ppid.to_string(),
            |parent| format!("{} ({})", parent.name, parent.pid),
        );
        let elapsed = self
            .snapshot
            .timestamp
            .saturating_sub(p.create_time.0)
            .max(0) as u64;
        let children = self
            .snapshot
            .processes
            .iter()
            .filter(|child| child.ppid == p.pid)
            .count();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(detail_cards(
                format!("{:.1} %", p.cpu),
                amount(p.working_set),
                self.dark,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(text("details.section.process")),
                    )
                    .child(detail_row(
                        text("processes.column.pid.label"),
                        p.pid.to_string(),
                        self.dark,
                    ))
                    .child(detail_row(text("details.parent"), parent, self.dark))
                    .child(detail_row(
                        text("processes.column.children.label"),
                        children.to_string(),
                        self.dark,
                    ))
                    .child(detail_row(
                        text("processes.column.threads.label"),
                        p.threads.to_string(),
                        self.dark,
                    ))
                    .child(detail_row(
                        text("processes.column.runtime.label"),
                        duration(elapsed),
                        self.dark,
                    ))
                    .when_some(p.path.clone(), |d, path| {
                        d.child(detail_row(
                            text("processes.column.path.label"),
                            path.to_string(),
                            self.dark,
                        ))
                    }),
            )
    }

    fn system_details(&self) -> impl IntoElement {
        let s = &self.snapshot.system;
        let hardware = &self.snapshot.hardware;
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(detail_cards(
                format!("{:.1} %", s.cpu),
                amount(s.mem_used),
                self.dark,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(!hardware.cpu.name.is_empty(), |d| {
                        d.child(detail_row(
                            text("details.overview.cpu"),
                            hardware.cpu.name.clone(),
                            self.dark,
                        ))
                    })
                    .child(detail_row(
                        text("performance.cpu.logicalProcessors"),
                        s.logical_cpus.to_string(),
                        self.dark,
                    ))
                    .child(detail_row(
                        text("common.resource.memory"),
                        amount(s.mem_total),
                        self.dark,
                    ))
                    .child(detail_row(
                        text("performance.cpu.uptime"),
                        duration(s.uptime_ms),
                        self.dark,
                    )),
            )
    }
}

fn visible_columns(wide: bool) -> impl Iterator<Item = (usize, Column)> {
    COLUMNS
        .into_iter()
        .enumerate()
        .filter(move |(_, column)| wide || column.key != "net")
}

fn sum_disk(
    disks: &[argus_core::hardware::DiskStats],
    value: impl Fn(&argus_core::hardware::DiskStats) -> Option<u64>,
) -> String {
    let mut values = disks.iter().filter_map(value).peekable();
    if values.peek().is_none() {
        "—".into()
    } else {
        rate(values.sum())
    }
}

fn nonempty_rate<T>(entries: &[T], value: impl Fn(&T) -> u64) -> String {
    if entries.is_empty() {
        "—".into()
    } else {
        rate(entries.iter().map(value).sum())
    }
}

fn detail_cards(cpu: String, memory: String, dark: bool) -> Div {
    div()
        .flex()
        .gap_2()
        .children([("cpu", cpu), ("memory", memory)].map(|(key, value)| {
            panel(dark)
                .flex_1()
                .min_w_0()
                .p_2()
                .gap_1()
                .child(
                    div()
                        .text_color(token("ink-2", dark))
                        .child(text(&format!("common.resource.{key}"))),
                )
                .child(div().text_size(dimension("metricSize")).child(value))
        }))
}

fn detail_row(label: String, value: String, dark: bool) -> Div {
    div()
        .flex()
        .gap_2()
        .child(
            div()
                .flex_shrink_0()
                .w(px(110.))
                .text_color(token("ink-2", dark))
                .child(label),
        )
        .child(div().min_w_0().flex_1().truncate().child(value))
}
