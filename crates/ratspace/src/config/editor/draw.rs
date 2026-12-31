use super::{Editor, Focus, TABS, THEMES, Target, sections, themes};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, BorderType, Paragraph, Widget, Wrap},
};
use toml_edit::Item;

mod controls;
mod effects;
mod settings;

#[derive(Clone, Copy)]
struct Palette {
    bg: Color,
    panel: Color,
    selected: Color,
    accent: Color,
    text: Color,
    muted: Color,
    value: Color,
    comment: Color,
}

impl Editor {
    fn palette(&self) -> Palette {
        let bg = self.color("theme", "background");
        let text = self.color("theme", "foreground");
        // Muted Base16 colors are sometimes intended for dividers only.
        // Keep navigation and help legible on both light and dark backgrounds.
        let legible = |color| match (color, bg, text) {
            (Color::Rgb(r, g, b), Color::Rgb(x, y, z), Color::Rgb(tr, tg, tb)) => {
                let luma = |r: u8, g: u8, b: u8| {
                    (54 * i32::from(r) + 183 * i32::from(g) + 19 * i32::from(b)) / 256
                };
                if (luma(r, g, b) - luma(x, y, z)).abs() >= 95 {
                    return color;
                }
                let blend = |a: u8, b: u8| ((u16::from(a) + 2 * u16::from(b)) / 3) as u8;
                Color::Rgb(blend(r, tr), blend(g, tg), blend(b, tb))
            }
            _ => color,
        };
        Palette {
            bg,
            text,
            panel: self.color("theme.ui", "inactive"),
            selected: self.color("theme.ui", "selected"),
            accent: legible(self.color("spacebar.theme", "accent")),
            muted: legible(self.color("theme.ui", "muted")),
            value: legible(self.color("theme.normal", "blue")),
            comment: legible(self.color("theme.normal", "green")),
        }
    }
}

pub(super) fn line(buf: &mut Buffer, r: Rect, text: &str, style: Style) {
    if !r.is_empty() {
        buf.set_stringn(r.x, r.y, text, r.width as usize, style);
    }
}

pub(super) fn row(r: Rect, i: u16) -> Rect {
    Rect::new(r.x, r.y + i, r.width, u16::from(i < r.height))
}

fn window(selected: usize, count: usize, height: usize) -> usize {
    selected
        .saturating_sub(height / 2)
        .min(count.saturating_sub(height))
}

impl Editor {
    pub(super) fn draw(&mut self, buf: &mut Buffer) {
        self.hits.clear();
        let p = self.palette();
        let area = buf.area;
        let (w, h) = (area.width, area.height);
        buf.set_style(area, Style::new().bg(p.bg).fg(p.text));
        if w < 48 || h < 12 {
            line(
                buf,
                area,
                "Enlarge to 48 × 12 to configure Ratspace",
                Style::new().fg(p.accent),
            );
            return;
        }
        let plain = Style::new().fg(p.text);
        line(
            buf,
            Rect::new(1, 0, 20, 1),
            "✦ ratspace",
            plain.fg(p.accent).bold(),
        );
        if w >= 72 {
            line(
                buf,
                Rect::new(15, 0, w - 41, 1),
                &self.doc.path.to_string_lossy(),
                plain.fg(p.muted),
            );
        }
        let save = Rect::new(w - 24, 0, 23, 1);
        line(
            buf,
            save,
            if self.dirty {
                "● Edited   Ctrl+S Save"
            } else {
                "           Ctrl+S Save"
            },
            plain.fg(if self.dirty { p.accent } else { p.value }),
        );
        self.hits.push((save, Target::Save));
        let compact = w < 76;
        let mut x = 1;
        for (i, (name, _)) in TABS.iter().enumerate() {
            let name = if compact {
                ["View", "Themes", "Bar", "Input", "Keys", "System"][i]
            } else {
                name
            };
            let text = if compact {
                format!(" {name} ")
            } else {
                format!(" {} {name}  ", i + 1)
            };
            let rect = Rect::new(x, 2, text.len() as u16, 1);
            line(
                buf,
                rect,
                &text,
                if self.tab == i {
                    plain.fg(p.bg).bg(p.accent).bold()
                } else {
                    plain.fg(p.muted).bg(p.panel)
                },
            );
            self.hits.push((rect, Target::Tab(i)));
            x += rect.width;
        }
        let footer = if self.message.is_some() { 3 } else { 2 };
        let body = Rect::new(1, 4, w - 2, h - 4 - footer);
        let side = if w < 64 { 14 } else { (w / 4).clamp(18, 24) };
        let nav = Rect::new(1, body.y, side, body.height);
        let main = Rect::new(nav.right() + 1, body.y, body.width - side - 1, body.height);
        let preview_h = if self.effects.is_some() {
            self.effect_panel(buf, body, p);
            0
        } else {
            self.groups(buf, nav, p);
            self.main_panel(buf, main, p)
        };

        let hint = if self.effects.is_some() {
            "↑↓ preview  Space toggle  Enter apply  Esc back"
        } else if self.recording {
            "Press the new shortcut without the leader   Esc cancel"
        } else if self.discard {
            "Discard unsaved changes?   y discard   n keep editing"
        } else if let Some(edit) = &self.edit {
            if edit.channel.is_some() {
                "Tab palette   ↑↓ RGB   ←→ adjust   # hex   Enter accept   Esc cancel"
            } else if self.slider(self.name()).is_some() {
                "Type a number   ↑↓ adjust   Enter accept   Esc cancel"
            } else {
                "Type to replace   ←→ edit   Ctrl+U clear   Enter accept   Esc cancel"
            }
        } else if self.tab == THEMES {
            "↑↓ preview   Enter apply   Tab sections   Ctrl+Z undo   q quit"
        } else if self.focus == Focus::Groups {
            "↑↓ select   Enter configure   Tab sections   Ctrl+Z undo   q quit"
        } else if self.focus == Focus::Items && self.name() == "keys" {
            "r record   Enter edit   n add   Del remove   Esc back"
        } else if self.focus == Focus::Items {
            "Enter edit   n add   Del remove   Shift+↑↓ move   Esc back"
        } else if sections::example(self.section()).is_some() {
            "Enter edit   n add   Del reset/remove   Esc back"
        } else {
            "Enter edit   ←→ change   Del reset   Esc back   Ctrl+Z undo"
        };
        if let Some(message) = &self.message {
            Paragraph::new(message.replace('\n', " "))
                .style(plain.fg(p.value))
                .wrap(Wrap { trim: true })
                .render(Rect::new(1, h - footer, w - 2, footer - 1), buf);
        } else if let Some(effects) = &self.effects {
            let help = if effects.checked == [0] {
                "Random cycles through the space presets."
            } else if effects.checked.len() == 1 {
                "Check more to rotate every 15 seconds."
            } else {
                "Checked effects rotate every 15 seconds."
            };
            line(
                buf,
                Rect::new(1, h - 2, w - 2, 1),
                help,
                plain.fg(p.comment),
            );
        } else if self.focus == Focus::Groups && self.tab != THEMES && preview_h >= 5 {
            line(
                buf,
                Rect::new(1, h - 2, w - 2, 1),
                "Click a part of the preview to configure it.",
                plain.fg(p.muted),
            );
        } else if self.focus != Focus::Groups && self.edit.is_none() && !self.recording {
            let comment = [&self.doc.draft, &self.doc.panel, &self.doc.defaults]
                .into_iter()
                .find_map(|doc| {
                    super::document::table(doc, self.section())
                        .and_then(|t| t.get(self.name()))
                        .and_then(Item::as_value)
                        .and_then(|v| v.decor().suffix())
                        .and_then(|s| s.as_str())
                        .filter(|s| s.contains('#'))
                })
                .unwrap_or("")
                .trim_start_matches([' ', '#']);
            let help = match (self.section(), self.name()) {
                ("spacebar", "left" | "center" | "right" | "details") => {
                    "Widgets appear in list order. Add one name per row."
                }
                ("spacelock", "animation") => "Enter to preview and select backgrounds.",
                ("spacelock", "shader") => "Enter to preview colors for the ASCII logo.",
                ("theme" | "theme.space", "background_image") => {
                    "Path to a PNG, JPEG or WebP wallpaper"
                }
                ("theme", "pane_opacity") => "0.0 transparent to 1.0 opaque",
                (_, "keys") if self.focus == Focus::Items => {
                    "Record just the keys or edit the whole binding as TOML."
                }
                (_, "keys") => "Press Enter to browse, record or add shortcuts.",
                ("autostart", _) => {
                    "Add one command per row, for example [\"firefox\", \"--new-window\"]."
                }
                ("window_groups", _) => "Assign an app ID to a tab, a list of tabs or \"*\".",
                _ => comment,
            };
            if !help.is_empty() {
                line(
                    buf,
                    Rect::new(1, h - 2, w - 2, 1),
                    &format!("# {help}"),
                    plain.fg(p.comment),
                );
            }
        }
        line(
            buf,
            Rect::new(1, h - 1, w - 2, 1),
            hint,
            plain.fg(if self.discard || self.recording {
                p.accent
            } else {
                p.text
            }),
        );
    }

    fn main_panel(&mut self, buf: &mut Buffer, main: Rect, p: Palette) -> u16 {
        let plain = Style::new().fg(p.text);
        let themes = self.tab == THEMES;
        let preview_h = if themes {
            main.height.saturating_sub(2)
        } else if self.tab < 3 && main.height >= 10 {
            let need = if self.edit.as_ref().is_some_and(|e| e.channel.is_some()) {
                7
            } else {
                3
            };
            (main.height / 2 + 1).max(7).min(main.height - need)
        } else {
            0
        };
        let preview_h = if !themes && preview_h < 7 {
            0
        } else {
            preview_h
        };
        if preview_h >= 5 {
            let frame = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(plain.fg(p.muted))
                .title(ratatui::text::Span::styled(
                    " Live preview ",
                    plain.fg(p.accent).bold(),
                ));
            let outer = Rect::new(main.x, main.y, main.width, preview_h);
            let inner = frame.inner(outer);
            frame.render(outer, buf);
            self.desktop(buf, inner);
        }
        if themes {
            let text = if self.preview.is_some() {
                "Enter to use this palette · Ctrl+S to save"
            } else {
                "Palette in draft · Ctrl+Z to undo"
            };
            line(buf, row(main, main.height - 1), text, plain.fg(p.value));
        } else {
            self.settings(
                buf,
                Rect::new(
                    main.x,
                    main.y + preview_h,
                    main.width,
                    main.height - preview_h,
                ),
                p,
            );
        }
        preview_h
    }

    fn groups(&mut self, buf: &mut Buffer, area: Rect, p: Palette) {
        let themes = self.tab == THEMES;
        let count = if themes {
            self.presets.len()
        } else {
            TABS[self.tab].1.len()
        };
        let top = window(self.group, count, area.height as usize);
        if self.focus == Focus::Groups {
            self.page = area.height as usize;
        }
        for (offset, i) in (top..count).take(area.height as usize).enumerate() {
            let r = row(area, offset as u16);
            let selected = i == self.group;
            let style = if selected {
                Style::new().fg(p.accent).bg(p.selected).bold()
            } else {
                Style::new().fg(p.muted)
            };
            let name = if themes {
                self.presets[i]
            } else {
                TABS[self.tab].1[i].0
            };
            buf.set_style(r, style);
            line(
                buf,
                r,
                &format!("{} {name}", if selected { "▸" } else { " " }),
                style,
            );
            self.hits.push((r, Target::Group(i)));
        }
        if count > area.height as usize {
            let y = area.y + ((area.height as usize - 1) * self.group / (count - 1)) as u16;
            buf[(area.right() - 1, y)].set_symbol("┃").set_fg(p.accent);
        }
    }
}
