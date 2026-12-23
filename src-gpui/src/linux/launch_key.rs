use super::desktop::Desktop;
use crate::product_theme::token;
use argus_core::i18n::text;
use gpui_kit::*;
use zbus::blocking::{Connection, Proxy};

const COMPONENT: &str = "dev.argus.taskmanager.linux.desktop";
const ACTION: [&str; 4] = [COMPONENT, "_launch", "Argus", "Argus"];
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
    let connection = Connection::session()?;
    let kde = Proxy::new(
        &connection,
        "org.kde.kglobalaccel",
        "/kglobalaccel",
        "org.kde.KGlobalAccel",
    )?;
    let read = || kde.call::<_, _, Sequences>("shortcutKeys", &(ACTION.as_slice(),));
    let before = read()?;
    let Some((expected, code)) = change else {
        return Ok((before, None));
    };
    if before != expected {
        return Ok((before, Some(text("settings.hotkey.retry"))));
    }
    let desired = vec![(vec![code, 0, 0, 0],)];
    let available: bool = kde.call("globalShortcutAvailable", &(&desired[0], COMPONENT))?;
    if !available {
        return Ok((before, Some(text("settings.hotkey.occupied"))));
    }
    if before.is_empty() {
        // A newly installed desktop entry has no KGlobalAccel action until it is registered.
        kde.call::<_, _, ()>("doRegister", &(ACTION.as_slice(),))?;
    }
    // SetPresent | NoAutoloading activates the launcher immediately in this session.
    let applied: Sequences = kde.call("setShortcutKeys", &(ACTION.as_slice(), &desired, 6u32))?;
    if applied != desired {
        // A competing registration can win between the availability check and the write.
        if read()? == applied {
            let _: Sequences = kde.call("setShortcutKeys", &(ACTION.as_slice(), before, 6u32))?;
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
