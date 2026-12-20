//! Only a change of destination restarts an entrance.
use gpui_kit::{
    base::motion::{Transition, TransitionId, transition},
    *,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Movement {
    pub nav: Marker,
    pub device: Marker,
    page: Option<(usize, usize)>,
    entrance: Option<(Instant, f32)>,
}
impl Movement {
    pub fn page_offset(&mut self, next: (usize, usize), enabled: bool, window: &Window) -> f32 {
        if let Some(old) = self.page.replace(next)
            && old != next
        {
            self.entrance = Some((Instant::now(), if next > old { 18. } else { -18. }));
        }
        if enabled && let Some((start, distance)) = self.entrance {
            let t = start.elapsed().as_secs_f32() / 0.20;
            if t < 1. {
                window.request_animation_frame();
                return distance * (1. - t).powi(3);
            }
        }
        self.entrance = None;
        0.
    }
}

pub(super) fn value(
    id: impl Into<TransitionId>,
    target: f32,
    enabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let duration = if enabled {
        Duration::from_millis(167)
    } else {
        Duration::ZERO
    };
    transition(
        id,
        target,
        Transition::new(duration).ease(gpui_kit::base::animation::cubic_bezier(0.33, 0., 0.1, 1.)),
        window,
        cx,
    )
}

use super::desktop::icon;
use crate::{icon_pose::Motion, product_theme::token};

struct MotionEnabled(bool);
impl Global for MotionEnabled {}
pub fn configure(enabled: bool, cx: &mut App) {
    if cx.try_global::<MotionEnabled>().map(|v| v.0) != Some(enabled) {
        cx.set_global(MotionEnabled(enabled));
    }
}
fn enabled(cx: &App) -> bool {
    cx.try_global::<MotionEnabled>().is_none_or(|v| v.0) && !cx.reduce_motion()
}
#[derive(IntoElement)]
pub(super) struct Switch {
    pub on: bool,
    pub dark: bool,
}
impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let amount = value(
            "switch-travel",
            self.on as u8 as f32,
            enabled(cx),
            window,
            cx,
        );
        div()
            .flex()
            .items_center()
            .pl(px(2. + amount * 11.))
            .w(px(25.))
            .h(px(14.))
            .rounded_full()
            .bg(token(if self.on { "accent" } else { "ink-3" }, self.dark))
            .child(div().size(px(10.)).rounded_full().bg(rgb(0xffffff)))
    }
}
#[derive(IntoElement)]
pub(super) struct Chevron {
    pub open: bool,
    pub dark: bool,
}
impl RenderOnce for Chevron {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let angle = value(
            "tree-disclosure",
            self.open as u8 as f32,
            enabled(cx),
            window,
            cx,
        );
        icon("ChevronRight", self.dark).transform(Transformation::rotate(radians(
            angle * std::f32::consts::FRAC_PI_2,
        )))
    }
}
#[derive(IntoElement)]
pub(super) struct ToolIcon {
    pub symbol: &'static str,
    pub dark: bool,
}
impl RenderOnce for ToolIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let symbol = self.symbol;
        let glyph = icon(symbol, self.dark);
        let mut target = div()
            .id("tool-glyph")
            .size_full()
            .flex()
            .items_center()
            .justify_center();
        if !enabled(cx) {
            return target.child(glyph);
        }
        let play = window.use_keyed_state("tool-motion", cx, |_, _| {
            (symbol, None::<Instant>, Motion::of(symbol))
        });
        if play.read(cx).0 != symbol {
            play.update(cx, |state, _| {
                *state = (symbol, Some(Instant::now()), Motion::Enter)
            });
        }
        let (_, start, motion) = *play.read(cx);
        let glyph = if let Some(t) = motion.played(start, Instant::now()) {
            window.request_animation_frame();
            let p = motion.pose(t);
            glyph.transform(
                Transformation::scale(size(p.scale.0, p.scale.1))
                    .with_rotation(radians(p.turn))
                    .with_translation(point(px(p.shift.0), px(p.shift.1))),
            )
        } else {
            glyph
        };
        target = target.on_hover(move |hover, _, cx| {
            if *hover {
                play.update(cx, |state, cx| {
                    *state = (symbol, Some(Instant::now()), Motion::of(symbol));
                    cx.notify();
                });
            }
        });
        target.child(glyph)
    }
}

/// Track the measured tab position so the marker also works after a locale or font change.
#[derive(Clone, Default)]
pub(super) struct Marker(std::rc::Rc<std::cell::Cell<Option<Travel>>>);
#[derive(Clone, Copy)]
struct Travel {
    id: usize,
    from: Point<Pixels>,
    to: Point<Pixels>,
    since: Instant,
}
impl Travel {
    fn position(self, now: Instant) -> (Point<Pixels>, bool) {
        let t = now.duration_since(self.since).as_secs_f32() / 0.18;
        if t >= 1. {
            return (self.to, false);
        }
        (
            self.from + (self.to - self.from) * crate::easing::ease_move(t),
            self.from != self.to,
        )
    }
}
impl Marker {
    pub fn indicator(&self, id: usize, color: Hsla, animate: bool) -> impl IntoElement {
        let track = self.0.clone();
        canvas(
            |_, _, _| {},
            move |mut bounds, _, window, cx| {
                let now = Instant::now();
                let to = bounds.origin;
                let travel = match track.get() {
                    Some(old) if animate && !cx.reduce_motion() && old.id != id => Travel {
                        id,
                        from: old.position(now).0,
                        to,
                        since: now,
                    },
                    Some(old) if animate && !cx.reduce_motion() && old.id == id && old.to == to => {
                        old
                    }
                    _ => Travel {
                        id,
                        from: to,
                        to,
                        since: now,
                    },
                };
                track.set(Some(travel));
                let (at, moving) = travel.position(now);
                bounds.origin = at;
                window.paint_quad(fill(bounds, color).corner_radii(px(2.)));
                if moving {
                    window.request_animation_frame();
                }
            },
        )
        .size_full()
    }
}
