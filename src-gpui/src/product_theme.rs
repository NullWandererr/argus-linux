use gpui_kit::{Hsla, Rgba, rgb};
use serde_json::Value;
use std::sync::OnceLock;

pub fn design() -> &'static Value {
    static DESIGN: OnceLock<Value> = OnceLock::new();
    DESIGN.get_or_init(|| {
        serde_json::from_str(include_str!("../../resources/theme.json")).expect("product theme")
    })
}

pub fn parse_color(css: &str) -> Hsla {
    if let Some(hex) = css.strip_prefix('#') {
        return rgb(u32::from_str_radix(hex, 16).expect("theme hex color")).into();
    }
    let components = css
        .strip_prefix("rgb(")
        .and_then(|s| s.strip_suffix(')'))
        .expect("theme RGB color")
        .split_whitespace()
        .filter(|p| *p != "/")
        .map(|p| p.parse::<f32>().expect("theme color component"))
        .collect::<Vec<_>>();
    Rgba {
        r: components[0] / 255.,
        g: components[1] / 255.,
        b: components[2] / 255.,
        a: components.get(3).copied().unwrap_or(1.),
    }
    .into()
}

pub fn token(name: &str, dark: bool) -> Hsla {
    type Palette = std::collections::HashMap<&'static str, Hsla>;
    static PALETTES: OnceLock<[Palette; 2]> = OnceLock::new();
    let palettes = PALETTES.get_or_init(|| {
        ["light", "dark"].map(|mode| {
            design()[mode]
                .as_object()
                .expect("theme palette")
                .iter()
                .filter_map(|(name, value)| {
                    let css = value.as_str()?;
                    (css.starts_with('#') || css.starts_with("rgb("))
                        .then(|| (name.as_str(), parse_color(css)))
                })
                .collect()
        })
    });
    *palettes[dark as usize]
        .get(name)
        .or_else(|| palettes[0].get(name))
        .expect("theme token")
}
