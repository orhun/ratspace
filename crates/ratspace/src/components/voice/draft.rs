use ratspace_component::prelude::*;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Draft {
    pub text: String,
    pub cursor: usize,
    before_edit: Option<String>,
    history: VecDeque<String>,
    current: Option<String>,
    depth: usize,
}

impl Draft {
    pub fn replace(&mut self, text: String, limit: usize) {
        let previous = self
            .current
            .take()
            .unwrap_or_else(|| std::mem::take(&mut self.text));
        if limit > 0 && !previous.is_empty() {
            self.history.push_front(previous);
            self.history.truncate(limit);
        }
        self.depth = 0;
        self.text = text;
    }

    pub fn browse(&mut self, older: bool) -> String {
        if self.history.is_empty() {
            return "No earlier drafts".into();
        }
        if older {
            if self.depth == 0 {
                self.current = Some(std::mem::take(&mut self.text));
            }
            self.depth = (self.depth + 1).min(self.history.len());
        } else {
            self.depth = self.depth.saturating_sub(1);
        }
        if self.depth == 0 {
            if let Some(text) = self.current.take() {
                self.text = text;
            }
            return "Latest draft".into();
        }
        self.text.clone_from(&self.history[self.depth - 1]);
        format!("History {}/{} · ↓ newer", self.depth, self.history.len())
    }

    pub fn editing(&self) -> bool {
        self.before_edit.is_some()
    }

    pub fn begin(&mut self) {
        self.cursor = self.text.len();
        self.before_edit = Some(self.text.clone());
    }

    pub fn insert(&mut self, value: &str) {
        let value = value.replace(char::is_control, " ");
        if self.text.len() + value.len() <= 16 * 1024 {
            self.text.insert_str(self.cursor, &value);
            self.cursor += value.len();
        }
    }

    pub fn edit(&mut self, event: Event) -> bool {
        match event {
            Event::Paste(value) => self.insert(&value),
            Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release => {
                match key.code {
                    KeyCode::Esc => self.text = self.before_edit.take().unwrap(),
                    KeyCode::Enter => {
                        self.before_edit = None;
                    }
                    KeyCode::Home => self.cursor = 0,
                    KeyCode::End => self.cursor = self.text.len(),
                    KeyCode::Left => {
                        self.cursor = self.text.floor_char_boundary(self.cursor.saturating_sub(1))
                    }
                    KeyCode::Right => self.cursor = self.text.ceil_char_boundary(self.cursor + 1),
                    KeyCode::Backspace if self.cursor > 0 => {
                        self.cursor = self.text.floor_char_boundary(self.cursor - 1);
                        self.text.remove(self.cursor);
                    }
                    KeyCode::Delete if self.cursor < self.text.len() => {
                        self.text.remove(self.cursor);
                    }
                    KeyCode::Char(c)
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        self.insert(&c.to_string())
                    }
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_history_forgets_previous_drafts_and_browsing_preserves_current() {
        let mut d = Draft::default();
        for t in ["private", "one"] {
            d.replace(t.into(), 0);
        }
        d.browse(true);
        assert!(d.history.is_empty());
        for t in ["two", "three"] {
            d.replace(t.into(), 1);
        }
        d.browse(true);
        d.browse(true);
        assert_eq!(d.text, "two");
        d.browse(false);
        assert_eq!(d.text, "three");
    }

    #[test]
    fn cancelling_unicode_edits_restores_the_original() {
        let mut d = Draft::default();
        d.replace("🐀ß".into(), 0);
        d.begin();
        let press = |key| Event::Key(KeyEvent::new(key, KeyModifiers::NONE));
        d.edit(press(KeyCode::Left));
        d.edit(press(KeyCode::Backspace));
        d.insert("ä");
        assert_eq!(d.text, "äß");
        d.edit(press(KeyCode::Esc));
        assert_eq!(d.text, "🐀ß");
    }
}
