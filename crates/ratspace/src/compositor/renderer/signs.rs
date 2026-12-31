//! Space signs use blocks in the existing terminal grid. No separate font
//! atlas, scene texture or surface is allocated for each saved location.
use super::{RatatuiBuffer, Style};
use crate::session::{Name, profiles::Accent};
use font8x8::{BASIC_FONTS, UnicodeFonts};

pub(in crate::compositor) fn large(name: &Name, height: usize, available: i64) -> bool {
    height <= 15 && name.as_str().len() as i64 * 8 <= available
}

pub(super) fn draw(cells: &mut RatatuiBuffer, x: i64, y: i64, name: &Name, accent: Accent) {
    let width = i64::from(cells.area.width);
    let height = i64::from(cells.area.height);
    if x >= width || y >= height || x + 8 * name.as_str().len() as i64 <= 0 || y + 4 <= 0 {
        return;
    }
    let style = Style::new().fg(accent.fg());
    for (i, c) in name.as_str().chars().enumerate() {
        let x = x + 8 * i as i64;
        if x >= width {
            break;
        }
        if x + 8 <= 0 {
            continue;
        }
        let Some(glyph) = BASIC_FONTS.get(c) else {
            continue;
        };
        for row in 0..4 {
            let at = y + row as i64;
            if !(0..height).contains(&at) {
                continue;
            }
            for col in 0..8 {
                let left = x + col;
                if !(0..width).contains(&left) {
                    continue;
                }
                let bit = 1 << col;
                let symbol = match (glyph[2 * row] & bit != 0, glyph[2 * row + 1] & bit != 0) {
                    (true, true) => "█",
                    (true, false) => "▀",
                    (false, true) => "▄",
                    _ => continue,
                };
                cells[(left as u16, at as u16)]
                    .set_symbol(symbol)
                    .set_style(style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_sign_clips_at_all_four_edges() {
        let name = "Books".parse().unwrap();
        let mut buf = RatatuiBuffer::empty(ratatui::layout::Rect::new(0, 0, 9, 3));
        draw(&mut buf, -5, -1, &name, Accent::Mint);
        assert!(buf.content.iter().any(|c| c.fg == Accent::Mint.fg()));
        assert!(large(&name, 12, 40));
        assert!(!large(&name, 12, 39));
        assert!(!large(&name, 30, 80));
    }
}
