use super::desktop::Desktop;
use crate::product_theme::token;
use argus_core::i18n::text;
use gpui_kit::*;
use zbus::blocking::{Connection, Proxy};

const INSTALLED: &str = "dev.argus.taskmanager.linux.desktop";
const PORTABLE: &str = "dev.argus.taskmanager.linux.appimage.desktop";
const MARKER: &str = "X-Argus-AppImage-Shortcut=true";
const PORTABLE_ICON: &[u8] = include_bytes!("../../../resources/icons/256x256.png");

pub(super) struct AppImage {
    pub path: std::path::PathBuf,
    pub extracted: bool,
}

// Other programs launched from the AppImage can inherit its environment.
pub(super) fn running_appimage() -> Option<AppImage> {
    use std::{fs, os::unix::fs::MetadataExt};
    let appdir = fs::canonicalize(std::env::var_os("APPDIR")?).ok()?;
    let path = std::path::PathBuf::from(std::env::var_os("APPIMAGE")?);
    if !path.is_absolute() || std::env::current_exe().ok()? != appdir.join("usr/bin/argus") {
        return None;
    }
    // With --appimage-extract-and-run the runtime consumes the flag. The
    // extracted AppDir shares its parent's filesystem; a mounted image does not.
    let extracted = std::env::var_os("APPIMAGE_EXTRACT_AND_RUN").is_some()
        || fs::metadata(&appdir)
            .ok()
            .zip(appdir.parent().and_then(|p| fs::metadata(p).ok()))
            .is_some_and(|(dir, parent)| dir.dev() == parent.dev());
    Some(AppImage { path, extracted })
}

pub(super) fn window_app_id(integrate: bool) -> &'static str {
    if let Some(image) = running_appimage() {
        if integrate {
            // Desktop integration is optional. A read-only profile can still run Argus.
            let _ = appimage_launcher(&image, false);
        }
        "dev.argus.taskmanager.linux.appimage"
    } else {
        "dev.argus.taskmanager.linux"
    }
}

fn launcher_data_home(
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    xdg.map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/share"))
        })
}

fn launcher_exec(filename: &str, extracted: bool) -> String {
    let mut quoted = filename.replace('%', "%%");
    for ch in ['\\', '"', '$', '`'] {
        quoted = quoted.replace(ch, &format!("\\{ch}"));
    }
    let prefix = if extracted {
        "/usr/bin/env APPIMAGE_EXTRACT_AND_RUN=1 "
    } else {
        ""
    };
    format!("Exec={prefix}\"{}\"", quoted.replace('\\', "\\\\"))
}

/// KDE's _launch action needs a desktop entry even when Argus itself is portable.
fn appimage_launcher(image: &AppImage, refresh_for_shortcut: bool) -> anyhow::Result<()> {
    use std::{env, fs, io, io::Write};
    let data = launcher_data_home(env::var_os("XDG_DATA_HOME"), env::var_os("HOME"))
        .ok_or_else(|| anyhow::anyhow!("Missing user data directory"))?;
    let dir = data.join("applications");
    let path = dir.join(PORTABLE);
    let link_dir = data.join("argus-linux-appimage");
    let link = link_dir.join("Argus.AppImage");
    let icon = link_dir.join("icon.png");
    let filename = link
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(|| anyhow::anyhow!("Invalid launcher path"))?;
    let exec = launcher_exec(filename, image.extracted);
    let image = fs::canonicalize(&image.path)?;
    let refresh_link = || -> anyhow::Result<()> {
        use std::os::unix::fs::symlink;
        fs::create_dir_all(&link_dir)?;
        match fs::read_link(&link) {
            Ok(current) if current == image => return Ok(()),
            Ok(_) => {
                // KDE may cache Exec until logout. Keep Exec fixed and switch its target atomically.
                let staging = tempfile::tempdir_in(&link_dir)?;
                let next = staging.path().join("next");
                symlink(&image, &next)?;
                fs::rename(next, &link)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => symlink(&image, &link)?,
            Err(e) => return Err(e.into()),
        }
        Ok(())
    };
    let icon_name = icon
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Invalid icon path"))?;
    let fields = format!(
        "{exec}\nIcon={}\nStartupWMClass=dev.argus.taskmanager.linux.appimage",
        icon_name.replace('\\', "\\\\")
    );
    let mut changed = false;
    let entry = match fs::read_to_string(&path) {
        Ok(previous) => {
            let updated = update_managed_entry(&previous, &fields)?;
            refresh_link()?;
            if updated != previous {
                super::inventory::atomic_write(&path, updated.as_bytes())?;
                changed = true;
            }
            None
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(format!(
            "[Desktop Entry]\nType=Application\nName=Argus Linux (AppImage)\nTerminal=false\nNoDisplay=true\n{MARKER}\n{fields}\n"
        )),
        Err(e) => return Err(e.into()),
    };
    if let Some(entry) = entry {
        refresh_link()?;
        fs::create_dir_all(&dir)?;
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        file.write_all(entry.as_bytes())?;
        file.persist_noclobber(&path)?;
        changed = true;
    }
    if fs::read(&icon).ok().as_deref() != Some(PORTABLE_ICON) {
        super::inventory::atomic_write(&icon, PORTABLE_ICON)?;
        changed = true;
    }
    if !changed && !refresh_for_shortcut {
        return Ok(());
    }
    // A previous save may have written the entry before its cache refresh failed.
    // Retry the refresh even when the file already points to the right path.
    anyhow::ensure!(
        std::process::Command::new("kbuildsycoca6")
            .status()?
            .success(),
        "KDE cache refresh failed"
    );
    Ok(())
}
// Other desktop action groups can have their own Exec and must be preserved.
fn update_managed_entry(previous: &str, fields: &str) -> anyhow::Result<String> {
    let mut main = false;
    let mut managed = false;
    let mut updated = String::new();
    for line in previous.lines() {
        if line.starts_with('[') && line.ends_with(']') {
            main = line == "[Desktop Entry]";
        }
        if main
            && (line.starts_with("Exec=")
                || line.starts_with("Icon=")
                || line.starts_with("StartupWMClass="))
        {
            continue;
        }
        updated.push_str(line);
        updated.push('\n');
        if main && line == MARKER {
            managed = true;
            updated.push_str(fields);
            updated.push('\n');
        }
    }
    anyhow::ensure!(managed, "Unmanaged desktop entry");
    Ok(updated)
}

const SHIFT: i32 = 0x0200_0000;
const CTRL: i32 = 0x0400_0000;
const ALT: i32 = 0x0800_0000;
const META: i32 = 0x1000_0000;
const MODS: [(&str, i32); 4] = [
    ("Ctrl", CTRL),
    ("Alt", ALT),
    ("Shift", SHIFT),
    ("Meta", META),
];
const ESC: i32 = 0x0100_0000;
const KEYS: &[(&str, i32)] = &[
    ("escape", ESC),
    ("tab", ESC + 1),
    ("backspace", ESC + 3),
    ("enter", ESC + 4),
    ("insert", ESC + 6),
    ("delete", ESC + 7),
    ("home", ESC + 16),
    ("end", ESC + 17),
    ("left", ESC + 18),
    ("up", ESC + 19),
    ("right", ESC + 20),
    ("down", ESC + 21),
    ("pageup", ESC + 22),
    ("pagedown", ESC + 23),
    ("space", 32),
];

fn key_code(name: &str) -> Option<i32> {
    if let Some((_, code)) = KEYS.iter().find(|(k, _)| *k == name) {
        return Some(*code);
    }
    if let Some(n) = name
        .strip_prefix('f')
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|n| (1..=35).contains(n))
    {
        return Some(ESC + 47 + n);
    }
    let mut chars = name.chars();
    let key = chars.next()?;
    (chars.next().is_none() && !key.is_control())
        .then(|| key.to_uppercase().next().unwrap_or(key) as i32)
}

fn label(code: i32) -> String {
    let mut parts: Vec<String> = MODS
        .iter()
        .filter(|(_, bit)| code & bit != 0)
        .map(|(name, _)| name.to_string())
        .collect();
    let key = code & 0x01ff_ffff;
    let name = match key {
        ESC => "Esc".into(),
        n if (ESC + 48..=ESC + 82).contains(&n) => format!("F{}", n - ESC - 47),
        n => KEYS
            .iter()
            .find(|(_, k)| *k == n)
            .map(|(s, _)| s.to_uppercase())
            .or_else(|| {
                char::from_u32(n as u32)
                    .filter(|c| !c.is_control())
                    .map(|c| c.to_string())
            })
            .unwrap_or_else(|| format!("0x{n:X}")),
    };
    parts.push(name);
    parts.join(" + ")
}

// KGlobalAccel serializes a QKeySequence as a struct with up to four strokes.
type Sequences = Vec<(Vec<i32>,)>;

fn sequence_text(keys: &Sequences) -> String {
    keys.iter()
        .map(|(seq,)| {
            seq.iter()
                .filter(|k| **k != 0)
                .map(|k| label(*k))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

fn access(change: Option<(Sequences, i32)>) -> anyhow::Result<(Sequences, Option<String>)> {
    let image = running_appimage();
    let component = if image.is_some() { PORTABLE } else { INSTALLED };
    let action = [component, "_launch", "Argus", "Argus"];
    let connection = Connection::session()?;
    let kde = Proxy::new(
        &connection,
        "org.kde.kglobalaccel",
        "/kglobalaccel",
        "org.kde.KGlobalAccel",
    )?;
    let read = || kde.call::<_, _, Sequences>("shortcutKeys", &(action.as_slice(),));
    let before = read()?;
    let Some((expected, code)) = change else {
        return Ok((before, None));
    };
    if before != expected {
        return Ok((before, Some(text("settings.hotkey.retry"))));
    }
    let desired = vec![(vec![code, 0, 0, 0],)];
    // KDE reports an already assigned sequence as occupied, even for this action.
    // Reapplying it must still repair the launch path if the AppImage moved.
    if before == desired {
        if let Some(image) = image {
            appimage_launcher(&image, true)?;
        }
        return Ok((before, None));
    }
    let available: bool = kde.call("globalShortcutAvailable", &(&desired[0], component))?;
    if !available {
        return Ok((before, Some(text("settings.hotkey.occupied"))));
    }
    if let Some(image) = image {
        appimage_launcher(&image, true)?;
    }
    if before.is_empty() {
        // A newly installed desktop entry has no KGlobalAccel action until it is registered.
        kde.call::<_, _, ()>("doRegister", &(action.as_slice(),))?;
    }
    // SetPresent | NoAutoloading activates the launcher immediately in this session.
    let applied: Sequences = kde.call("setShortcutKeys", &(action.as_slice(), &desired, 6u32))?;
    if applied != desired {
        // A competing registration can win between the availability check and the write.
        if read()? == applied {
            let _: Sequences = kde.call("setShortcutKeys", &(action.as_slice(), before, 6u32))?;
        }
        return Ok((read()?, Some(text("settings.hotkey.occupied"))));
    }
    Ok((read()?, None))
}

#[derive(Default)]
pub(super) struct Editor {
    keys: Option<Sequences>,
    busy: bool,
    pub recording: bool,
    modifiers: i32,
    message: Option<String>,
}

impl Desktop {
    pub(super) fn update_launch_key(&mut self, code: Option<i32>, cx: &mut Context<Self>) {
        if self.launch_key.busy {
            return;
        }
        self.launch_key.busy = true;
        self.launch_key.recording = false;
        self.launch_key.message = None;
        let change = code
            .zip(self.launch_key.keys.clone())
            .map(|(code, keys)| (keys, code));
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || access(change)).await;
            let _ = this.update(cx, |this, cx| {
                let editor = &mut this.launch_key;
                editor.busy = false;
                match result {
                    Ok((keys, message)) => {
                        editor.keys = Some(keys);
                        editor.message = message;
                    }
                    Err(_) => {
                        editor.keys = None;
                        editor.message = Some(text("settings.hotkey.kdeUnavailable"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn capture_launch_key(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) {
        let mods = stroke.modifiers;
        let mut bits = self.launch_key.modifiers;
        for (down, bit) in [
            (mods.control, CTRL),
            (mods.alt, ALT),
            (mods.shift, SHIFT),
            (mods.platform, META),
        ] {
            if down {
                bits |= bit;
            }
        }
        let Some(key) = key_code(&stroke.key) else {
            return;
        };
        if bits == 0 && key == ESC {
            self.launch_key.recording = false;
            self.launch_key.message = None;
        } else if bits & (CTRL | META | ALT) != 0 || (ESC + 48..=ESC + 82).contains(&key) {
            self.update_launch_key(Some(key | bits), cx);
        } else {
            self.launch_key.message = Some(text("settings.hotkey.chooseModifier"));
        }
        cx.notify();
    }

    pub(super) fn launch_key_control(&self, cx: &mut Context<Self>) -> AnyElement {
        let editor = &self.launch_key;
        let dark = self.dark;
        let mut wrap = div().flex().flex_col().items_end().gap_1().max_w(px(400.));
        let mut row = div().flex().gap_2().items_center().flex_wrap();
        if editor.recording {
            wrap = wrap.child(text("settings.hotkey.recording"));
            for (name, bit) in MODS {
                let active = editor.modifiers & bit != 0;
                row = row.child(
                    div()
                        .id(("launch-mod", bit as usize))
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .bg(token(
                            if active { "control-checked" } else { "layer" },
                            dark,
                        ))
                        .cursor_pointer()
                        .child(name)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.launch_key.modifiers ^= bit;
                            this.focus.focus(w, cx);
                            cx.notify();
                        })),
                );
            }
        } else if let Some(keys) = &editor.keys {
            row = row.child(if keys.is_empty() {
                text("settings.shortcuts.disabled")
            } else {
                sequence_text(keys)
            });
        }
        if !editor.busy {
            let button = if editor.recording {
                "common.cancel"
            } else if editor.keys.is_some() {
                "settings.hotkey.change"
            } else {
                "settings.hotkey.retry"
            };
            row = row.child(
                div()
                    .id("edit-launch-key")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(token("stroke", dark))
                    .cursor_pointer()
                    .child(text(button))
                    .on_click(cx.listener(|this, _, w, cx| {
                        if this.launch_key.keys.is_none() {
                            this.update_launch_key(None, cx);
                            return;
                        }
                        this.launch_key.modifiers = 0;
                        this.launch_key.recording = !this.launch_key.recording;
                        this.launch_key.message = None;
                        this.focus.focus(w, cx);
                        cx.notify();
                    })),
            );
        }
        wrap = wrap.child(row);
        if let Some(message) = &editor.message {
            wrap = wrap.child(message.clone());
        }
        wrap.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{CTRL, ESC, SHIFT, key_code, label, sequence_text};

    #[test]
    fn launcher_paths_require_an_absolute_user_directory() {
        use super::launcher_data_home;
        use std::path::PathBuf;
        assert_eq!(
            launcher_data_home(Some("relative".into()), Some("/home/a b".into())),
            Some(PathBuf::from("/home/a b/.local/share"))
        );
        assert_eq!(
            launcher_data_home(Some("/abs".into()), None),
            Some(PathBuf::from("/abs"))
        );
        for home in ["", "relative"] {
            assert_eq!(launcher_data_home(None, Some(home.into())), None);
        }
    }

    #[test]
    fn extracted_shortcuts_preserve_the_runtime_mode_and_path_quoting() {
        let path = "/home/a b/100%/Argus.AppImage";
        let normal = super::launcher_exec(path, false);
        assert_eq!(normal, r#"Exec="/home/a b/100%%/Argus.AppImage""#);
        assert_eq!(
            super::launcher_exec(path, true),
            r#"Exec=/usr/bin/env APPIMAGE_EXTRACT_AND_RUN=1 "/home/a b/100%%/Argus.AppImage""#
        );
    }

    #[test]
    fn managed_entry_repairs_launch_command_and_preserves_other_groups() {
        let marker = super::MARKER;
        let fields = "Exec=new\nIcon=/new/icon.png\nStartupWMClass=portable";
        let old = format!(
            "[Desktop Entry]\nExec=old\nIcon=old\nStartupWMClass=old\n{marker}\nX-KDE-Shortcuts=Ctrl+Alt+Home\n[Desktop Action Info]\nExec=info\nIcon=other\n"
        );
        let target = format!(
            "[Desktop Entry]\n{marker}\n{fields}\nX-KDE-Shortcuts=Ctrl+Alt+Home\n[Desktop Action Info]\nExec=info\nIcon=other\n"
        );
        for input in [old, target.replace("Exec=new\n", ""), target.clone()] {
            assert_eq!(super::update_managed_entry(&input, fields).unwrap(), target);
        }
        let foreign = format!("[Desktop Entry]\nExec=keep\n[Desktop Action Info]\n{marker}\n");
        assert!(super::update_managed_entry(&foreign, "Exec=new").is_err());
    }

    #[test]
    fn kde_codes_and_padding() {
        assert_eq!(key_code("escape").unwrap() | CTRL | SHIFT, 117440512);
        assert_eq!(key_code("f12"), Some(ESC + 59));
        assert_eq!(key_code("a"), Some(65));
        assert_eq!(key_code("shift"), None);
        assert_eq!(key_code("f36"), None);
        assert_eq!(
            sequence_text(&vec![(vec![117440512, 0, 0, 0],)]),
            label(117440512)
        );
    }
}
