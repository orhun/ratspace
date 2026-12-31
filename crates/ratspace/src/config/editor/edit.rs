//! A single-line value editor with an optional RGB channel selector.
use super::themes::{hex, rgb};
use anyhow::{Result, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use toml_edit::{DocumentMut, Value};

pub(super) struct Edit {
    pub text: String,
    pub cursor: usize,
    pub channel: Option<usize>,
    pub assignment: bool,
    pub append: bool,
    original: Value,
    selected: bool,
}

impl Edit {
    pub fn new(mut value: Value, append: bool, assignment: bool) -> Self {
        value.decor_mut().clear();
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string().trim().to_owned());
        let channel = rgb(&text).map(|_| 0);
        Self {
            cursor: text.len(),
            text,
            channel,
            original: value,
            assignment,
            append,
            selected: true,
        }
    }

    pub fn value(&self) -> Result<(Option<String>, Value)> {
        if self.assignment {
            let doc = self.text.parse::<DocumentMut>()?;
            ensure!(doc.len() == 1, "Enter one name = value pair");
            let (name, item) = doc.iter().next().unwrap();
            return Ok((
                Some(name.to_owned()),
                item.clone()
                    .into_value()
                    .map_err(|_| anyhow::anyhow!("Expected a value"))?,
            ));
        }
        let value = if self.original.is_str() {
            if self.channel.is_some() {
                ensure!(rgb(&self.text).is_some(), "Use a color like #88c0d0");
            }
            Value::from(self.text.as_str())
        } else if self.original.is_float() {
            Value::from(self.text.trim().parse::<f64>()?)
        } else {
            self.text.parse::<Value>()?
        };
        Ok((None, value))
    }

    pub fn replace(&mut self, text: String) {
        self.text = text;
        self.cursor = self.text.len();
        self.selected = true;
    }

    pub fn insert(&mut self, s: &str) {
        if self.selected {
            self.clear();
        }
        if self.channel.is_some() && self.text.is_empty() && !s.starts_with('#') {
            self.text.push('#');
            self.cursor = 1;
        }
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    fn clear(&mut self) {
        self.selected = false;
        self.text.clear();
        self.cursor = 0;
    }

    pub fn key(&mut self, key: KeyEvent) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let prev = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8());
        match key.code {
            Char('u') if ctrl => self.clear(),
            Char(c) if !ctrl => {
                self.insert(&c.to_string());
                return;
            }
            Up | Down if self.channel.is_some() => {
                let delta = if key.code == Up { 2 } else { 1 };
                self.channel = Some((self.channel.unwrap() + delta) % 3);
            }
            Left | Right if self.channel.is_some() && !ctrl && rgb(&self.text).is_some() => {
                let mut channels = rgb(&self.text).unwrap();
                let step = if key.modifiers.contains(KeyModifiers::SHIFT) {
                    16
                } else {
                    1
                };
                let channel = &mut channels[self.channel.unwrap()];
                *channel = if key.code == Left {
                    channel.saturating_sub(step)
                } else {
                    channel.saturating_add(step)
                };
                self.text = hex(channels);
                self.cursor = self.text.len();
            }
            Left => self.cursor = prev,
            Right => self.cursor = next,
            Home => self.cursor = 0,
            End => self.cursor = self.text.len(),
            Backspace => {
                self.text.replace_range(prev..self.cursor, "");
                self.cursor = prev;
            }
            Delete => {
                self.text.replace_range(self.cursor..next, "");
            }
            _ => return,
        }
        self.selected = false;
    }

    pub fn selected(&self) -> bool {
        self.selected
    }
}
