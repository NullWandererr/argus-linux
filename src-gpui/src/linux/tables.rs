use std::{io, sync::Arc, time::Instant};

use super::{
    desktop::{Desktop, icon, panel, tool},
    inventory::{self, Entry, Target},
};
use crate::product_theme::token;
use argus_core::{i18n::text, tr};
use argus_view_logic::page::Page;
use gpui_kit::{prelude::FluentBuilder as _, *};

const SERVICE: &[(&str, f32)] = &[
    ("services.column.display", 2.4),
    ("common.name", 1.9),
    ("processes.column.pid.label", 0.7),
    ("common.status", 1.2),
    ("services.column.startType", 1.25),
    ("startup.column.location", 1.05),
];
const STARTUP: &[(&str, f32)] = &[
    ("common.name", 1.65),
    ("startup.column.publisher", 1.),
    ("common.status", 1.1),
    ("startup.column.location", 1.7),
    ("common.command", 3.2),
];
const NETWORK: &[(&str, f32)] = &[
    ("connections.column.process", 1.9),
    ("processes.column.pid.label", 0.6),
    ("connections.column.protocol", 0.85),
    ("connections.column.localAddress", 1.7),
    ("connections.column.localPort", 1.),
    ("connections.column.remoteAddress", 1.7),
    ("connections.column.remotePort", 1.),
    ("common.status", 1.25),
];

#[derive(Default)]
pub(super) struct Table {
    data: Vec<Entry>,
    visible: Arc<Vec<(usize, usize)>>,
    grouped: bool,
    open_groups: std::collections::HashSet<String>,
    column: usize,
    reverse: bool,
    pub filter: usize,
    selection: Option<String>,
    generation: u64,
    busy: bool,
    pub last: Option<Instant>,
    loaded: bool,
    load_error: Option<String>,
    action_error: Option<String>,
    action: bool,
}

fn filter_keys(page: Page) -> &'static [(&'static str, &'static str)] {
    match page {
        Page::Services => &[
            ("services.filter.all", ""),
            ("services.filter.running", "active"),
            ("services.filter.stopped", "inactive"),
        ],
        Page::Startup => &[
            ("startup.locationFilter.all", ""),
            ("common.enabled", "on"),
            ("common.disabled", "off"),
        ],
        _ => &[
            ("connections.filter.all.label", ""),
            ("connections.filter.listen.label", "listen"),
            ("connections.filter.established.label", "established"),
        ],
    }
}

impl Table {
    pub fn reset(&mut self) {
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            generation,
            ..Self::default()
        };
    }
    pub fn arrange(&mut self, page: Page, query: &str) {
        let query = query.trim().to_lowercase();
        let group = filter_keys(page).get(self.filter).map_or("", |p| p.1);
        let mut keys: Vec<_> = self
            .data
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (group.is_empty() || r.group == group)
                    && (query.is_empty()
                        || r.cells.iter().any(|c| c.to_lowercase().contains(&query)))
            })
            .map(|(i, _)| i)
            .collect();
        keys.sort_by_cached_key(|&i| {
            let val = &self.data[i].cells[self.column];
            (
                val.parse::<u64>().ok(),
                val.to_lowercase(),
                self.data[i].id.clone(),
            )
        });
        if self.reverse {
            keys.reverse();
        }
        let mut visible = Vec::new();
        if self.grouped && page == Page::Network {
            let mut positions = std::collections::HashMap::new();
            let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
            for i in keys {
                let name = self.data[i].cells[0].as_str();
                let slot = positions.entry(name).or_insert_with(|| {
                    groups.push((name, Vec::new()));
                    groups.len() - 1
                });
                groups[*slot].1.push(i);
            }
            self.open_groups
                .retain(|name| positions.contains_key(name.as_str()));
            for (name, items) in groups {
                visible.push((items[0], items.len()));
                if self.open_groups.contains(name) {
                    visible.extend(items.into_iter().map(|i| (i, 0)));
                }
            }
        } else {
            visible.extend(keys.into_iter().map(|i| (i, 0)));
        }
        self.visible = Arc::new(visible);
    }
}

impl Desktop {
    pub(super) fn refresh_table(&mut self, cx: &mut Context<Self>) {
        let page = self.page;
        if !matches!(page, Page::Services | Page::Startup | Page::Network) || self.table.busy {
            return;
        }
        self.table.last = Some(Instant::now());
        self.table.busy = true;
        let generation = self.table.generation;
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || inventory::collect(page)).await;
            let _ = this.update(cx, |this, cx| {
                if this.page != page || this.table.generation != generation {
                    return;
                }
                this.table.busy = false;
                if this.table.last.is_none() {
                    // A completed action invalidated this read while it was in flight.
                    this.refresh_table(cx);
                    return;
                }
                this.table.loaded = true;
                match result {
                    Ok(rows) => {
                        this.table.load_error = None;
                        this.table.data = rows;
                        this.table.arrange(page, &this.search.read(cx).value());
                    }
                    Err(err) => {
                        this.table.load_error = Some(err.to_string());
                        this.table.data.clear();
                        this.table.visible = Arc::default();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn inventory_action(
        &mut self,
        work: impl FnOnce() -> io::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.table.action {
            return;
        }
        self.table.action = true;
        let generation = self.table.generation;
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(work).await;
            let _ = this.update(cx, |this, cx| {
                if this.table.generation != generation {
                    return;
                }
                this.table.action = false;
                this.table.action_error = result.err().map(|e| e.to_string());
                this.table.last = None;
                this.refresh_table(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn inventory_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let mut bar = div().flex().gap_1().items_center();
        let selected = self
            .table
            .selection
            .as_ref()
            .and_then(|id| self.table.data.iter().find(|r| &r.id == id));
        if self.page == Page::Services {
            for (verb, symbol, label) in [
                ("start", "PlayIcon", "services.control.start"),
                ("stop", "StopIcon", "services.control.stop"),
                ("restart", "RestartIcon", "services.control.restart"),
            ] {
                let unit = selected
                    .and_then(|r| inventory::service_control(&r.target, verb))
                    .map(str::to_owned);
                let mut control = tool(verb, symbol, text(label), false, dark);
                if let Some(unit) = unit.filter(|_| !self.table.action) {
                    control = control.on_click(cx.listener(move |this, _, _, cx| {
                        let unit = unit.clone();
                        this.inventory_action(move || inventory::service_action(&unit, verb), cx);
                    }));
                } else {
                    control = control.opacity(0.35).cursor_default();
                }
                bar = bar.child(control);
            }
        }
        let filters = filter_keys(self.page);
        if self.page == Page::Network {
            for (grouped, id, symbol, label) in [
                (true, "group-apps", "AppsIcon", "shell.viewMode.apps.label"),
                (false, "group-list", "ListIcon", "shell.viewMode.list.label"),
            ] {
                bar = bar.child(
                    tool(id, symbol, text(label), self.table.grouped == grouped, dark).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.table.grouped = grouped;
                            this.table.arrange(this.page, &this.search.read(cx).value());
                            cx.notify();
                        }),
                    ),
                );
            }
        }
        bar.child(
            div()
                .id("entry-filter")
                .flex()
                .gap_1()
                .items_center()
                .cursor_pointer()
                .px_2()
                .child(icon("FilterIcon", dark))
                .child(text(filters[self.table.filter].0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.table.filter = (this.table.filter + 1) % filter_keys(this.page).len();
                    this.table.arrange(this.page, &this.search.read(cx).value());
                    cx.notify();
                })),
        )
    }

    pub(super) fn inventory_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page;
        let (cols, loading, empty) = match page {
            Page::Services => (SERVICE, "services.loading", "services.noMatch"),
            Page::Startup => (STARTUP, "startup.loading", "startup.noMatch"),
            _ => (NETWORK, "connections.loading", "connections.noMatch"),
        };
        let dark = self.dark;
        let mut header = div()
            .flex()
            .items_center()
            .h_10()
            .flex_shrink_0()
            .border_b_1()
            .border_color(token("stroke", dark));
        for (i, &(key, weight)) in cols.iter().enumerate() {
            let mark = if self.table.column != i {
                ""
            } else if self.table.reverse {
                " ↓"
            } else {
                " ↑"
            };
            header = header.child(
                cell(weight)
                    .id(("entry-col", i))
                    .cursor_pointer()
                    .text_color(token("ink-2", dark))
                    .child(format!("{}{mark}", text(key)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.table.reverse = this.table.column == i && !this.table.reverse;
                        this.table.column = i;
                        this.table.arrange(this.page, &this.search.read(cx).value());
                        cx.notify();
                    })),
            );
        }
        let total = self.table.data.len();
        let summary = match page {
            Page::Services => tr!(
                "services.summary",
                running = self
                    .table
                    .data
                    .iter()
                    .filter(|r| r.group == "active")
                    .count(),
                total = total
            ),
            Page::Startup => tr!(
                "startup.summary",
                enabled = self.table.data.iter().filter(|r| r.group == "on").count(),
                total = total
            ),
            _ => format!("{} · {total}", text("shell.page.network")),
        };
        let error = self
            .table
            .load_error
            .as_ref()
            .or(self.table.action_error.as_ref());
        let mut body = panel(dark).size_full().overflow_hidden().child(header);
        if self.table.visible.is_empty() {
            body =
                body.child(
                    div()
                        .flex_1()
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_color(token("ink-2", dark))
                        .child(error.cloned().unwrap_or_else(|| {
                            text(if self.table.loaded { empty } else { loading })
                        })),
                );
        } else {
            body = body.child(
                uniform_list(
                    "inventory-rows",
                    self.table.visible.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .filter_map(|index| {
                                let &(row, count) = this.table.visible.get(index)?;
                                let r = this.table.data.get(row)?;
                                if count > 0 {
                                    let name = r.cells[0].clone();
                                    let open = this.table.open_groups.contains(&name);
                                    return Some(
                                        div()
                                            .id(("socket-group", index))
                                            .h(px(32.))
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .px_2()
                                            .cursor_pointer()
                                            .child(if open { "▾" } else { "▸" })
                                            .child(icon("AppIcon", dark))
                                            .child(format!("{name}  ·  {count}"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.table.open_groups.remove(&name) {
                                                    this.table.open_groups.insert(name.clone());
                                                }
                                                this.table.arrange(
                                                    this.page,
                                                    &this.search.read(cx).value(),
                                                );
                                                cx.notify();
                                            })),
                                    );
                                }
                                let pid = if matches!(r.target, Target::Socket) {
                                    r.cells[1].parse::<u32>().ok()
                                } else {
                                    None
                                };
                                let id = r.id.clone();
                                let mut line = div()
                                    .id(("entry", index))
                                    .h(px(32.))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .when(this.table.selection.as_ref() == Some(&id), |d| {
                                        d.bg(token("control-checked", dark))
                                    })
                                    .hover(|d| d.bg(token("hover", dark)))
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, w, cx| {
                                            if event.click_count() == 2
                                                && let Some(pid) = pid
                                            {
                                                this.locate_process(pid, w, cx);
                                                return;
                                            }
                                            this.table.selection = Some(id.clone());
                                            cx.notify();
                                        },
                                    ));
                                for (i, (&(_, weight), value)) in
                                    cols.iter().zip(&r.cells).enumerate()
                                {
                                    let mut c = cell(weight).flex().gap_2().items_center();
                                    match &r.target {
                                        Target::Startup {
                                            source,
                                            hidden,
                                            eligible,
                                        } if i == 2 && *eligible => {
                                            let path = source.clone();
                                            let prev = *hidden;
                                            c = c.child(
                                                div()
                                                    .id(("startup-switch", index))
                                                    .cursor_pointer()
                                                    .child(switch(!prev, dark))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            let path = path.clone();
                                                            this.inventory_action(
                                                                move || {
                                                                    inventory::toggle_startup(
                                                                        &path, prev,
                                                                    )
                                                                },
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            );
                                        }
                                        Target::Startup { .. } if i == 2 => {
                                            c = c.child(
                                                div().opacity(0.4).child(switch(false, dark)),
                                            );
                                        }
                                        Target::Startup { .. } | Target::Socket if i == 0 => {
                                            c = c.child(icon("AppIcon", dark));
                                        }
                                        Target::Service { .. } if i == 3 => {
                                            c = c.child(dot(r.group == "active", dark));
                                        }
                                        Target::Socket if i == 7 => {
                                            c = c.child(dot(r.group == "established", dark));
                                        }
                                        _ => {}
                                    }
                                    line = line.child(
                                        c.child(div().min_w_0().truncate().child(value.clone())),
                                    );
                                }
                                Some(line)
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0(),
            );
        }
        body.child(
            div()
                .h_7()
                .flex_shrink_0()
                .flex()
                .items_center()
                .px_3()
                .border_t_1()
                .border_color(token("stroke", dark))
                .text_xs()
                .text_color(token("ink-2", dark))
                .child(error.cloned().unwrap_or(summary)),
        )
    }
}
fn cell(weight: f32) -> Div {
    div().flex_basis(px(0.)).flex_grow(weight).min_w_0().px_2()
}
fn dot(on: bool, dark: bool) -> Div {
    div().size(px(7.)).flex_shrink_0().rounded_full().bg(if on {
        rgb(0x24ad6a).into()
    } else {
        token("ink-3", dark)
    })
}
pub(super) fn switch(on: bool, dark: bool) -> super::animation::Switch {
    super::animation::Switch { on, dark }
}
