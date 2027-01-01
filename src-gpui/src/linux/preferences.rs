use super::{
    desktop::{Desktop, icon, panel},
    inventory::{atomic_write, config_home},
    tables::switch,
};
use crate::product_theme::token;
use argus_core::i18n::{self, Locale, text};
use argus_view_logic::page::Page;
use gpui_kit::{
    component::{Theme, ThemeMode, input::Input},
    prelude::FluentBuilder as _,
    *,
};
use serde::{Deserialize, Serialize};
use std::{fs, io};

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Prefs {
    pub theme: String,
    pub auto_updates: bool,
    pub motion: bool,
    pub chart_motion: bool,
    pub language: Option<Locale>,
    pub start: String,
    pub seconds: u64,
    pub vitals: bool,
    pub history: bool,
    pub font: u8,
    pub tray: bool,
    pub taskbar: bool,
    pub desktop: bool,
    pub high: u8,
    pub side: bool,
    pub readings: [bool; 5],
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            auto_updates: true,
            motion: true,
            chart_motion: true,
            language: None,
            start: "processes".into(),
            seconds: 1,
            vitals: true,
            history: true,
            font: 13,
            tray: false,
            taskbar: false,
            desktop: false,
            high: 80,
            side: false,
            readings: [true; 5],
        }
    }
}
impl Prefs {
    pub fn load() -> Self {
        let mut p: Self = config_home()
            .ok()
            .and_then(|d| fs::read(d.join("argus-linux/settings.json")).ok())
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default();
        p.seconds = p.seconds.clamp(1, 10);
        p.font = p.font.clamp(11, 20);
        p.high = p.high.clamp(50, 100);
        p
    }
    fn save(&self) -> io::Result<()> {
        atomic_write(
            &config_home()?.join("argus-linux/settings.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }
    pub fn dark(&self, window: &Window) -> bool {
        self.dark_for(window.appearance())
    }
    fn dark_for(&self, appearance: WindowAppearance) -> bool {
        match self.theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    Language,
    Theme,
    Font,
    Vitals,
    Start,
    Speed,
    History,
    Tray,
    Desktop,
    Taskbar,
    High,
    Navigation,
    Motion,
    ChartMotion,
}
const SETTINGS: &[(&str, &str)] = &[
    ("settings.sections.language", "GlobeIcon"),
    ("settings.sections.startup", "PowerIcon"),
    ("settings.sections.hotkey", "KeyboardIcon"),
    ("settings.sections.privilege", "ShieldIcon"),
    ("settings.sections.data", "DataIcon"),
    ("settings.sections.motion", "TimerIcon"),
];
const COMPONENTS: &[(&str, &str)] = &[
    ("components.sections.tray", "TrayIcon"),
    ("components.sections.desktop", "ComputerIcon"),
    ("components.sections.taskbar", "GaugeIcon"),
    ("components.sections.thresholds", "GaugeIcon"),
    ("components.sections.planned", "NavTopIcon"),
];
impl Desktop {
    pub fn save_prefs(&mut self) {
        if self.prefs.save().is_err() {
            self.notice = Some(text("settings.appearance.saveFailed"));
        }
    }
    pub(super) fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dark = self.prefs.dark(window);
        if dark != self.dark {
            self.dark = dark;
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                Some(window),
                cx,
            );
            cx.notify();
        }
    }

    fn choose(
        &mut self,
        setting: Setting,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match setting {
            Setting::Motion => self.prefs.motion = !self.prefs.motion,
            Setting::ChartMotion => self.prefs.chart_motion = !self.prefs.chart_motion,
            Setting::Language => {
                if let Some(language) = Locale::from_tag(value) {
                    self.prefs.language = Some(language);
                    super::catalog::set_locale(language);
                    self.set_search_hint(window, cx);
                }
            }
            Setting::Theme => {
                self.prefs.theme = value.into();
                self.apply_theme(window, cx);
            }
            Setting::Font => self.prefs.font = value.parse().unwrap_or(13),
            Setting::Navigation => self.prefs.side = value == "side",
            Setting::Start => self.prefs.start = value.into(),
            Setting::Speed => {
                self.prefs.seconds = value.parse().unwrap_or(1);
                self.interval
                    .store(self.prefs.seconds, std::sync::atomic::Ordering::Relaxed);
            }
            Setting::High => self.prefs.high = value.parse().unwrap_or(80),
            Setting::Vitals => self.prefs.vitals = !self.prefs.vitals,
            Setting::History => self.prefs.history = !self.prefs.history,
            Setting::Tray => self.prefs.tray = !self.prefs.tray,
            Setting::Desktop => self.prefs.desktop = !self.prefs.desktop,
            Setting::Taskbar => self.prefs.taskbar = !self.prefs.taskbar,
        }
        self.choice = None;
        self.notice = None;
        self.save_prefs();
        self.update_components(cx);
        cx.notify();
    }
    pub fn preferences_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark;
        let components = self.page == Page::Components;
        let sections = if components { COMPONENTS } else { SETTINGS };
        let mut rail = div()
            .w(px(215.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .child(Input::new(&self.search).prefix(icon("SearchIcon", dark)));
        let mut content = div()
            .id(if components {
                "component-cards"
            } else {
                "setting-cards"
            })
            .track_scroll(&self.section_scroll)
            .on_scroll(cx.listener(|this, _, window, cx| {
                this.picked_section = None;
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            }))
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .pr_2();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut groups = Vec::new();
        for (index, &(key, sym)) in sections.iter().enumerate() {
            let title = text(key);
            let mut cards: Vec<(&str, &str, AnyElement)> = Vec::new();
            let on_off = |s: Setting, active: bool, cx: &mut Context<Self>| {
                div()
                    .id(("toggle-preference", s as usize))
                    .cursor_pointer()
                    .child(switch(active, dark))
                    .aria_label(text(if active {
                        "common.enabled"
                    } else {
                        "common.disabled"
                    }))
                    .on_click(cx.listener(move |this, _, w, cx| this.choose(s, "", w, cx)))
                    .into_any_element()
            };
            if components {
                match index {
                    0 => cards.push((
                        "components.tray.show.title",
                        sym,
                        on_off(Setting::Tray, self.prefs.tray, cx),
                    )),
                    1 => cards.push((
                        "components.desktop.title",
                        sym,
                        on_off(Setting::Desktop, self.prefs.desktop, cx),
                    )),
                    2 => cards.push((
                        "components.taskbar.title",
                        sym,
                        on_off(Setting::Taskbar, self.prefs.taskbar, cx),
                    )),
                    3 => cards.push((
                        "components.thresholds.high",
                        sym,
                        self.choices(
                            Setting::High,
                            [60, 70, 80, 90, 95]
                                .map(|n| (n.to_string(), format!("{n} %")))
                                .to_vec(),
                            self.prefs.high.to_string(),
                            false,
                            cx,
                        ),
                    )),
                    _ => cards.push((
                        "components.planned.lookout.title",
                        sym,
                        text("components.planned.state").into_any_element(),
                    )),
                }
                if index == 1 && self.prefs.desktop {
                    let mut opts = div().flex().gap_1().items_center();
                    for (n, m) in super::performance::Meter::ALL.into_iter().enumerate() {
                        opts = opts.child(
                            div()
                                .id(("widget-reading", n))
                                .px_2()
                                .py_1()
                                .cursor_pointer()
                                .rounded_md()
                                .when(self.prefs.readings[n], |d| {
                                    d.bg(token("control-checked", dark))
                                })
                                .child(m.label())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.prefs.readings[n]
                                        || this.prefs.readings.iter().filter(|v| **v).count() > 1
                                    {
                                        this.prefs.readings[n] = !this.prefs.readings[n];
                                        this.save_prefs();
                                        this.update_components(cx);
                                        cx.notify();
                                    }
                                })),
                        );
                    }
                    cards.push((
                        "components.metrics.title",
                        "GaugeIcon",
                        opts.into_any_element(),
                    ));
                }
            } else {
                match index {
                    0 => {
                        cards.push((
                            "settings.language.title",
                            sym,
                            self.choices(
                                Setting::Language,
                                Locale::ALL
                                    .map(|l| {
                                        let name = text(&format!(
                                            "common.languageName.{}",
                                            l.tag().replace('-', "")
                                        ));
                                        (l.tag().into(), name)
                                    })
                                    .to_vec(),
                                i18n::locale().tag().into(),
                                true,
                                cx,
                            ),
                        ));
                        cards.push((
                            "settings.theme.title",
                            "ThemeIcon",
                            self.choices(
                                Setting::Theme,
                                [
                                    ("system", "settings.vitals.auto"),
                                    ("light", "settings.theme.light"),
                                    ("dark", "settings.theme.dark"),
                                ]
                                .map(|(k, l)| (k.into(), text(l)))
                                .to_vec(),
                                self.prefs.theme.clone(),
                                false,
                                cx,
                            ),
                        ));
                        cards.push((
                            "settings.navigation.title",
                            "NavTopIcon",
                            self.choices(
                                Setting::Navigation,
                                [
                                    ("side", "settings.navigation.side"),
                                    ("top", "settings.navigation.top"),
                                ]
                                .map(|(k, l)| (k.into(), text(l)))
                                .to_vec(),
                                if self.prefs.side {
                                    "side".into()
                                } else {
                                    "top".into()
                                },
                                false,
                                cx,
                            ),
                        ));
                        cards.push((
                            "settings.appearance.fontTitle",
                            "SettingsIcon",
                            self.choices(
                                Setting::Font,
                                (11..=20)
                                    .map(|n| (n.to_string(), format!("{n} px")))
                                    .collect(),
                                self.prefs.font.to_string(),
                                true,
                                cx,
                            ),
                        ));
                        cards.push((
                            "settings.vitals.title",
                            "GaugeIcon",
                            on_off(Setting::Vitals, self.prefs.vitals, cx),
                        ));
                    }
                    1 => cards.push((
                        "settings.startup.startPage.title",
                        sym,
                        self.choices(
                            Setting::Start,
                            Page::ALL
                                .map(|p| (p.to_string(), text(&format!("shell.page.{p}"))))
                                .to_vec(),
                            self.prefs.start.clone(),
                            true,
                            cx,
                        ),
                    )),
                    2 => {
                        cards.push(("settings.hotkey.openApp", sym, self.launch_key_control(cx)));
                        for (k, v) in [
                            ("settings.shortcuts.navigation", "Ctrl + 1 … 9"),
                            ("settings.shortcuts.cyclePages", "Ctrl + Tab"),
                            ("settings.shortcuts.searchTitle", "Ctrl + F"),
                        ] {
                            cards.push((k, sym, v.into_any_element()));
                        }
                    }
                    3 => cards.push((
                        "shell.elevation.standard",
                        sym,
                        "Linux · /proc · sysfs · systemd".into_any_element(),
                    )),
                    5 => {
                        cards.push((
                            "settings.motion.ui.title",
                            sym,
                            on_off(Setting::Motion, self.prefs.motion, cx),
                        ));
                        cards.push((
                            "settings.motion.chart.title",
                            sym,
                            on_off(Setting::ChartMotion, self.prefs.chart_motion, cx),
                        ));
                    }
                    _ => {
                        cards.push((
                            "shell.interval.label",
                            "TimerIcon",
                            self.choices(
                                Setting::Speed,
                                [1, 2, 5, 10]
                                    .map(|n| (n.to_string(), format!("{n} s")))
                                    .to_vec(),
                                self.prefs.seconds.to_string(),
                                false,
                                cx,
                            ),
                        ));
                        cards.push((
                            "settings.data.history.title",
                            "HistoryIcon",
                            on_off(Setting::History, self.prefs.history, cx),
                        ));
                    }
                }
            }
            let group_matches = title.to_lowercase().contains(&query);
            cards.retain(|(label, _, _)| {
                group_matches || text(label).to_lowercase().contains(&query)
            });
            if cards.is_empty() {
                continue;
            }
            let pos = groups.len();
            let active = self
                .picked_section
                .map_or_else(|| self.section_scroll.top_item() == pos, |key| key == index);
            rail = rail.child(
                div()
                    .id(("section-link", index))
                    .rounded_md()
                    .h_9()
                    .flex()
                    .gap_2()
                    .items_center()
                    .px_2()
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(token("layer", dark))
                            .border_l_2()
                            .border_color(token("accent", dark))
                    })
                    .child(icon(sym, dark))
                    .child(title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picked_section = Some(index);
                        this.section_scroll.scroll_to_top_of_item(pos);
                        cx.notify();
                    })),
            );
            let mut section = div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_1()
                .child(div().text_base().py_2().child(title));
            for (label, glyph, right) in cards {
                section = section.child(
                    panel(dark)
                        .min_h(px(64.))
                        .py_2()
                        .px_4()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(icon(glyph, dark))
                        .child(div().flex_1().child(text(label)))
                        .child(right),
                );
            }
            groups.push(section);
        }
        if let Some(last) = groups.pop() {
            // Even the last heading must be able to reach the top of the viewport.
            content = content.children(groups).child(last.min_h_full());
        } else {
            content = content.child(text("settings.search.noMatch"));
        }
        div()
            .size_full()
            .flex()
            .gap_5()
            .pt_2()
            .px_3()
            .child(rail)
            .child(content)
    }
    fn choices(
        &self,
        s: Setting,
        choices: Vec<(String, String)>,
        active: String,
        dropdown: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dark = self.dark;
        let mut items = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .max_w(px(440.))
            .gap_1();
        if dropdown && self.choice != Some(s as usize) {
            let label = choices
                .iter()
                .find(|(k, _)| k == &active)
                .map(|p| p.1.clone())
                .unwrap_or(active);
            return items
                .child(
                    div()
                        .id(("choice-open", s as usize))
                        .rounded_md()
                        .border_1()
                        .border_color(token("stroke", dark))
                        .px_3()
                        .py_1()
                        .cursor_pointer()
                        .child(format!("{label}  ▾"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choice = Some(s as usize);
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        for (i, (value, label)) in choices.into_iter().enumerate() {
            items = items.child(
                div()
                    .id(("preference-value", s as usize * 100 + i))
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .when(value == active, |d| d.bg(token("control-checked", dark)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, w, cx| this.choose(s, &value, w, cx))),
            );
        }
        if dropdown && self.prefs.motion {
            items
                .with_animation(
                    ("choice-reveal", s as usize),
                    Animation::new(std::time::Duration::from_millis(150)),
                    |d, t| d.opacity(0.35 + t * 0.65),
                )
                .into_any_element()
        } else {
            items.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Prefs;
    use gpui_kit::WindowAppearance;

    #[test]
    fn system_theme_follows_each_appearance() {
        let system = Prefs::default();
        assert!(!system.dark_for(WindowAppearance::Light));
        assert!(system.dark_for(WindowAppearance::Dark));
        assert!(system.dark_for(WindowAppearance::VibrantDark));
        let light = Prefs {
            theme: "light".into(),
            ..Prefs::default()
        };
        assert!(!light.dark_for(WindowAppearance::Dark));
        let dark = Prefs {
            theme: "dark".into(),
            ..Prefs::default()
        };
        assert!(dark.dark_for(WindowAppearance::Light));
    }
}
