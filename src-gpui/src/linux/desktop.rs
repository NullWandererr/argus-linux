use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use argus_core::{Snapshot, i18n::text, tr};
use argus_view_logic::{
    columns::ProcessColumn,
    model::{ProcessOptions, Row, linux_process_rows, tree_parents},
    page::Page,
    views::ProcessView,
};
use gpui_kit::{
    component::{
        Icon, TitleBar,
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder as _,
    *,
};

use super::{
    assets,
    performance::{Device, Meter, Meters},
};
use crate::{
    chrome::{PAGES, dimension},
    product_theme::token,
};

#[derive(serde::Deserialize)]
pub(super) struct DesktopEntry {
    id: Option<Arc<str>>,
    name: Option<Arc<str>>,
    publisher: Option<Arc<str>>,
    pub(super) icon: Option<std::path::PathBuf>,
}

fn desktop_entry<'a>(
    entries: &'a HashMap<String, DesktopEntry>,
    process: &argus_core::ProcessRow,
) -> Option<&'a DesktopEntry> {
    if let Some(id) = process
        .app_id
        .as_deref()
        .filter(|id| id.starts_with("flatpak:"))
    {
        return entries.get(id);
    }
    entries.get(process.path.as_deref()?)
}

pub(super) struct Desktop {
    pub snapshot: Arc<Snapshot>,
    pub search: Entity<InputState>,
    pub(super) focus: FocusHandle,
    pub(super) launch_key: super::launch_key::Editor,
    pub page: Page,
    pub view: ProcessView,
    pub order: ProcessColumn,
    pub descending: bool,
    pub expanded: HashSet<String>,
    pub selected: Option<String>,
    pub(super) desktop_entries: HashMap<String, DesktopEntry>,
    pub(super) selected_readings: super::processes::SelectedReadings,
    pub details_open: bool,
    pub rows: Arc<Vec<Row>>,
    pub meters: Meters,
    pub device: Meter,
    pub selected_device: Option<String>,
    pub logical_cpu_view: bool,
    pub gpu_info_open: bool,
    pub dark: bool,
    pub(super) paused: bool,
    pub(super) plots: Vec<Entity<super::performance::LivePlot>>,
    pub(super) movement: super::animation::Movement,
    pub table: super::tables::Table,
    pub prefs: super::preferences::Prefs,
    pub timeline: super::timeline::Timeline,
    pub components: super::components::Components,
    pub interval: Arc<std::sync::atomic::AtomicU64>,
    pub activate: smol::channel::Sender<String>,
    pub item_error: smol::channel::Sender<(bool, String)>,
    pub notice: Option<String>,
    pub(super) update: super::update::Updates,
    pub choice: Option<usize>,
    pub section_scroll: ScrollHandle,
    pub picked_section: Option<usize>,
    queries: HashMap<Page, String>,
}

impl Desktop {
    pub(super) fn show_device(&mut self, device: Device) {
        self.device = device.meter;
        self.selected_device = device.identity(&self.snapshot).map(str::to_owned);
    }

    pub fn new(
        snapshot: Snapshot,
        receive: smol::channel::Receiver<Snapshot>,
        dark: bool,
        smoke: bool,
        prefs: super::preferences::Prefs,
        timeline: super::timeline::Timeline,
        interval: Arc<std::sync::atomic::AtomicU64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(text("shell.search.processes")));
        let focus = cx.focus_handle();
        if !smoke {
            focus.focus(window, cx);
        }
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && matches!(this.page, Page::Performance | Page::Processes)
            {
                for plot in &this.plots {
                    plot.update(cx, |_, cx| cx.notify());
                }
            }
        })
        .detach();
        cx.observe_window_appearance(window, |this, window, cx| this.apply_theme(window, cx))
            .detach();
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                if this.page == Page::Processes {
                    this.rebuild(cx);
                } else if this.page.is_list() {
                    this.table.arrange(this.page, &this.search.read(cx).value());
                } else if matches!(this.page, Page::Settings | Page::Components) {
                    this.picked_section = None;
                    this.section_scroll.scroll_to_top_of_item(0);
                }
                cx.notify();
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(snapshot) = receive.recv().await {
                if this
                    .update_in(cx, |this, _, cx| {
                        this.timeline.push(&snapshot, this.prefs.history);
                        if !this.paused {
                            this.record(snapshot, cx);
                            if this.table.last.is_none_or(|t| {
                                t.elapsed().as_secs()
                                    >= if this.page == Page::Network { 3 } else { 12 }
                            }) {
                                this.refresh_table(cx);
                            }
                            cx.notify();
                        }
                        this.update_components(cx);
                        if smoke && this.snapshot.seq >= 3 {
                            assert!(this.snapshot.system.mem_total > 0 && !this.rows.is_empty());
                            println!(
                                "Argus: {} processes, {} logical CPUs, {} recorded samples",
                                this.snapshot.processes.len(),
                                this.snapshot.system.logical_cpus,
                                this.meters.count(Meter::Cpu)
                            );
                            cx.quit();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (activate, activated) = smol::channel::bounded(1);
        let (item_error, errors) = smol::channel::bounded(4);
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(token) = activated.recv().await {
                if this
                    .update_in(cx, |_, w, _| super::instance::present(w, token))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok((panel, msg)) = errors.recv().await {
                if this
                    .update(cx, |this, cx| {
                        if panel {
                            this.prefs.taskbar = false;
                        } else {
                            this.prefs.tray = false;
                        }
                        this.notice = Some(format!("StatusNotifier · {msg}"));
                        this.save_prefs();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let first_page = Page::named(&prefs.start).unwrap_or_default();
        cx.spawn(async move |owner, cx| {
            let icons = smol::unblock(|| {
                let result = std::process::Command::new("python3")
                    .args(["-I", "-c", include_str!("application_icons.py")])
                    .output()
                    .ok()?;
                result.status.success().then_some(())?;
                serde_json::from_slice(&result.stdout).ok()
            })
            .await;
            if let Some(icons) = icons {
                let _ = owner.update(cx, |this, cx| {
                    this.desktop_entries = icons;
                    Self::apply_desktop_entries(
                        &this.desktop_entries,
                        Arc::make_mut(&mut this.snapshot),
                    );
                    this.rebuild(cx);
                    this.record_selected_readings();
                    cx.notify();
                });
            }
        })
        .detach();
        let mut desktop = Self {
            snapshot: Arc::new(Snapshot::default()),
            search,
            focus,
            launch_key: Default::default(),
            page: Page::Processes,
            view: ProcessView::List,
            order: ProcessColumn::Cpu,
            descending: true,
            expanded: HashSet::new(),
            selected: None,
            desktop_entries: HashMap::new(),
            selected_readings: Default::default(),
            details_open: true,
            rows: Arc::new(Vec::new()),
            meters: Meters::default(),
            plots: Vec::new(),
            movement: Default::default(),
            device: Meter::Cpu,
            selected_device: None,
            logical_cpu_view: false,
            gpu_info_open: false,
            dark,
            paused: false,
            table: Default::default(),
            prefs,
            timeline,
            interval,
            components: Default::default(),
            activate,
            item_error,
            notice: None,
            update: super::update::Updates::new(),
            choice: None,
            section_scroll: ScrollHandle::new(),
            picked_section: None,
            queries: HashMap::new(),
        };
        if !smoke && std::env::var_os("ARGUS_PROBE_SESSION").is_none() {
            desktop.schedule_updates(cx);
        }
        desktop.record(snapshot, cx);
        desktop.navigate(first_page, window, cx);
        desktop
    }

    pub(super) fn set_search_hint(&self, w: &mut Window, cx: &mut Context<Self>) {
        let key = match self.page {
            Page::Services => "services.search",
            Page::Startup => "startup.search",
            Page::Network => "connections.search",
            Page::Settings => "settings.search.placeholder",
            Page::Components => "shell.search.short",
            _ => "shell.search.processes",
        };
        self.search
            .update(cx, |s, cx| s.set_placeholder(text(key), w, cx));
    }

    pub(super) fn navigate(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        self.queries
            .insert(self.page, self.search.read(cx).value().to_string());
        self.page = page;
        if page != Page::Processes {
            self.selected_readings = Default::default();
        }
        self.launch_key.recording = false;
        if page == Page::Settings {
            self.update_launch_key(None, cx);
        }
        self.table.reset();
        self.choice = None;
        self.section_scroll = ScrollHandle::new();
        self.picked_section = None;
        let query = self.queries.get(&page).cloned().unwrap_or_default();
        self.search.update(cx, |s, cx| s.set_value(query, w, cx));
        self.set_search_hint(w, cx);
        self.focus.focus(w, cx);
        if page == Page::Processes {
            self.rebuild(cx);
        } else {
            self.refresh_table(cx);
        }
        cx.notify();
    }

    pub(super) fn locate_process(&mut self, pid: u32, w: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Page::Processes, w, cx);
        self.view = ProcessView::List;
        self.search
            .update(cx, |s, cx| s.set_value(pid.to_string(), w, cx));
        self.rebuild(cx);
        self.selected = self
            .rows
            .iter()
            .find(|r| r.pid() == Some(pid))
            .map(|r| r.key.clone());
        self.details_open = true;
        self.record_selected_readings();
        cx.notify();
    }

    pub(super) fn desktop_entry(&self, process: &argus_core::ProcessRow) -> Option<&DesktopEntry> {
        desktop_entry(&self.desktop_entries, process)
    }

    fn apply_desktop_entries(entries: &HashMap<String, DesktopEntry>, snapshot: &mut Snapshot) {
        for process in &mut snapshot.processes {
            if let Some(entry) = desktop_entry(entries, process) {
                process.description = entry.name.clone();
                process.company = entry.publisher.clone();
                if process.app_id.is_none() {
                    process.app_id = entry.id.clone();
                }
            }
        }
    }

    fn record(&mut self, mut snapshot: Snapshot, cx: &mut Context<Self>) {
        self.plots.resize_with(
            5 + snapshot.hardware.gpus.len().max(1)
                + snapshot.hardware.disks.len()
                + snapshot.hardware.nics.len(),
            || cx.new(|_| Default::default()),
        );
        Self::apply_desktop_entries(&self.desktop_entries, &mut snapshot);
        self.meters.record(&snapshot, self.prefs.seconds);
        self.snapshot = Arc::new(snapshot);
        if self.page == Page::Processes {
            if self.view == ProcessView::Tree && !self.expanded.is_empty() {
                let parents = tree_parents(&self.snapshot.processes);
                self.expanded.retain(|key| parents.contains(key));
            }
            self.rebuild(cx);
            self.record_selected_readings();
        }
    }

    pub fn rebuild(&mut self, cx: &App) {
        let search = self.search.read(cx).value();
        let empty = HashSet::new();
        self.rows = Arc::new(linux_process_rows(
            &self.snapshot,
            ProcessOptions {
                mode: self.view,
                query: search.trim(),
                sort: self.order,
                descending: self.descending,
                expanded: &self.expanded,
                tree_expanded: &self.expanded,
                sections: &empty,
                hosted: &HashMap::new(),
                visibility: None,
                featured: None,
                users: None,
                user_folds: &empty,
                open: false,
            },
        ));
    }

    fn title_bar(&self, window: &Window) -> impl IntoElement {
        let dark = self.dark;
        let search_width = dimension("searchWidth").min(window.viewport_size().width * 0.45);
        let search_left = (window.viewport_size().width - search_width) / 2. - px(12.);
        TitleBar::new().h(dimension("toolbarHeight")).child(
            div()
                .relative()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .pl_3()
                .child(
                    div()
                        .w(px(100.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(crate::logo::logo(24.))
                        .child(div().text_base().child("Argus")),
                )
                .when(self.page.is_list(), |d| {
                    d.child(
                        div().absolute().left(search_left).top(px(7.)).child(
                            Input::new(&self.search)
                                .w(search_width)
                                .prefix(icon("SearchIcon", dark))
                                .suffix(
                                    div()
                                        .text_xs()
                                        .text_color(token("ink-2", dark))
                                        .child("Ctrl+F"),
                                ),
                        ),
                    )
                }),
        )
    }

    fn navigation(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let narrow = window.viewport_size().width < px(1100.);
        div()
            .flex()
            .items_center()
            .h(px(38.))
            .mx_3()
            .gap_1()
            .flex_shrink_0()
            .children(
                PAGES
                    .into_iter()
                    .filter(|_| !self.prefs.side)
                    .map(|(page, symbol)| {
                        let selected = page == self.page;
                        let label = text(&format!("shell.page.{page}"));
                        div()
                            .id(page.as_str())
                            .relative()
                            .h(px(34.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_md()
                            .px_3()
                            .text_color(token(if selected { "ink" } else { "ink-2" }, dark))
                            .aria_label(label.clone())
                            .child(if narrow {
                                icon(symbol, dark).into_any_element()
                            } else {
                                label.into_any_element()
                            })
                            .when(selected, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .w(dimension("navigationIndicatorWidth"))
                                        .h(dimension("navigationIndicatorHeight"))
                                        .child(self.movement.nav.indicator(
                                            page as usize,
                                            token("accent", dark),
                                            self.prefs.motion,
                                        )),
                                )
                            })
                            .cursor_pointer()
                            .hover(|d| d.bg(token("hover", dark)))
                            .on_click(cx.listener(move |this, _, w, cx| this.navigate(page, w, cx)))
                    }),
            )
            .child(div().flex_1())
            .when(self.page == Page::History, |d| {
                d.child(self.history_tools(cx))
            })
            .when(
                matches!(self.page, Page::Services | Page::Startup | Page::Network),
                |d| d.child(self.inventory_tools(cx)),
            )
            .when(self.page == Page::Processes, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .p(px(2.))
                        .rounded_md()
                        .bg(token("control", dark))
                        .children(
                            [
                                (ProcessView::Apps, "AppsIcon"),
                                (ProcessView::Tree, "TreeIcon"),
                                (ProcessView::List, "ListIcon"),
                            ]
                            .map(|(mode, symbol)| {
                                tool(
                                    mode.as_str(),
                                    symbol,
                                    text(&format!("shell.viewMode.{}.label", mode.as_str())),
                                    self.view == mode,
                                    dark,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if this.view != mode {
                                            this.expanded.clear();
                                            this.view = mode;
                                            this.rebuild(cx);
                                            cx.notify();
                                        }
                                    },
                                ))
                            }),
                        ),
                )
                .child(
                    tool(
                        "process-details",
                        "PanelIcon",
                        text("shell.details.label"),
                        self.details_open,
                        dark,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.details_open = !this.details_open;
                        cx.notify();
                    })),
                )
            })
    }

    fn status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let system = &self.snapshot.system;
        let update = if self.paused {
            text("shell.status.paused")
        } else {
            tr!("shell.status.interval", seconds = self.prefs.seconds)
        };
        div()
            .h_8()
            .px_4()
            .gap_4()
            .flex()
            .items_center()
            .text_xs()
            .flex_shrink_0()
            .text_color(token("ink-2", dark))
            .child(
                div()
                    .px_2()
                    .rounded_full()
                    .border_1()
                    .border_color(token("stroke", dark))
                    .child(format!("v{}", super::release_version())),
            )
            .child(format!(
                "{} {}",
                text("shell.status.threads"),
                system.thread_count
            ))
            .child(format!(
                "{} {}",
                text("shell.status.cached"),
                amount(system.cached)
            ))
            .child(format!(
                "{} {}",
                text("shell.status.uptime"),
                duration(system.uptime_ms)
            ))
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_2()
                    .h_6()
                    .rounded_full()
                    .border_1()
                    .border_color(token("stroke", dark))
                    .child(update)
                    .child(
                        tool(
                            "pause",
                            if self.paused { "PlayIcon" } else { "PauseIcon" },
                            text(if self.paused {
                                "shell.resume"
                            } else {
                                "shell.pause"
                            }),
                            false,
                            dark,
                        )
                        .h_5()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.paused = !this.paused;
                            this.meters.pause(this.paused);
                            cx.notify();
                        })),
                    ),
            )
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.prefs.motion && !cx.reduce_motion();
        super::animation::configure(enabled, cx);
        let body = match self.page {
            Page::Performance => self.performance_page(window, cx).into_any_element(),
            Page::Services | Page::Startup | Page::Network => {
                self.inventory_page(cx).into_any_element()
            }
            Page::History if self.timeline.watch_page => self.watch_page(cx).into_any_element(),
            Page::History => self.history_page(cx).into_any_element(),
            Page::Settings | Page::Components => self.preferences_page(cx).into_any_element(),
            Page::About => div()
                .id("about-linux")
                .size_full()
                .p_4()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_xl()
                        .child(format!("Argus Linux {}", super::release_version())),
                )
                .child(self.update_panel(false, cx))
                .child(tr!(
                    "settings.about.linuxCredits",
                    port = "NullWanderer",
                    upstream = "Ray-lea"
                ))
                .child(format!(
                    "{} · {}",
                    text("settings.about.license.title"),
                    env!("CARGO_PKG_LICENSE")
                ))
                .child(
                    div().flex().flex_wrap().gap_4().children(
                        [
                            (
                                "argus-website",
                                "settings.about.links.website.title",
                                env!("CARGO_PKG_HOMEPAGE"),
                            ),
                            (
                                "argus-source",
                                "settings.about.links.repository.title",
                                env!("CARGO_PKG_REPOSITORY"),
                            ),
                        ]
                        .map(|(id, key, url)| {
                            div()
                                .id(id)
                                .text_color(token("accent", self.dark))
                                .cursor_pointer()
                                .hover(|d| d.underline())
                                .child(text(key))
                                .on_click(move |_, _, cx| cx.open_url(url))
                        }),
                    ),
                )
                .into_any_element(),
            Page::Processes => self.processes_page(window, cx).into_any_element(),
        };
        div()
            .id("argus-root")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(token("window-bg", self.dark))
            .text_color(token("ink", self.dark))
            .text_size(px(self.prefs.font as f32))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.page == Page::Settings
                    && this.launch_key.recording
                    && this.focus.is_focused(window)
                {
                    this.capture_launch_key(&event.keystroke, cx);
                    cx.stop_propagation();
                    return;
                }
                if !event.keystroke.modifiers.control {
                    return;
                }
                let key = event.keystroke.key.as_str();
                if let Some(page) = key
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|n| Page::ALL.get(n))
                {
                    this.navigate(*page, window, cx);
                    cx.stop_propagation();
                } else if key == "tab" {
                    this.navigate(this.page.cycle(event.keystroke.modifiers.shift), window, cx);
                    cx.stop_propagation();
                } else if key == "f" {
                    if !this.page.is_list()
                        && !matches!(this.page, Page::Settings | Page::Components)
                    {
                        this.navigate(Page::Processes, window, cx);
                    }
                    this.search.read(cx).focus_handle(cx).focus(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(self.title_bar(window))
            .child(self.navigation(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .mx_3()
                    .when(self.prefs.side, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .pr_2()
                                .children(PAGES.map(|(page, symbol)| {
                                    tool(
                                        page.as_str(),
                                        symbol,
                                        text(&format!("shell.page.{page}")),
                                        self.page == page,
                                        self.dark,
                                    )
                                    .on_click(
                                        cx.listener(move |this, _, w, cx| {
                                            this.navigate(page, w, cx)
                                        }),
                                    )
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .child(body),
                    ),
            )
            .when_some(self.notice.clone(), |d, msg| {
                d.child(div().px_4().child(msg))
            })
            .when(self.update.banner() && self.page != Page::About, |d| {
                d.child(self.update_panel(true, cx))
            })
            .child(self.status(cx))
    }
}

pub(super) fn icon(name: &str, dark: bool) -> Icon {
    Icon::empty()
        .path(assets::icon_path(name))
        .size_4()
        .text_color(token("ink", dark))
}

pub(super) fn tool(
    id: &'static str,
    symbol: &'static str,
    label: String,
    active: bool,
    dark: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h_7()
        .w_8()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .aria_label(label.clone())
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
        })
        .when(active, |d| d.bg(token("control-checked", dark)))
        .hover(|d| d.bg(token("hover-strong", dark)))
        .child(super::animation::ToolIcon { symbol, dark })
}

pub(super) fn panel(dark: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(token("stroke", dark))
        .bg(token("layer", dark))
}

pub(super) fn amount(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1024. * 1024. * 1024. {
        format!("{:.1} GiB", bytes / (1024. * 1024. * 1024.))
    } else if bytes >= 1024. * 1024. {
        format!("{:.1} MiB", bytes / (1024. * 1024.))
    } else if bytes >= 1024. {
        format!("{:.1} KiB", bytes / 1024.)
    } else {
        format!("{bytes:.0} B")
    }
}

pub(super) fn rate(bytes: u64) -> String {
    format!("{}/s", amount(bytes))
}

pub(super) fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    let hours = seconds / 3600;
    format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60)
}
