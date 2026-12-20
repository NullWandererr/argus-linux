use crate::easing as theme;
use std::f32::consts::PI;
use std::time::{Duration, Instant};

/// What an icon does when its control is pointed at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Motion {
    /// Turns from this many degrees back to its place. The icon looks the
    /// same at the start: a whole turn, or one of its own symmetries.
    Spin(f32),
    /// Swings this many degrees and back.
    Swing(f32),
    /// Moves this far (px) and back.
    Nudge(f32, f32),
    /// Swells a little and settles.
    Pop,
    /// Closes and opens, as an eye.
    Blink,
    /// Comes in for the icon it replaced.
    Enter,
}

/// How an icon is drawn at one moment of its motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    pub scale: (f32, f32),
    /// Clockwise, in radians.
    pub turn: f32,
    pub shift: (f32, f32),
    pub alpha: f32,
}

impl Pose {
    pub(crate) const REST: Pose = Pose {
        scale: (1., 1.),
        turn: 0.,
        shift: (0., 0.),
        alpha: 1.,
    };
}

/// Out quickly and back at leisure: 0 at both ends, 1 a fifth of the way in.
pub(crate) fn there_and_back(t: f32) -> f32 {
    (PI * theme::ease_enter(t)).sin()
}

impl Motion {
    /// The motion of a product icon. Icons with a direction follow it, those
    /// that turn in real life turn, and the rest swell.
    pub(crate) fn of(name: &str) -> Self {
        match name {
            // The gear has six teeth: a sixth of a turn brings it onto itself.
            "SettingsIcon" => Self::Spin(-60.),
            // The crosshair has four arms: a quarter turn brings it onto itself.
            "CrosshairIcon" => Self::Spin(90.),
            "RefreshIcon" | "RestartIcon" => Self::Spin(-360.),
            "ResetIcon" => Self::Spin(360.),
            "HistoryIcon" | "DataIcon" => Self::Swing(-40.),
            "ThemeIcon" => Self::Swing(180.),
            "PinIcon" | "PinFilledIcon" | "UnpinIcon" => Self::Swing(-18.),
            "TimerIcon" | "SparkleIcon" | "MotionIcon" => Self::Swing(18.),
            "ServicesIcon" => Self::Swing(12.),
            "TrashIcon" => Self::Swing(-10.),
            "UpdateIcon" | "DownloadIcon" | "TrayIcon" | "SortDescendingIcon" | "ChevronDown" => {
                Self::Nudge(0., 2.)
            }
            "UploadIcon" | "SortAscendingIcon" | "ChevronUp" | "TransferIcon" => {
                Self::Nudge(0., -2.)
            }
            "ExternalIcon" | "ExternalLinkIcon" => Self::Nudge(1.5, -1.5),
            // Drawn pointing left in a right-to-left interface (`theme::glyph`).
            "ChevronRight" | "GoToIcon" | "ArrowRightIcon"
                if gpui_kit::gpui::is_right_to_left_interface() =>
            {
                Self::Nudge(-2., 0.)
            }
            "GoToIcon" | "ArrowRightIcon" | "LatestIcon" | "ChevronRight" | "RunTaskIcon" => {
                Self::Nudge(2., 0.)
            }
            "KeyboardIcon" => Self::Nudge(0., 1.),
            "EyeIcon" | "EyeOffIcon" => Self::Blink,
            _ => Self::Pop,
        }
    }

    pub(crate) fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Spin(degrees) if degrees.abs() >= 180. => 620,
            Self::Spin(_) => 420,
            Self::Swing(_) => 460,
            Self::Nudge(..) => 420,
            Self::Pop => 320,
            Self::Blink => 240,
            Self::Enter => 260,
        })
    }

    /// How far (0 to 1) a play of this motion begun at `since` is at `now`;
    /// `None` without a play and once it is over. A play runs its course
    /// once: a control drawn anew afterwards (another page and back, a
    /// dialog opened again) shows its icon at rest.
    pub(crate) fn played(self, since: Option<Instant>, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(since?).as_secs_f32() / self.duration().as_secs_f32();
        (t < 1.).then_some(t)
    }

    /// The icon `t` (0 to 1) into the motion; at rest once it is over.
    pub(crate) fn pose(self, t: f32) -> Pose {
        if t >= 1. {
            return Pose::REST;
        }
        let t = t.max(0.);
        match self {
            Self::Spin(degrees) => Pose {
                turn: degrees.to_radians() * (1. - theme::ease_move(t)),
                ..Pose::REST
            },
            Self::Swing(degrees) => Pose {
                turn: degrees.to_radians() * there_and_back(t),
                ..Pose::REST
            },
            Self::Nudge(x, y) => {
                let far = there_and_back(t);
                Pose {
                    shift: (x * far, y * far),
                    ..Pose::REST
                }
            }
            Self::Pop => {
                let scale = 1. + 0.14 * there_and_back(t);
                Pose {
                    scale: (scale, scale),
                    ..Pose::REST
                }
            }
            Self::Blink => Pose {
                scale: (1., 1. - 0.82 * (PI * t).sin()),
                ..Pose::REST
            },
            Self::Enter => {
                // Passes its size a little before it settles.
                let scale = 0.6 + 0.4 * theme::bezier(0.34, 1.56, 0.64, 1., t);
                Pose {
                    scale: (scale, scale),
                    alpha: theme::ease_out((t / 0.5).min(1.)),
                    ..Pose::REST
                }
            }
        }
    }
}
