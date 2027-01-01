//! Linux desktop host for the shared Argus models, resources and view logic.

mod animation;
#[path = "frontend/assets.rs"]
mod assets;
#[path = "catalog.rs"]
mod catalog;
mod components;
mod desktop;
mod instance;
mod inventory;
mod launch_key;
#[allow(dead_code)]
#[path = "frontend/motion.rs"]
mod motion;
mod performance;
mod preferences;
mod processes;
#[allow(dead_code)]
#[path = "frontend/shift.rs"]
mod shift;
mod tables;
mod timeline;
mod update;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use argus_core::{i18n, procfs::LinuxCollector};
use gpui_kit::{
    component::{Theme, ThemeMode, TitleBar},
    *,
};

const VERSION: &str = include_str!("../../packaging/linux/VERSION").trim_ascii();

fn release_version() -> String {
    format!(
        "{VERSION}-r{}",
        include_str!("../../packaging/linux/REVISION").trim_ascii()
    )
}

struct Shell(Entity<desktop::Desktop>);

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.0
            .clone()
            .cached(StyleRefinement::default().size_full())
    }
}

fn session_locale(var: impl Fn(&str) -> Option<String>) -> i18n::Locale {
    let parse = |value: &str| {
        let tag = value.split(['.', '@']).next()?;
        match tag {
            "C" | "POSIX" => Some(i18n::Locale::EnUs),
            _ => i18n::Locale::from_tag(tag),
        }
    };
    var(i18n::ENV)
        .and_then(|value| parse(&value))
        .or_else(|| {
            ["LC_ALL", "LC_MESSAGES", "LANG"]
                .into_iter()
                .filter_map(var)
                .find(|value| !value.is_empty())
                .and_then(|value| parse(&value))
        })
        .unwrap_or(i18n::Locale::EnUs)
}

#[cfg(test)]
mod tests {
    use super::{i18n::Locale, session_locale};

    #[test]
    fn message_locale_respects_the_first_nonempty_system_setting() {
        let locale = |pairs: &[(&str, &str)]| {
            session_locale(|key| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            })
        };
        for tag in ["C", "POSIX", "C.UTF-8", "sv_SE.UTF-8"] {
            assert_eq!(
                locale(&[("LC_ALL", tag), ("LANG", "es_ES.UTF-8")]),
                Locale::EnUs
            );
        }
        assert_eq!(
            locale(&[("LC_ALL", ""), ("LC_MESSAGES", "fr_FR"), ("LANG", "es_ES")]),
            Locale::FrFr
        );
        assert_eq!(
            locale(&[("ARGUS_LOCALE", "de"), ("LC_ALL", "C")]),
            Locale::DeDe
        );
    }
}

pub fn run() -> anyhow::Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version")
    {
        println!("Argus Linux {}", release_version());
        return Ok(());
    }
    let snapshot = std::env::args_os().skip(1).any(|arg| arg == "--snapshot");
    let smoke = std::env::args_os().skip(1).any(|arg| arg == "--smoke-test");
    let app_id = launch_key::window_app_id(!snapshot && !smoke);
    let (raise, requests) = smol::channel::unbounded();
    let _bus = if snapshot || smoke {
        None
    } else {
        match instance::connect(raise)? {
            instance::Role::Forwarded => return Ok(()),
            instance::Role::Primary(connection) => connection,
        }
    };
    catalog::register();
    catalog::set_locale(session_locale(|key| std::env::var(key).ok()));

    let mut collector = LinuxCollector::new()?;
    if snapshot {
        // CPU usage and I/O rates need two readings from the same collector.
        collector.sample()?;
        std::thread::sleep(Duration::from_millis(250));
        println!("{}", serde_json::to_string(&collector.sample()?)?);
        return Ok(());
    }
    let initial = collector.sample()?;

    let prefs = if smoke {
        preferences::Prefs::default()
    } else {
        preferences::Prefs::load()
    };
    if let Some(locale) = prefs.language {
        catalog::set_locale(locale);
    }
    let history = timeline::Timeline::new(
        if smoke {
            Default::default()
        } else {
            timeline::restore(initial.timestamp)
        },
        (!smoke).then_some(initial.timestamp),
    );
    let interval = Arc::new(std::sync::atomic::AtomicU64::new(prefs.seconds));
    let sampling_interval = interval.clone();
    let (send, receive) = smol::channel::bounded(1);
    std::thread::spawn(move || {
        while !send.is_closed() {
            std::thread::sleep(Duration::from_secs(
                sampling_interval.load(std::sync::atomic::Ordering::Relaxed),
            ));
            if let Ok(snapshot) = collector.sample() {
                let _ = send.try_send(snapshot);
            }
        }
    });

    let result = Arc::new(Mutex::new(Ok(())));
    let window_result = result.clone();
    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let desired = size(px(1280.), px(780.));
            let size = cx.primary_display().map_or(desired, |display| {
                desired.min(&display.visible_bounds().size)
            });
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::centered(None, size, cx)),
                    window_min_size: Some(size.min(&gpui_kit::size(px(740.), px(470.)))),
                    app_id: Some(app_id.into()),
                    focus: !smoke,
                    ..TitleBar::window_options()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("Argus");
                    let dark = prefs.dark(window);
                    Theme::change(
                        if dark {
                            ThemeMode::Dark
                        } else {
                            ThemeMode::Light
                        },
                        Some(window),
                        cx,
                    );
                    let desktop = cx.new(|cx| {
                        desktop::Desktop::new(
                            initial, receive, dark, smoke, prefs, history, interval, window, cx,
                        )
                    });
                    let closing = desktop.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        if closing
                            .upgrade()
                            .is_some_and(|entity| entity.read(cx).update.installing())
                        {
                            return false;
                        }
                        cx.quit();
                        true
                    });
                    cx.new(|_| Shell(desktop))
                },
            );
            cx.spawn(async move |cx| match opened.await {
                Ok((main, _)) => {
                    while let Ok(token) = requests.recv().await {
                        if main
                            .update(cx, |_, w, _| instance::present(w, token))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
                Err(error) => {
                    *window_result.lock().unwrap() = Err(error);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    std::mem::replace(&mut *result.lock().unwrap(), Ok(()))
}
