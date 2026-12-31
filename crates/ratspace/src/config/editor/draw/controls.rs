use super::super::Edit;
use super::{Editor, Palette, Target, line, row, themes};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub(super) fn input(buf: &mut Buffer, r: Rect, edit: &Edit, p: Palette) {
    if r.is_empty() {
        return;
    }
    let mut start = 0;
    let mut col = edit.text[..edit.cursor].width();
    for c in edit.text[..edit.cursor].chars() {
        if col < usize::from(r.width) {
            break;
        }
        start += c.len_utf8();
        col = col.saturating_sub(c.width().unwrap_or(0));
    }
    let style = Style::new().bg(p.panel).fg(p.text);
    buf.set_style(r, style);
    line(
        buf,
        r,
        &edit.text[start..],
        if edit.selected() {
            style.bg(p.value).fg(p.bg)
        } else {
            style
        },
    );
    buf[(r.x + col as u16, r.y)].set_style(style.bg(p.accent).fg(p.bg));
}

impl Editor {
    // The value remains a text field, so every slider also accepts an exact number.
    pub(super) fn track(
        &mut self,
        buf: &mut Buffer,
        r: Rect,
        index: usize,
        p: Palette,
    ) -> (Rect, u16) {
        let key = &self.fields[index];
        let Some(slider) = self.slider(key).filter(|_| r.width >= 15) else {
            return (r, 0);
        };
        let fraction = slider.fraction(
            self.numeric(self.section(), key)
                .unwrap_or_else(|| self.opacity()),
        );
        let track = Rect::new(r.x + 8, r.y, (r.width - 9).min(35), 1);
        let thumb = (fraction * f64::from(track.width - 1)).round() as u16;
        for x in 0..track.width {
            let (glyph, tint) = if x == thumb {
                ("●", p.accent)
            } else if x < thumb {
                ("━", p.value)
            } else {
                ("─", p.muted)
            };
            buf[(track.x + x, track.y)].set_symbol(glyph).set_fg(tint);
        }
        self.hits.push((track, Target::Slider(index, slider)));
        (Rect { width: 7, ..r }, track.right())
    }

    pub(super) fn picker(&mut self, buf: &mut Buffer, area: Rect, p: Palette) {
        let Some(edit) = self.edit.as_ref() else {
            return;
        };
        let color = themes::rgb(&edit.text);
        let selected = edit.channel;
        let channels = color.unwrap_or_default();
        let style = Style::new().fg(p.text).bg(p.panel);
        let left = area.x + 9;
        let width = (area.width - 10).min(48);
        buf.set_style(area, style);
        line(buf, row(area, 0), " Palette", style);
        for (i, rgb) in themes::swatches(&self.doc).into_iter().enumerate() {
            let x = left + i as u16 * width / 16;
            let w = left + (i as u16 + 1) * width / 16 - x;
            let r = Rect::new(x, area.y, w, 1);
            let [red, green, blue] = rgb;
            buf.set_style(r, style.bg(Color::Rgb(red, green, blue)));
            if color == Some(rgb) {
                buf[(x, r.y)].set_symbol("✓").set_fg(contrast(rgb));
            }
            self.hits.push((r, Target::Swatch(rgb)));
        }
        for (channel, label) in ["R", "G", "B"]
            .iter()
            .enumerate()
            .take(area.height as usize - 1)
        {
            let r = row(area, channel as u16 + 1);
            let active = selected == Some(channel);
            let label = format!(
                "{} {label} {:>3}",
                if active { "›" } else { " " },
                channels[channel]
            );
            line(
                buf,
                r,
                &label,
                if active {
                    style.fg(p.accent).bold()
                } else {
                    style
                },
            );
            let thumb = (f64::from(channels[channel]) * f64::from(width - 1) / 255.).round() as u16;
            for x in 0..width {
                let mut sample = channels;
                sample[channel] = (x * 255 / (width - 1)) as u8;
                let [red, green, blue] = sample;
                let cell = &mut buf[(left + x, r.y)];
                cell.set_bg(Color::Rgb(red, green, blue));
                if x == thumb {
                    cell.set_symbol(if active { "┃" } else { "│" })
                        .set_fg(contrast(sample));
                }
            }
            self.hits
                .push((Rect::new(left, r.y, width, 1), Target::Channel(channel)));
        }
    }
}

fn contrast([r, g, b]: [u8; 3]) -> Color {
    if 54 * u32::from(r) + 183 * u32::from(g) + 19 * u32::from(b) > 128 * 256 {
        Color::Black
    } else {
        Color::White
    }
}
