//! A short, deterministic star trail for the existing splash, with no idle timer.
use super::effects::mix;
use crate::ui::{self, LOGO};
use ratatui::{
    buffer::Buffer,
    style::{Color, Style},
};
use std::time::Duration;

pub(in crate::compositor) const END: u8 = 32;

pub(in crate::compositor) fn step(elapsed: Duration, enabled: bool) -> u8 {
    if enabled {
        (elapsed.as_millis() / 40).min(END.into()) as u8
    } else {
        END
    }
}

pub(super) fn wordmark(cells: &mut Buffer, top: u16, style: Style, accent: Color, frame: u8) {
    if frame >= END {
        ui::wordmark(cells, top, style);
        return;
    }
    let width = ui::logo_width();
    let left = (cells.area.width - width) / 2;
    let t = f32::from(frame) / f32::from(END);
    let text = style.fg.unwrap_or_default();
    let sky = style.bg.unwrap_or_default();
    // Draw the trails first so a crossing star never erases a settled letter.
    for (row, line) in LOGO.iter().enumerate() {
        for (col, ch) in line.bytes().enumerate() {
            let seed = (row * 47 + col) as u32;
            if ch == b' ' || !seed.is_multiple_of(3) {
                continue;
            }
            let hash = seed.wrapping_mul(0x9e37_79b9);
            let remaining = (landing(col, width) - t) / 0.48;
            if !(0.0..1.0).contains(&remaining) {
                continue;
            }
            let angle = (hash >> 24) as f32 * 0.025 + remaining * 1.5;
            let radius = remaining * remaining * (7.0 + (hash & 15) as f32);
            let x = f32::from(left) + col as f32 + radius * angle.cos();
            let y = f32::from(top) + row as f32 + 0.5 * radius * angle.sin();
            let (x, y) = (x.round() as i32, y.round() as i32);
            if x < 0
                || y < 0
                || x >= i32::from(cells.area.width)
                || y >= i32::from(cells.area.height)
            {
                continue;
            }
            let color = if hash & 3 == 0 { accent } else { text };
            cells[(x as u16, y as u16)]
                .set_symbol(if remaining < 0.2 { "✦" } else { "·" })
                .set_fg(mix(sky, color, 0.8 * (1.0 - remaining)));
        }
    }
    for (row, line) in LOGO.iter().enumerate() {
        for (col, ch) in line.char_indices() {
            let age = t - landing(col, width);
            if age < -0.07 || (ch == ' ' && age < 0.0) {
                continue;
            }
            let cell = &mut cells[(left + col as u16, top + row as u16)];
            if ch == ' ' {
                cell.set_char(ch).set_style(style);
            } else if age < 0.0 {
                cell.set_symbol("⠤").set_fg(mix(sky, text, 0.55));
            } else {
                // One warm glint passes over the letters and settles to the theme.
                let shine = (1.0 - (age / 0.20)).max(0.0);
                cell.set_char(ch)
                    .set_style(style.fg(mix(text, accent, 0.65 * shine)));
            }
        }
    }
}

fn landing(col: usize, width: u16) -> f32 {
    0.28 + 0.48 * col as f32 / f32::from(width)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn intro_settles_on_the_existing_logo_even_at_minimum_size() {
        let area = Rect::new(0, 0, ui::logo_width(), LOGO.len() as u16);
        let style = Style::default()
            .fg(Color::Rgb(200, 220, 240))
            .bg(Color::Rgb(16, 20, 32));
        let mut expected = Buffer::empty(area);
        ui::wordmark(&mut expected, 0, style);
        let frame = |i| {
            let mut cells = Buffer::empty(area);
            wordmark(&mut cells, 0, style, Color::Rgb(255, 200, 50), i);
            cells
        };
        assert_ne!(frame(END / 2), expected);
        assert_eq!(frame(END - 1), expected);
        assert_eq!(frame(step(Duration::ZERO, false)), expected);
        assert_eq!(frame(step(Duration::from_secs(2), true)), expected);
    }
}
