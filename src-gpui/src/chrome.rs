use argus_view_logic::page::Page;
use gpui_kit::{Pixels, px};

/// Navigation order and product icon names shared by the desktop hosts.
pub(crate) const PAGES: [(Page, &str); 9] = [
    (Page::Processes, "ProcessesIcon"),
    (Page::Performance, "PulseIcon"),
    (Page::Services, "ServicesIcon"),
    (Page::Startup, "PowerIcon"),
    (Page::Network, "GlobeIcon"),
    (Page::History, "HistoryIcon"),
    (Page::Components, "ComponentsIcon"),
    (Page::Settings, "SettingsIcon"),
    (Page::About, "InfoIcon"),
];

pub(crate) fn dimension(key: &str) -> Pixels {
    px(crate::product_theme::design()["layout"][key]
        .as_f64()
        .expect("product layout dimension") as f32)
}
