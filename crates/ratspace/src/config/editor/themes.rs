//! Expand a palette into regular color settings so every swatch stays editable.
use super::document::{Document, set, table};
use anyhow::Result;
use toml_edit::{DocumentMut, Value};

const GROUPS: &[&str] = &[
    "theme",
    "theme.normal",
    "theme.bright",
    "theme.space",
    "theme.ui",
    "theme.bar",
    "spacebar.theme",
    "compositor.style",
];

pub(super) fn names() -> Vec<&'static str> {
    std::iter::once("ratspace")
        .chain(
            include_str!("palettes.txt")
                .lines()
                .filter_map(|line| line.split_once('|').map(|(name, _)| name)),
        )
        .collect()
}

pub(super) fn apply(doc: &Document, index: usize) -> Result<DocumentMut> {
    let mut next = doc.draft.clone();
    let palette = index
        .checked_sub(1)
        .and_then(|n| include_str!("palettes.txt").lines().nth(n))
        .and_then(|line| line.split_once('|'))
        .map(|(_, colors)| colors.split_whitespace().collect::<Vec<_>>());
    for &section in GROUPS {
        for (key, value) in table(&doc.defaults, section).unwrap().iter() {
            let Some(original) = value.as_str().filter(|s| s.starts_with('#')) else {
                continue;
            };
            let color = palette.as_ref().map_or_else(
                || original.to_owned(),
                |p| {
                    let slot = match (section, key) {
                        ("theme.bright", "black") => 3,
                        ("theme.bright", "white") => 7,
                        (_, "black" | "background") => 0,
                        (_, "active") => return mix(p[1], p[10], 0.19),
                        (_, "inactive") => 1,
                        (_, "selected" | "star_dim") => 2,
                        (_, "inactive_border_color" | "star_medium") => 3,
                        (_, "muted" | "star_bright") => 4,
                        (_, "red" | "warning") => 8,
                        (_, "yellow" | "accent" | "active_border_color") => 10,
                        (_, "green" | "success") => 11,
                        (_, "cyan") => 12,
                        (_, "blue") => 13,
                        (_, "magenta") => 14,
                        _ => 5,
                    };
                    if section == "theme.bright" && slot >= 8 {
                        mix(p[slot], p[7], 0.25)
                    } else {
                        p[slot].to_owned()
                    }
                },
            );
            set(&mut next, section, key, Some(Value::from(color)))?;
        }
    }
    Ok(next)
}

pub(super) fn rgb(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    Some([
        u8::from_str_radix(&hex[..2], 16).ok()?,
        u8::from_str_radix(&hex[2..4], 16).ok()?,
        u8::from_str_radix(&hex[4..], 16).ok()?,
    ])
}

pub(super) fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub(super) fn mix(a: &str, b: &str, weight: f32) -> String {
    let a = rgb(a).unwrap_or_default();
    let b = rgb(b).unwrap_or_default();
    hex(std::array::from_fn(|i| {
        (f32::from(a[i]) * (1. - weight) + f32::from(b[i]) * weight).round() as u8
    }))
}

// Keep the choices stable while a swatch is being previewed.
pub(super) fn swatches(doc: &Document) -> [[u8; 3]; 16] {
    const ANSI: [&str; 8] = [
        "black", "red", "yellow", "green", "cyan", "blue", "magenta", "white",
    ];
    std::array::from_fn(|i| {
        let section = if i < 8 {
            "theme.normal"
        } else {
            "theme.bright"
        };
        doc.get(section, ANSI[i % 8])
            .and_then(|item| item.as_str())
            .and_then(rgb)
            .unwrap_or_default()
    })
}
