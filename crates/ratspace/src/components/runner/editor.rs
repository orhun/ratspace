//! Edit the shell script as UTF-8. Layout and mouse hit testing use the same visual rows.
use super::{BLUE, MUTED, PANEL, TEXT};
use ratspace_component::prelude::*;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct Editor {
    pub text: String,
    cursor: usize,
    rows: Vec<usize>,
    offset: usize,
    area: Rect,
}

impl Editor {
    pub fn valid(text: &str) -> bool {
        text.len() <= 2048 && !text.chars().any(|c| c.is_control() && c != '\n')
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.into();
        self.cursor = text.len();
    }

    pub fn insert(&mut self, text: &str) -> bool {
        if self.text.len() + text.len() > 2048 || !Self::valid(text) {
            return false;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        true
    }

    fn row(&self) -> usize {
        self.rows
            .partition_point(|&start| start <= self.cursor)
            .saturating_sub(1)
    }

    fn line(&self, row: usize) -> &str {
        let end = self.rows.get(row + 1).copied().unwrap_or(self.text.len());
        self.text[self.rows[row]..end].trim_end_matches('\n')
    }

    fn column(&self) -> usize {
        self.text[self.rows[self.row()]..self.cursor].width()
    }

    fn place(&mut self, row: usize, column: usize) {
        let row = row.min(self.rows.len() - 1);
        let mut x = 0;
        let mut cursor = self.rows[row];
        for g in self.line(row).graphemes(true) {
            x += g.width();
            if x > column || Some(&(cursor + g.len())) == self.rows.get(row + 1) {
                break;
            }
            cursor += g.len();
        }
        self.cursor = cursor;
    }

    pub fn click(&mut self, x: u16, y: u16) -> bool {
        if !self.area.contains((x, y).into()) {
            return false;
        }
        self.reflow(self.area.width.into(), true);
        self.place(
            self.offset + usize::from(y - self.area.y),
            usize::from(x - self.area.x),
        );
        true
    }

    pub fn key(&mut self, key: KeyEvent) -> bool {
        // A batch of keystrokes may arrive between frames.
        if matches!(key.code, KeyCode::Up | KeyCode::Down) {
            self.reflow(self.area.width.max(1).into(), true);
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let before = &self.text[..self.cursor];
        let after = &self.text[self.cursor..];
        match key.code {
            KeyCode::Left if ctrl => {
                let left = before.trim_end();
                self.cursor = left.len() - left.split_whitespace().next_back().unwrap_or("").len();
            }
            KeyCode::Right if ctrl => {
                let right = after.trim_start();
                self.cursor +=
                    after.len() - right.len() + right.split_whitespace().next().unwrap_or("").len();
            }
            KeyCode::Left | KeyCode::Backspace => {
                if let Some((pos, _)) = before.grapheme_indices(true).next_back() {
                    if key.code == KeyCode::Backspace {
                        self.text.drain(pos..self.cursor);
                    }
                    self.cursor = pos;
                }
            }
            KeyCode::Right | KeyCode::Delete => {
                if let Some(g) = after.graphemes(true).next() {
                    let end = self.cursor + g.len();
                    if key.code == KeyCode::Delete {
                        self.text.drain(self.cursor..end);
                    } else {
                        self.cursor = end;
                    }
                }
            }
            KeyCode::Home => {
                self.cursor = if ctrl {
                    0
                } else {
                    before.rfind('\n').map_or(0, |i| i + 1)
                }
            }
            KeyCode::End => {
                self.cursor += if ctrl {
                    after.len()
                } else {
                    after.find('\n').unwrap_or(after.len())
                }
            }
            KeyCode::Up if self.row() > 0 => self.place(self.row() - 1, self.column()),
            KeyCode::Down if self.row() + 1 < self.rows.len() => {
                self.place(self.row() + 1, self.column())
            }
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => {
                return self.insert("\n");
            }
            KeyCode::Char('u') if ctrl => self.set(""),
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                return self.insert(c.encode_utf8(&mut [0; 4]));
            }
            _ => return false,
        }
        true
    }

    fn reflow(&mut self, width: usize, editing: bool) {
        self.rows.clear();
        self.rows.push(0);
        let mut x = 0;
        for (i, g) in self.text.grapheme_indices(true) {
            if g == "\n" {
                self.rows.push(i + 1);
                x = 0;
                continue;
            }
            let w = g.width();
            if x > 0 && x + w > width {
                self.rows.push(i);
                x = 0;
            }
            x += w;
        }
        if editing && x >= width {
            self.rows.push(self.text.len());
        }
    }

    pub fn draw(&mut self, buf: &mut Buffer, editing: bool) -> u16 {
        let area = buf.area;
        let gutter = if area.width > 5 { 3 } else { 0 };
        let width = usize::from(area.width.saturating_sub(gutter + 1).max(1));
        self.reflow(width, editing);
        let limit = (area.height / 2).clamp(1, 10);
        let height = (self.rows.len() as u16)
            .max(if editing { 3 } else { 1 })
            .min(limit)
            .min(area.height);
        let rect = Rect { height, ..area };
        self.area = Rect::new(area.x + gutter, area.y, width as u16, height);
        let row = self.row();
        self.offset = if editing {
            self.offset
                .min(row)
                .min(self.rows.len().saturating_sub(height.into()))
                .max((row + 1).saturating_sub(height.into()))
        } else {
            0
        };
        if editing {
            buf.set_style(rect, Style::default().bg(Color::Rgb(28, 41, 58)));
        }
        for (index, line) in rect.rows().enumerate() {
            let i = self.offset + index;
            if i >= self.rows.len() {
                break;
            }
            if gutter != 0 {
                Line::from(if i == 0 { " $ " } else { " › " })
                    .fg(BLUE)
                    .render(line, buf);
            }
            let text = Rect {
                y: line.y,
                height: 1,
                ..self.area
            };
            if self.text.is_empty() && editing {
                Line::from(" Type a command").fg(MUTED).render(text, buf);
            } else {
                Line::from(self.line(i)).fg(TEXT).render(text, buf);
            }
            if editing && i == row {
                let x = text.x + self.column() as u16;
                if x < area.right() {
                    buf[(x, text.y)].set_bg(BLUE).set_fg(PANEL);
                }
            }
        }
        height
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_edits_whole_graphemes_and_preserves_surrounding_text() {
        let mut editor = Editor::default();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        editor.set("echo 🐀x");
        editor.key(key(KeyCode::Left));
        editor.key(key(KeyCode::Backspace));
        assert_eq!(editor.text, "echo x");
        editor.insert("e\u{301}");
        editor.key(key(KeyCode::Left));
        editor.key(key(KeyCode::Delete));
        assert_eq!(editor.text, "echo x");
        editor.key(key(KeyCode::Home));
        editor.key(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
        assert_eq!(editor.cursor, 4);
        editor.key(key(KeyCode::End));
        assert_eq!(editor.cursor, editor.text.len());
    }

    #[test]
    fn mouse_and_keyboard_share_wrapped_rows_even_between_frames() {
        let mut editor = Editor::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 12, 8));
        editor.set("0123456789");
        assert_eq!(editor.draw(&mut buf, true), 3);
        assert!(editor.click(4, 1));
        assert_eq!(editor.cursor, 9);
        editor.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(editor.cursor, 1);
        editor.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(editor.text, "0\n123456789");
        editor.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(editor.cursor, 10);
        editor.set("x");
        editor.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(editor.cursor, 1);
    }
}
