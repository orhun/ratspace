//! Built-in icon sets. Only the picker process searches the catalogs.
use emojis::{Emoji, Group};
use std::{borrow::Cow, sync::LazyLock};
use unicode_width::UnicodeWidthChar;

const KAOMOJI: &str = include_str!("kaomoji.tsv");
const NERD_FONT: &str = include_str!("nerd-font.tsv");
const COMMON: &[&str] = &[
    "🐀", "🌌", "🧀", "👍", "🧡", "😂", "🎉", "🔥", "🚀", "👀", "✅", "🙏",
];

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Set {
    #[default]
    Emoji,
    Kaomoji,
    Unicode,
    NerdFont,
}

impl Set {
    pub(super) const ALL: [Self; 4] = [Self::Emoji, Self::Kaomoji, Self::Unicode, Self::NerdFont];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Emoji => "Emoji",
            Self::Kaomoji => "Kaomoji",
            Self::Unicode => "Unicode",
            Self::NerdFont => "Nerd Font",
        }
    }

    pub(super) fn search(self, query: &str, group: Option<Group>, results: &mut Vec<Icon>) {
        results.clear();
        let query = query.trim();
        match self {
            Self::Emoji => emoji(
                query.trim_matches(':').to_ascii_lowercase().as_str(),
                group,
                results,
            ),
            Self::Unicode => unicode(query, results),
            Self::Kaomoji | Self::NerdFont => {
                let data = if self == Self::Kaomoji {
                    KAOMOJI
                } else {
                    NERD_FONT
                };
                let name = query.to_ascii_lowercase().replace(['-', '_'], " ");
                let name = name.strip_prefix("nf ").unwrap_or(&name);
                let words = name.split_whitespace();
                let mut exact = None;
                for (glyph, label) in entries(data) {
                    if query == glyph || name == label {
                        exact.get_or_insert(results.len());
                    } else if !words.clone().all(|word| label.contains(word)) {
                        continue;
                    }
                    results.push(Icon::Named(glyph, label));
                }
                if let Some(i) = exact {
                    results[..=i].rotate_right(1);
                }
            }
        }
    }
}

fn entries(data: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    data.lines().filter_map(|line| line.split_once('\t'))
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Icon {
    Emoji(&'static Emoji),
    Named(&'static str, &'static str),
    Unicode(char),
}

impl Icon {
    pub(super) fn text(self) -> Cow<'static, str> {
        match self {
            Self::Emoji(e) => e.as_str().into(),
            Self::Named(text, _) => text.into(),
            Self::Unicode(c) => c.to_string().into(),
        }
    }

    pub(super) fn name(self) -> Cow<'static, str> {
        match self {
            Self::Emoji(e) => e.name().into(),
            Self::Named(_, name) => name.into(),
            Self::Unicode(c) => unicode_names2::name(c)
                .map(|name| name.to_string().to_ascii_lowercase())
                .unwrap_or_default()
                .into(),
        }
    }

    pub(super) fn code(self) -> Option<String> {
        match self {
            Self::Emoji(e) => e.shortcode().map(|s| format!(":{s}:")),
            Self::Unicode(c) => Some(format!("U+{:04X}", c as u32)),
            Self::Named(_, _) => None,
        }
    }
}

fn printable(c: char) -> bool {
    !c.is_whitespace() && c.width().is_some_and(|width| width > 0)
}

// Keep the private paste operation limited to one visible scalar, a known
// emoji sequence or a built-in face. Never accept arbitrary terminal input.
pub(crate) fn valid_icon(text: &str) -> bool {
    let mut chars = text.chars();
    (chars.next().is_some_and(printable) && chars.next().is_none())
        || emojis::get(text).is_some()
        || entries(KAOMOJI).any(|(face, _)| text == face)
}

fn emoji(query: &str, group: Option<Group>, results: &mut Vec<Icon>) {
    let common = group.is_none() && query.is_empty();
    if common {
        results.extend(
            COMMON
                .iter()
                .filter_map(|s| emojis::get(s))
                .map(Icon::Emoji),
        );
    }
    let mut exact = None;
    let mut name = String::new();
    let words = query.split_whitespace();
    for emoji in emojis::iter() {
        if group.is_some_and(|g| g != emoji.group()) || (common && COMMON.contains(&emoji.as_str()))
        {
            continue;
        }
        if !query.is_empty() {
            name.clear();
            name.push_str(emoji.name());
            name.make_ascii_lowercase();
            if name == query || emoji.as_str() == query || emoji.shortcodes().any(|s| s == query) {
                exact = Some(results.len());
            } else if !words
                .clone()
                .all(|word| name.contains(word) || emoji.shortcodes().any(|s| s.contains(word)))
            {
                continue;
            }
        }
        results.push(Icon::Emoji(emoji));
    }
    if let Some(i) = exact {
        results[..=i].rotate_right(1);
    }
}

fn unicode(query: &str, results: &mut Vec<Icon>) {
    if query.is_empty() {
        const COMMON: &str = "●◆★→│■▲○✦⟩·»✓✗";
        results.extend(COMMON.chars().map(Icon::Unicode));
        // Box drawing, blocks, shapes, arrows, math, symbols and dingbats.
        results.extend(
            ('\u{2500}'..='\u{27bf}')
                .chain('\u{2190}'..='\u{22ff}')
                .filter(|&c| {
                    !COMMON.contains(c) && unicode_names2::name(c).is_some() && printable(c)
                })
                .map(Icon::Unicode),
        );
        return;
    }
    let name = query.to_ascii_uppercase();
    let hex = name
        .strip_prefix("U+")
        .or_else(|| name.strip_prefix("0X"))
        .or_else(|| (name.len() >= 4).then_some(name.as_str()));
    let exact = query
        .parse::<char>()
        .ok()
        .or_else(|| u32::from_str_radix(hex?, 16).ok().and_then(char::from_u32))
        .or_else(|| unicode_names2::character(&name))
        .filter(|&c| printable(c));
    results.extend(exact.map(Icon::Unicode));
    if name.len() < 2 || name.starts_with("U+") || name.starts_with("0X") {
        return;
    }

    // Index names once, only on the first partial Unicode search. Exact names,
    // characters and code points also cover the algorithmic CJK and Hangul ranges.
    static NAMES: LazyLock<Vec<(char, String)>> = LazyLock::new(|| {
        ('!'..='\u{33ff}')
            .chain('\u{4dc0}'..='\u{4dff}')
            .chain('\u{a000}'..='\u{abff}')
            .chain('\u{d7b0}'..='\u{1ffff}')
            .filter(|&c| printable(c))
            .filter_map(|c| Some((c, unicode_names2::name(c)?.to_string())))
            .collect()
    });
    let words = name.split_whitespace();
    results.extend(
        NAMES
            .iter()
            .filter(|(c, n)| Some(*c) != exact && words.clone().all(|word| n.contains(word)))
            .map(|(c, _)| Icon::Unicode(*c)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_icons_by_name_glyph_or_code_point() {
        let mut results = Vec::new();
        for (set, query, expected) in [
            (Set::Kaomoji, "flip TABLE", "(╯°□°)╯︵ ┻━┻"),
            (Set::Kaomoji, "ಠ_ಠ", "ಠ_ಠ"),
            (Set::Unicode, "U+2605", "★"),
            (Set::Unicode, "0x1f400", "🐀"),
            (Set::Unicode, "A", "A"),
            (Set::Unicode, "snowman", "☃"),
            (Set::NerdFont, "nf-fa-github", "\u{f09b}"),
            (Set::NerdFont, "md-rocket_launch", "\u{f14de}"),
        ] {
            set.search(query, None, &mut results);
            assert_eq!(results[0].text(), expected, "{query}");
        }
        Set::Unicode.search("small lamda greek", None, &mut results);
        assert!(results.iter().any(|icon| icon.text() == "λ"));
    }

    #[test]
    fn only_picker_values_can_be_inserted() {
        for data in [NERD_FONT, KAOMOJI] {
            assert_eq!(entries(data).count(), data.lines().count());
            for (glyph, name) in entries(data) {
                assert!(valid_icon(glyph), "{name}");
            }
        }
        for text in ["🧑‍🚀", "👍🏿", "★"] {
            assert!(valid_icon(text));
        }
        for text in [
            "", " ", "rm", "one\ntwo", "\n", "\x1b", "\u{202e}", "\u{200b}",
        ] {
            assert!(!valid_icon(text));
        }
    }
}
