use argus_core::{
    ProcessRow,
    i18n::text,
    procfs::{EndTaskAccess, TaskTree},
    tr,
};
use argus_view_logic::{
    columns::ProcessColumn,
    model::{GroupKind, Row, RowKind},
};
use gpui_kit::component::{WindowExt, button::ButtonVariant};
use gpui_kit::{prelude::FluentBuilder as _, *};

use super::desktop::{Desktop, amount, duration, icon, panel, rate, tool};
use crate::product_theme::token;

const COLUMN_LABEL_REMS: f32 = 0.75;
const DETAILS_WIDTH: f32 = 308.;

#[derive(Default)]
pub(super) struct SelectedReadings {
    row_key: Option<String>,
    samples: std::collections::VecDeque<(i64, [f64; 2])>,
}

impl SelectedReadings {
    fn chart(&self, index: usize, color: Hsla) -> Div {
        let latest = self.samples.back().map_or(0, |s| s.0);
        let span = self
            .samples
            .front()
            .map_or(1, |s| (latest - s.0).max(5_000));
        let values = self
            .samples
            .iter()
            .map(|(time, levels)| {
                (
                    1. - (latest - time) as f32 / span as f32,
                    Some(levels[index]),
                )
            })
            .collect();
        let peak = self.samples.iter().map(|s| s.1[index]).fold(1., f64::max);
        div()
            .h(px(17.))
            .child(super::performance::plot(values, peak * 1.15, color, false))
    }
}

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

fn member_badge(row: &Row) -> String {
    let total = row.member_count();
    let shown = row.visible_members().count();
    if shown == total {
        total.to_string()
    } else {
        format!("{shown}/{total}")
    }
}

fn is_direct_parent(parent: &ProcessRow, child: &ProcessRow) -> bool {
    parent.pid != 0
        && parent.pid != child.pid
        && parent.pid == child.ppid
        && argus_view_logic::model::parent_predates(parent, child)
}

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
            Some(ProcessColumn::Gpu) if row.members().any(|p| p.gpu_engine.is_some()) => row
                .metric(ProcessColumn::Gpu)
                .map(|value| format!("{value:.0} %")),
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
        row.metric(sort).map_or(0., |value| {
            (value / scale).clamp(0., 1.).sqrt() as f32 * 0.32
        })
    }
}

impl Desktop {
    fn process_icon(&self, p: &ProcessRow, size: f32) -> AnyElement {
        let exe = p.path.as_deref().map(std::path::Path::new);
        let basename = exe
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str());
        let asset = self.desktop_entry(p).and_then(|entry| entry.icon.as_ref());
        if p.pid == std::process::id() {
            return crate::logo::logo(size).into_any_element();
        }
        if let Some(path) = asset {
            let dark = self.dark;
            return img(path.clone())
                .size(px(size))
                .flex_shrink_0()
                .with_fallback(move || {
                    icon("GenericAppIcon", dark)
                        .size(px(size))
                        .into_any_element()
                })
                .into_any_element();
        }
        let (symbol, tint) = match (p.pid, p.end_task_access) {
            (1, _) => ("ServicesIcon", "mem"),
            (_, EndTaskAccess::Protected) => ("KernelIcon", "cpu"),
            _ if exe.is_some_and(|path| path.starts_with("/usr/lib/systemd")) => {
                ("ServicesIcon", "mem")
            }
            _ if matches!(basename, Some("bash" | "sh" | "fish" | "zsh" | "dash")) => {
                ("RunTaskIcon", "net")
            }
            _ => ("GenericAppIcon", "ink-2"),
        };
        icon(symbol, self.dark)
            .size(px(size))
            .flex_shrink_0()
            .text_color(token(tint, self.dark))
            .into_any_element()
    }

    pub(super) fn record_selected_readings(&mut self) {
        let reading = self.selected_row().and_then(|row| {
            row.primary_process()?;
            Some((
                row.key.clone(),
                [
                    row.metric(ProcessColumn::Cpu)?,
                    row.metric(ProcessColumn::WorkingSet)?,
                ],
            ))
        });
        let Some((key, values)) = reading else {
            self.selected_readings = SelectedReadings::default();
            return;
        };
        let history = &mut self.selected_readings;
        let now = self.snapshot.timestamp;
        if history.row_key.as_ref() != Some(&key)
            || history.samples.back().is_some_and(|s| s.0 > now)
        {
            history.samples.clear();
            history.row_key = Some(key);
        }
        while history.samples.front().is_some_and(|s| now - s.0 > 60_000) {
            history.samples.pop_front();
        }
        if history.samples.back().is_none_or(|s| s.0 != now) {
            history.samples.push_back((now, values));
        }
    }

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
            .gap_2()
            .when(self.prefs.vitals, |d| d.child(self.vitals(window, cx)))
            .child(
                panel(dark)
                    .flex_1()
                    .min_h_0()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.process_table(wide, window, cx))
                    .when(pane > 0. && wide, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .h_full()
                                .w(px(DETAILS_WIDTH) * pane)
                                .overflow_hidden()
                                .child(self.process_details(cx)),
                        )
                    }),
            )
            .when(!wide, |d| {
                d.when_some(self.selected_process(), |d, p| {
                    d.child(div().flex().justify_end().child(self.end_buttons(p, cx)))
                })
            })
    }

    fn process_table(
        &self,
        wide: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
            .py_1()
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
        let mut widths = COLUMNS.map(|column| px(column.width));
        let style = window.text_style();
        let rem = window.rem_size();
        for (index, column) in visible_columns(wide) {
            let caption = column.caption();
            let mut sortable_caption = caption.clone();
            if column.sort.is_some() {
                sortable_caption.push_str(" ↓");
            }
            let run = style.to_run(sortable_caption.len());
            let line = window.text_system().layout_line(
                sortable_caption,
                rem * COLUMN_LABEL_REMS,
                &[run],
                None,
            );
            // Both px_2 insets occupy one rem together. Round up for fractional scales.
            widths[index] = widths[index].max((line.width + rem).ceil() + px(1.));
            header = header.child(
                div()
                    .id(column.key)
                    .w(widths[index])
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
                    .child(self.column_label(caption, column.sort))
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
                                let offset = if delta.abs() < 12. {
                                    delta * this.process_row_height()
                                } else {
                                    0.
                                };
                                super::shift::shifted(
                                    this.process_row(index, wide, &widths, cx),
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
            .text_size(rems(COLUMN_LABEL_REMS))
            .text_color(token("ink-2", self.dark))
            .child(format!("{label}{arrow}"))
    }

    fn process_row_height(&self) -> f32 {
        self.prefs.font as f32 + 13.
    }

    fn process_row(
        &self,
        index: usize,
        wide: bool,
        widths: &[Pixels; COLUMNS.len()],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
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
            .h(px(self.process_row_height()))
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
                        this.record_selected_readings();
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
                    .when_some(row.primary_process(), |d, p| {
                        d.child(self.process_icon(p, 16.))
                    })
                    .child(div().min_w_0().truncate().child(row.title.clone()))
                    .when(
                        matches!(
                            row.kind,
                            RowKind::ProcessGroup {
                                group: GroupKind::App,
                                ..
                            }
                        ) && row.member_count() > 1,
                        |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .px_1()
                                    .bg(token("hover-strong", dark))
                                    .text_color(token("ink-2", dark))
                                    .text_xs()
                                    .child(member_badge(row)),
                            )
                        },
                    ),
            )
            .children(visible_columns(wide).map(|(index, column)| {
                let heat = row.primary_process().map_or(0., |_| column.heat(row));
                div()
                    .w(widths[index])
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

    fn selected_row(&self) -> Option<&Row> {
        self.selected
            .as_ref()
            .and_then(|key| self.rows.iter().find(|row| row.key == *key))
    }

    fn selected_process(&self) -> Option<&ProcessRow> {
        self.selected_row().and_then(Row::primary_process)
    }

    fn end_buttons(&self, p: &ProcessRow, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(self.end_task_button(p, false, cx))
            .child(self.end_task_button(p, true, cx))
    }

    fn end_task_button(
        &self,
        p: &ProcessRow,
        tree: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let dark = self.dark;
        let pid = p.pid;
        let name = p.name.clone();
        let key = p
            .instance_key
            .clone()
            .filter(|_| p.end_task_access == EndTaskAccess::Available);
        let action = if tree {
            "common.endProcessTree"
        } else {
            "common.endProcess"
        };
        let mut label = text(action);
        if key.is_none() {
            let reason = match p.end_task_access {
                EndTaskAccess::Protected => text("details.integrityLevel.protected"),
                EndTaskAccess::Denied => text("native.app.io.permissionDenied"),
                _ => text("startup.stateUnavailable"),
            };
            label = format!("{label} · {reason}");
        }
        div()
            .id(if tree {
                "end-selected-tree"
            } else {
                "end-selected-task"
            })
            .flex_shrink_0()
            .rounded_md()
            .px_3()
            .py_1()
            .bg(token("danger", dark))
            .text_color(token("on-danger", dark))
            .text_center()
            .child(label)
            .when(key.is_none(), |d| {
                d.bg(token("control", dark))
                    .text_color(token("ink-2", dark))
            })
            .when_some(key, |d, key| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, w, cx| {
                        let plan = if tree {
                            let Some(plan) =
                                TaskTree::from_snapshot(&this.snapshot.processes, pid, &key)
                            else {
                                this.notice = Some(text("startup.stateUnavailable"));
                                cx.notify();
                                return;
                            };
                            Some(std::sync::Arc::new(plan))
                        } else {
                            None
                        };
                        let description = match &plan {
                            None => tr!("actions.end.body", pid = pid),
                            Some(plan) if plan.descendants() == 0 => {
                                tr!("actions.endTree.bodyAlone", pid = pid)
                            }
                            Some(plan) => tr!(
                                "actions.endTree.body",
                                pid = pid,
                                count = plan.descendants()
                            ),
                        };
                        let owner = cx.weak_entity();
                        let key = key.clone();
                        let name = name.clone();
                        w.open_alert_dialog(cx, move |dialog, _, _| {
                            let owner = owner.clone();
                            let key = key.clone();
                            let name = name.clone();
                            let plan = plan.clone();
                            dialog
                                .confirm()
                                .title(if tree {
                                    tr!("actions.endTree.title", name = name.as_ref())
                                } else {
                                    tr!("actions.end.title", name = name.as_ref())
                                })
                                .description(description.clone())
                                .ok_text(text(action))
                                .ok_variant(ButtonVariant::Danger)
                                .cancel_text(text("common.cancel"))
                                .on_ok(move |_, _, cx| {
                                    let owner = owner.clone();
                                    let key = key.clone();
                                    let name = name.clone();
                                    let plan = plan.clone();
                                    cx.spawn(async move |cx| {
                                        let result = smol::unblock(move || match plan {
                                            Some(plan) => plan.request_end(),
                                            None => argus_core::procfs::terminate_task(pid, &key)
                                                .map(|_| (1, 0)),
                                        })
                                        .await;
                                        let sent = matches!(result, Ok((_, 0)));
                                        let message = match result {
                                            Ok((count, failed)) if tree => tr!(
                                                "actions.endTree.signalReport",
                                                count = count,
                                                failed = failed
                                            ),
                                            Err(error) if tree => tr!(
                                                "actions.endTree.failed",
                                                name = name.as_ref(),
                                                error = error.to_string()
                                            ),
                                            Ok(_) => tr!(
                                                "actions.end.requested",
                                                name = name.as_ref(),
                                                pid = pid
                                            ),
                                            Err(error) => tr!(
                                                "actions.end.failed",
                                                name = name.as_ref(),
                                                error = error.to_string()
                                            ),
                                        };
                                        let _ = owner.update(cx, |this, cx| {
                                            this.notice = Some(message.clone());
                                            cx.notify();
                                        });
                                        if sent {
                                            smol::Timer::after(std::time::Duration::from_secs(5))
                                                .await;
                                            let _ = owner.update(cx, |this, cx| {
                                                if this.notice.as_ref() == Some(&message) {
                                                    this.notice = None;
                                                    cx.notify();
                                                }
                                            });
                                        }
                                    })
                                    .detach();
                                    true
                                })
                        });
                    }))
            })
    }

    fn process_details(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let row = self
            .selected_row()
            .filter(|row| row.primary_process().is_some());
        let process = row.and_then(Row::primary_process);
        let title = row.map_or_else(|| text("details.overview.title"), |r| r.title.clone());
        let content =
            div()
                .id("process-details-content")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_3()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(process.map_or_else(
                            || icon("ComputerIcon", dark).size(px(22.)).into_any_element(),
                            |p| self.process_icon(p, 22.),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(title),
                                )
                                .when_some(process, |d, p| {
                                    let exe = p
                                        .path
                                        .as_deref()
                                        .and_then(|path| {
                                            std::path::Path::new(path).file_name()?.to_str()
                                        })
                                        .unwrap_or(&p.name);
                                    let count = row.map_or(1, Row::member_count);
                                    d.child(
                                        div()
                                            .flex()
                                            .min_w_0()
                                            .gap_1()
                                            .text_xs()
                                            .text_color(token("ink-2", dark))
                                            .child(div().min_w_0().truncate().child(exe.to_owned()))
                                            .when(count > 1, |d| {
                                                d.child(div().flex_shrink_0().child(format!(
                                                    "· {}",
                                                    if let Some(row) =
                                                        row.filter(
                                                            |r| r.visible_members().count() < count
                                                        )
                                                    {
                                                        member_badge(row)
                                                    } else {
                                                        tr!("processes.total", count = count)
                                                    }
                                                )))
                                            }),
                                    )
                                    .when_some(
                                        p.company.as_ref(),
                                        |d, company| {
                                            d.child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(token("ink-2", dark))
                                                    .child(company.to_string()),
                                            )
                                        },
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_end()
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .flex()
                                        .when_some(process, |d, p| {
                                            let name = p.name.clone();
                                            d.child(
                                                tool(
                                                    "copy-process-name",
                                                    "CopyIcon",
                                                    text("common.copyName"),
                                                    false,
                                                    dark,
                                                )
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(name.to_string()),
                                                    );
                                                })),
                                            )
                                        })
                                        .child(
                                            tool(
                                                "close-process-details",
                                                "DismissIcon",
                                                text("common.close"),
                                                false,
                                                dark,
                                            )
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.details_open = false;
                                                    cx.notify();
                                                }),
                                            ),
                                        ),
                                )
                                .when_some(
                                    process
                                        .filter(|_| self.prefs.history)
                                        .and_then(|p| p.instance_key.clone()),
                                    |d, key| {
                                        d.child(
                                            tool(
                                                "observe-process",
                                                "EyeIcon",
                                                text("history.watch.start"),
                                                false,
                                                dark,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, w, cx| {
                                                    this.timeline.watching = Some(key.to_string());
                                                    this.timeline.watch_page = true;
                                                    this.navigate(
                                                        argus_view_logic::page::Page::History,
                                                        w,
                                                        cx,
                                                    );
                                                }),
                                            ),
                                        )
                                    },
                                ),
                        ),
                )
                .child(match row.zip(process) {
                    Some((row, process)) => self.selected_details(row, process).into_any_element(),
                    None => self.system_details().into_any_element(),
                });
        div()
            .id("process-details-pane")
            .w(px(DETAILS_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(token("stroke", dark))
            .child(content)
            .when_some(process, |d, p| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .border_t_1()
                        .border_color(token("stroke", dark))
                        .px_4()
                        .py_2()
                        .child(self.end_buttons(p, cx)),
                )
            })
    }

    fn selected_details(&self, row: &Row, p: &ProcessRow) -> impl IntoElement {
        let parent = self
            .snapshot
            .processes
            .iter()
            .find(|parent| is_direct_parent(parent, p));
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
            .filter(|child| is_direct_parent(p, child))
            .count();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(detail_cards(
                row.metric(ProcessColumn::Cpu)
                    .map_or_else(|| "—".into(), |v| format!("{v:.1} %")),
                row.metric(ProcessColumn::WorkingSet)
                    .map_or_else(|| "—".into(), |v| amount(v as u64)),
                self.dark,
                (self.selected_readings.row_key.as_ref() == Some(&row.key))
                    .then_some(&self.selected_readings),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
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
                None,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(!hardware.cpu.name.is_empty(), |d| {
                        d.child(detail_field(
                            text("details.overview.cpu"),
                            div().child(hardware.cpu.name.clone()),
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

fn detail_cards(
    cpu: String,
    memory: String,
    dark: bool,
    history: Option<&SelectedReadings>,
) -> Div {
    div()
        .flex()
        .gap_2()
        .children([("cpu", cpu, "cpu", 0), ("memory", memory, "mem", 1)].map(
            |(key, value, color, index)| {
                panel(dark)
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .pt_1()
                    .child(
                        div()
                            .px_2()
                            .text_xs()
                            .text_color(token("ink-2", dark))
                            .child(text(&format!("common.resource.{key}"))),
                    )
                    .child(div().px_2().text_size(px(16.)).child(value))
                    .when(history.is_none(), |d| d.pb_1())
                    .when_some(history, |d, h| d.child(h.chart(index, token(color, dark))))
            },
        ))
}

fn detail_row(label: String, value: String, dark: bool) -> Div {
    detail_field(label, div().truncate().child(value), dark)
}

fn detail_field(label: String, value: Div, dark: bool) -> Div {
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
        .child(value.min_w_0().flex_1())
}

#[cfg(test)]
mod tests {
    use super::{COLUMNS, ProcessColumn, ProcessRow, is_direct_parent};
    use argus_core::{ProcessBirthMs, Snapshot};
    use argus_view_logic::{
        model::{ProcessOptions, linux_process_rows},
        views::ProcessView,
    };
    use std::{
        collections::{HashMap, HashSet},
        sync::Arc,
    };

    #[test]
    fn application_gpu_column_agrees_with_sort_on_independent_adapters() {
        let none = HashSet::new();
        let gpu = COLUMNS
            .iter()
            .find(|c| c.sort == Some(ProcessColumn::Gpu))
            .unwrap();
        let process = |pid, engine: Option<&str>, util| ProcessRow {
            pid,
            create_time: ProcessBirthMs(1000),
            name: Arc::from("editor"),
            app_id: Some(Arc::from("org.example.Editor")),
            gpu: util,
            gpu_engine: engine.map(Arc::from),
            ..ProcessRow::default()
        };
        let a = Some("0000:01:00.0 · SM");
        let b = Some("0000:02:00.0 · SM");
        for (one, two, first, second, expected, label) in [
            (a, b, 45., 30., 45., "45 %"),
            (a, a, 45., 30., 75., "75 %"),
            (a, a, 75., 55., 100., "100 %"),
            (a, None, 0., 0., 0., "0 %"),
            (None, None, 0., 0., 0., "—"),
        ] {
            let snapshot = Arc::new(Snapshot {
                processes: vec![process(101, one, first), process(102, two, second)],
                ..Snapshot::default()
            });
            let rows = linux_process_rows(
                &snapshot,
                ProcessOptions {
                    mode: ProcessView::Apps,
                    query: "",
                    sort: ProcessColumn::Gpu,
                    descending: true,
                    expanded: &none,
                    tree_expanded: &none,
                    sections: &none,
                    hosted: &HashMap::new(),
                    visibility: None,
                    featured: None,
                    users: None,
                    user_folds: &none,
                    open: false,
                },
            );
            let app = rows
                .iter()
                .find(|r| r.member_count() == 2)
                .expect("two application workers");
            assert_eq!(app.metric(ProcessColumn::Gpu), Some(expected));
            assert_eq!(gpu.value(app), label);
        }
    }

    #[test]
    fn details_only_show_the_parent_instance_that_could_have_started_the_child() {
        let task = |pid, ppid, birth| ProcessRow {
            pid,
            ppid,
            create_time: ProcessBirthMs(birth),
            ..ProcessRow::default()
        };
        let child = task(41, 12, 3000);
        assert!(is_direct_parent(&task(12, 1, 2000), &child));
        assert!(is_direct_parent(&task(12, 1, 3000), &child));
        assert!(!is_direct_parent(&task(12, 1, 4000), &child));
        assert!(!is_direct_parent(&task(13, 1, 2000), &child));
    }
}
