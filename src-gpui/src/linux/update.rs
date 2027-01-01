use std::{env, fs, os::unix::fs::MetadataExt, path::PathBuf, process::Command, time::Duration};

use argus_core::{i18n::text, tr};
use gpui_kit::{prelude::FluentBuilder as _, *};

use super::{desktop::Desktop, launch_key, release_version};
use crate::product_theme::token;

const HELPER: &str = include_str!("updater.py");
const RELEASES: &str = "https://github.com/NullWandererr/argus-linux/releases/latest";

#[derive(Clone)]
struct Target {
    kind: &'static str,
    path: PathBuf,
    dev: u64,
    ino: u64,
    extracted: bool,
}

impl Target {
    fn detect() -> Option<Self> {
        let (kind, path, extracted) = if let Some(image) = launch_key::running_appimage() {
            ("AppImage", image.path.canonicalize().ok()?, image.extracted)
        } else {
            let data = env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))?;
            let expected = data.join("argus-linux-preview/argus");
            let launcher =
                fs::read_to_string(data.join("applications/dev.argus.taskmanager.linux.desktop"))
                    .ok()?;
            if !launcher
                .lines()
                .any(|line| line == "X-Argus-UserInstaller=true")
                || fs::symlink_metadata(&expected).ok()?.is_symlink()
                || env::current_exe().ok()? != expected.canonicalize().ok()?
            {
                return None;
            }
            ("run", expected, false)
        };
        let info = fs::metadata(&path).ok()?;
        Some(Self {
            kind,
            path,
            dev: info.dev(),
            ino: info.ino(),
            extracted,
        })
    }
}

#[derive(Default, PartialEq)]
enum Status {
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    Installing,
    Error(String),
}

pub(super) struct Updates {
    target: Option<Target>,
    status: Status,
    offered: Option<String>,
    dismissed: Option<String>,
}

impl Updates {
    pub(super) fn new() -> Self {
        Self {
            target: Target::detect(),
            status: Status::Idle,
            offered: None,
            dismissed: None,
        }
    }

    pub(super) fn banner(&self) -> bool {
        self.offered.is_some() && self.offered != self.dismissed
    }

    pub(super) fn installing(&self) -> bool {
        self.status == Status::Installing
    }
}

fn helper(operation: &str) -> Command {
    let mut command = Command::new("python3");
    command.args([
        "-I",
        "-c",
        HELPER,
        operation,
        &format!("linux-{}", release_version()),
    ]);
    command
}

fn result(command: &mut Command) -> Result<String, String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(240)
            .collect())
    }
}

impl Desktop {
    pub(super) fn schedule_updates(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self
            .update
            .target
            .as_ref()
            .filter(|target| target.kind == "run")
        {
            let path = target.path.clone();
            if path
                .parent()
                .and_then(|folder| folder.parent())
                .is_some_and(|parent| parent.join(".argus-linux-preview.update").exists())
            {
                cx.spawn(async move |_, _| {
                    let _ = smol::unblock(move || result(helper("cleanup").arg(path))).await;
                })
                .detach();
            }
        }
        cx.spawn(async move |owner, cx| {
            smol::Timer::after(Duration::from_secs(3)).await;
            loop {
                if owner
                    .update(cx, |this, cx| this.check_update(false, cx))
                    .is_err()
                {
                    break;
                }
                smol::Timer::after(Duration::from_secs(24 * 3600)).await;
            }
        })
        .detach();
    }

    fn check_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        if (!manual && !self.prefs.auto_updates)
            || matches!(self.update.status, Status::Checking | Status::Installing)
        {
            return;
        }
        let previous = std::mem::replace(&mut self.update.status, Status::Checking);
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let checked = smol::unblock(move || {
                result(&mut helper(if manual { "check" } else { "check-auto" }))
            })
            .await;
            let _ = owner.update(cx, |this, cx| {
                this.update.status = match checked {
                    Ok(tag) if tag.is_empty() => {
                        this.update.offered = None;
                        Status::Current
                    }
                    Ok(tag) => {
                        this.update.offered = Some(tag);
                        Status::Available
                    }
                    Err(error) if manual => Status::Error(error),
                    Err(_) => previous,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.update.status, Status::Available | Status::Error(_)) {
            return;
        }
        let (Some(target), Some(tag)) = (self.update.target.clone(), self.update.offered.clone())
        else {
            return;
        };
        self.update.status = Status::Installing;
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let installed = smol::unblock(move || {
                let mut install = helper("install");
                if target.extracted {
                    install.env("APPIMAGE_EXTRACT_AND_RUN", "1");
                }
                result(
                    install
                        .arg(tag)
                        .arg(target.kind)
                        .arg(target.path)
                        .arg(target.dev.to_string())
                        .arg(target.ino.to_string()),
                )
            })
            .await;
            let _ = owner.update(cx, |this, cx| match installed {
                Ok(_) => cx.quit(),
                Err(error) => {
                    this.update.status = Status::Error(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn update_panel(&self, banner: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let version = self
            .update
            .offered
            .as_deref()
            .unwrap_or("")
            .trim_start_matches("linux-");
        let label = match &self.update.status {
            Status::Idle => text("settings.update.status.idle"),
            Status::Checking => text("settings.update.status.checking"),
            Status::Current => text("settings.update.status.upToDate"),
            Status::Available => tr!("settings.update.status.available", version = version),
            Status::Installing => tr!("settings.update.status.downloading", version = version),
            Status::Error(error) => format!("{} · {error}", text("settings.update.status.error")),
        };
        let button = |id: &'static str, key: &str| {
            div()
                .id(id)
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(token("stroke", self.dark))
                .cursor_pointer()
                .text_color(token("accent", self.dark))
                .child(text(key))
        };
        let busy = matches!(self.update.status, Status::Checking | Status::Installing);
        div()
            .px_3()
            .py_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(label)
            .when(!busy && self.update.offered.is_some(), |row| {
                if self.update.target.is_some() {
                    row.child(
                        button("linux-update-install", "updates.dialog.install")
                            .on_click(cx.listener(|this, _, _, cx| this.install_update(cx))),
                    )
                } else {
                    row.child(
                        button("linux-update-release", "updates.dialog.github")
                            .on_click(|_, _, cx| cx.open_url(RELEASES)),
                    )
                }
            })
            .when(!banner && !busy, |row| {
                row.child(
                    button("linux-update-check", "settings.update.check")
                        .on_click(cx.listener(|this, _, _, cx| this.check_update(true, cx))),
                )
            })
            .when(!banner, |row| {
                row.child(
                    div()
                        .id("auto-updates")
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .child(super::tables::switch(self.prefs.auto_updates, self.dark))
                        .child(text("settings.update.auto.title"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prefs.auto_updates = !this.prefs.auto_updates;
                            this.save_prefs();
                            if this.prefs.auto_updates {
                                this.check_update(false, cx);
                            }
                            cx.notify();
                        })),
                )
            })
            .when(banner && !busy, |row| {
                row.child(
                    button("linux-update-later", "updates.dialog.later").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.update.dismissed = this.update.offered.clone();
                            cx.notify();
                        },
                    )),
                )
            })
    }
}
