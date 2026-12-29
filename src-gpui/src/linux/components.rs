use super::{desktop::Desktop, performance::Meter};
use crate::product_theme::token;
use argus_core::{Snapshot, i18n::text};
use gpui_kit::{component::TitleBar, prelude::FluentBuilder as _, *};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Reading {
    cpu: f32,
    high: u8,
    tip: String,
}
struct Item {
    token: Mutex<String>,
    panel: bool,
    reading: Arc<Mutex<Reading>>,
    activate: smol::channel::Sender<String>,
}

// Each enabled item has its own bus connection and standard object path.
#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "SystemServices"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        if self.panel { "argus-load" } else { "argus" }
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property)]
    fn title(&self) -> String {
        if self.panel {
            format!("Argus · {:.0} %", self.reading.lock().unwrap().cpu)
        } else {
            "Argus".into()
        }
    }
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        if self.panel {
            ""
        } else {
            "utilities-system-monitor"
        }
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let r = self.reading.lock().unwrap();
        let mut pixels = vec![0; 32 * 32 * 4];
        let n = (r.cpu.clamp(0., 100.) * 0.26).round() as usize;
        let bar = if r.cpu >= r.high as f32 {
            [255, 236, 141, 55]
        } else {
            [255, 58, 162, 234]
        };
        for y in 4..28 {
            for x in 2..30 {
                let i = (y * 32 + x) * 4;
                let color = if x == 2 || x == 29 || y == 4 || y == 27 {
                    [255, 150, 160, 169]
                } else if x < 3 + n {
                    bar
                } else {
                    [230, 44, 49, 56]
                };
                pixels[i..i + 4].copy_from_slice(&color);
            }
        }
        vec![(32, 32, pixels)]
    }
    #[zbus(property, name = "ToolTip")]
    fn tooltip(&self) -> (String, Vec<(i32, i32, Vec<u8>)>, String, String) {
        (
            String::new(),
            vec![],
            "Argus".into(),
            self.reading.lock().unwrap().tip.clone(),
        )
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    fn provide_xdg_activation_token(&self, token: String) {
        *self.token.lock().unwrap() = token;
    }
    fn activate(&self, _x: i32, _y: i32) {
        let token = std::mem::take(&mut *self.token.lock().unwrap());
        let _ = self.activate.try_send(token);
    }
    fn secondary_activate(&self, x: i32, y: i32) {
        self.activate(x, y);
    }
    fn context_menu(&self, x: i32, y: i32) {
        self.activate(x, y);
    }
}
pub(super) struct Tray {
    tx: smol::channel::Sender<Reading>,
}
impl Tray {
    pub fn spawn(
        panel: bool,
        events: smol::channel::Sender<String>,
        errors: smol::channel::Sender<(bool, String)>,
    ) -> Self {
        let (tx, rx) = smol::channel::bounded(1);
        std::thread::spawn(move || {
            if let Err(e) = serve(panel, events, rx) {
                let _ = errors.try_send((panel, e.to_string()));
            }
        });
        Self { tx }
    }
    fn update(&self, s: &Snapshot, high: u8) {
        let tip = Meter::ALL
            .map(|m| format!("{}  {}", m.label(), m.reading(s)))
            .join(" · ");
        let _ = self.tx.try_send(Reading {
            cpu: s.system.cpu,
            high,
            tip,
        });
    }
}
fn serve(
    panel: bool,
    activate: smol::channel::Sender<String>,
    rx: smol::channel::Receiver<Reading>,
) -> anyhow::Result<()> {
    const PATH: &str = "/StatusNotifierItem";
    let reading = Arc::new(Mutex::new(Reading::default()));
    let connection = zbus::blocking::connection::Builder::session()?
        .serve_at(
            PATH,
            Item {
                token: Mutex::default(),
                panel,
                reading: reading.clone(),
                activate,
            },
        )?
        .build()?;
    let watcher = zbus::blocking::Proxy::new(
        &connection,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
    )?;
    let _: () = watcher.call("RegisterStatusNotifierItem", &(PATH,))?;
    while let Ok(sample) = rx.recv_blocking() {
        *reading.lock().unwrap() = sample;
        for signal in if panel {
            &["NewIcon", "NewTitle", "NewToolTip"][..]
        } else {
            &["NewToolTip"][..]
        } {
            connection.emit_signal(
                None::<&str>,
                PATH,
                "org.kde.StatusNotifierItem",
                *signal,
                &(),
            )?;
        }
    }
    Ok(())
}
struct Widget {
    desktop: WeakEntity<Desktop>,
}
impl Render for Widget {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().size_full().flex().flex_col();
        if let Some(main) = self.desktop.upgrade() {
            let app = main.read(cx);
            let dark = app.dark;
            body = body
                .bg(token("layer", dark))
                .text_color(token("ink", dark))
                .child(TitleBar::new().child("Argus"))
                .children(
                    Meter::ALL
                        .into_iter()
                        .filter(|m| app.prefs.readings[*m as usize])
                        .map(|m| {
                            let high = m.percent_axis()
                                && m.level(&app.snapshot)
                                    .is_some_and(|v| v >= app.prefs.high as f64);
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px_3()
                                .py_1()
                                .child(m.label())
                                .child(
                                    div()
                                        .when(high, |d| d.text_color(rgb(0xec8d37)))
                                        .child(m.reading(&app.snapshot)),
                                )
                        }),
                );
        }
        body
    }
}
#[derive(Default)]
pub(super) struct Components {
    items: [Option<Tray>; 2],
    widget: Option<(AnyWindowHandle, Entity<Widget>)>,
    opening: bool,
}
impl Desktop {
    pub fn update_components(&mut self, cx: &mut Context<Self>) {
        for i in 0..2 {
            let on = if i == 0 {
                self.prefs.tray
            } else {
                self.prefs.taskbar
            };
            if !on {
                self.components.items[i] = None;
                continue;
            }
            let item = self.components.items[i].get_or_insert_with(|| {
                Tray::spawn(i == 1, self.activate.clone(), self.item_error.clone())
            });
            item.update(&self.snapshot, self.prefs.high);
        }
        if !self.prefs.desktop {
            if let Some((w, _)) = self.components.widget.take() {
                let _ = w.update(cx, |_, w, _| w.remove_window());
            }
        } else if let Some((w, view)) = &self.components.widget {
            if w.update(cx, |_, _, cx| view.update(cx, |_, cx| cx.notify()))
                .is_err()
            {
                self.components.widget = None;
                self.prefs.desktop = false;
                self.save_prefs();
            }
        } else if !self.components.opening {
            self.components.opening = true;
            let weak = cx.weak_entity();
            let title = format!("Argus · {}", text("components.desktop.title"));
            let open = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::centered(None, size(px(270.), px(222.)), cx)),
                    focus: false,
                    app_id: Some(super::launch_key::window_app_id(false).into()),
                    ..TitleBar::window_options()
                },
                cx,
                move |w, cx| {
                    w.set_window_title(&title);
                    cx.new(|_| Widget { desktop: weak })
                },
            );
            cx.spawn(async move |this, cx| {
                let result = open.await;
                let _ = this.update(cx, |this, cx| {
                    this.components.opening = false;
                    match result {
                        Ok(widget) => this.components.widget = Some(widget),
                        Err(e) => {
                            this.notice = Some(e.to_string());
                            this.prefs.desktop = false;
                            this.save_prefs();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Item, Reading};
    use std::sync::{Arc, Mutex};

    #[test]
    fn tray_click_forwards_the_host_token_once() {
        let (tx, rx) = smol::channel::bounded(2);
        let item = Item {
            panel: false,
            reading: Arc::new(Mutex::new(Reading::default())),
            token: Mutex::default(),
            activate: tx,
        };
        // Plasma on Wayland: ProvideXdgActivationToken, then Activate.
        item.provide_xdg_activation_token("kwin-token-1".into());
        item.activate(640, 1060);
        assert_eq!(rx.try_recv().unwrap(), "kwin-token-1");
        // A later click without a token must not reuse the spent one.
        item.context_menu(640, 1060);
        assert_eq!(rx.try_recv().unwrap(), "");
    }
}
