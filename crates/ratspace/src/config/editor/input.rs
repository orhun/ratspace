use super::{Edit, Editor, Focus, TABS, THEMES, sections, themes};
use anyhow::{Result, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use toml_edit::Value;

impl Editor {
    pub(super) fn key(&mut self, k: KeyEvent) -> Result<bool> {
        use KeyCode::*;
        self.message = None;
        self.drag = None;
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if std::mem::take(&mut self.recording) {
            if k.code != Esc {
                self.record(k)?;
            }
            return Ok(false);
        }
        if self.discard {
            self.discard = false;
            return Ok(matches!(k.code, Char('y' | 'Y')));
        }
        if ctrl && k.code == Char('s') {
            self.save()?;
            return Ok(false);
        }
        if let Some(effects) = &mut self.effects {
            match k.code {
                Up | Char('k') => effects.navigate(-1),
                Down | Char('j') => effects.navigate(1),
                PageUp => effects.navigate(-(self.page as isize)),
                PageDown => effects.navigate(self.page as isize),
                Home => effects.navigate(isize::MIN),
                End => effects.navigate(isize::MAX),
                Char(' ') => effects.toggle(),
                Enter => self.accept_effects()?,
                Esc => self.effects = None,
                _ => {}
            }
            return Ok(false);
        }
        let slider = (self.edit.is_some() && self.focus == Focus::Fields)
            .then(|| self.slider(self.name()))
            .flatten();
        if let Some(edit) = self.edit.as_mut() {
            match k.code {
                Esc => self.edit = None,
                Enter => self.accept()?,
                Tab | BackTab if edit.channel.is_some() => {
                    let colors = themes::swatches(&self.doc);
                    let rgb = themes::rgb(&edit.text);
                    let current = colors.iter().position(|c| Some(*c) == rgb);
                    let idx = if k.code == Tab {
                        current.map_or(0, |i| (i + 1) % colors.len())
                    } else {
                        current
                            .unwrap_or(0)
                            .checked_sub(1)
                            .unwrap_or(colors.len() - 1)
                    };
                    edit.replace(themes::hex(colors[idx]));
                }
                Up | Down | Left | Right
                    if let Some(slider) = slider
                        && (matches!(k.code, Up | Down) || edit.selected())
                        && let Ok(n) = edit.text.parse() =>
                {
                    edit.replace(slider.adjust(n, matches!(k.code, Right | Up)).to_string());
                }
                _ => edit.key(k),
            }
            return Ok(false);
        }
        if ctrl && k.code == Char('z') {
            self.preview = None;
            if let Some(old) = self.history.pop() {
                self.doc.draft = old.parse()?;
                self.dirty = self.doc.dirty();
                self.refresh();
                self.message = Some("Undid last change".into());
            }
            return Ok(false);
        }
        match k.code {
            Esc if self.focus != Focus::Groups => self.back(),
            Char('q') | Esc | Char('c') if k.code != Char('c') || ctrl => {
                self.discard = self.dirty;
                return Ok(!self.dirty);
            }
            Tab => self.select((self.tab + 1) % TABS.len(), 0)?,
            BackTab => self.select((self.tab + TABS.len() - 1) % TABS.len(), 0)?,
            Char(c @ '1'..='6') => self.select((c as u8 - b'1') as usize, 0)?,
            Up | Down
                if self.focus == Focus::Items && k.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.reorder(k.code == Down)?
            }
            Up | Char('k') => self.navigate(-1)?,
            Down | Char('j') => self.navigate(1)?,
            PageUp => self.navigate(-(self.page as isize))?,
            PageDown => self.navigate(self.page as isize)?,
            Home => self.navigate(isize::MIN)?,
            End => self.navigate(isize::MAX)?,
            Enter | Char(' ') => self.enter()?,
            Left | Char('h') if self.focus == Focus::Items => self.back(),
            Right | Char('l') if self.focus == Focus::Groups => self.enter()?,
            Left | Right | Char('h' | 'l')
                if self.focus == Focus::Fields && !self.name().is_empty() =>
            {
                let forward = matches!(k.code, Right | Char('l'));
                if !self.adjust(forward)? {
                    if forward {
                        self.enter()?;
                    } else {
                        self.back();
                    }
                }
            }
            Char('r') if self.focus == Focus::Items && self.name() == "keys" => {
                self.recording = self.value().as_array().is_some_and(|a| self.item < a.len());
            }
            Char('n') if self.focus == Focus::Items => {
                self.item = self.value().as_array().unwrap().len();
                self.edit = Some(Edit::new(
                    sections::new_entry(self.section(), self.name()),
                    true,
                    false,
                ))
            }
            Char('n')
                if self.tab != THEMES
                    && let Some(example) = sections::example(self.section()) =>
            {
                self.focus = Focus::Fields;
                self.edit = Some(Edit::new(Value::from(example), false, true));
            }
            Delete if self.focus == Focus::Items => {
                let mut value = self.value();
                let array = value.as_array_mut().unwrap();
                if self.item < array.len() {
                    array.remove(self.item);
                    self.apply(value)?;
                }
            }
            Delete if self.focus == Focus::Fields && !self.name().is_empty() => {
                self.write(None, None)?
            }
            _ => {}
        }
        Ok(false)
    }

    fn back(&mut self) {
        self.focus = if self.focus == Focus::Items {
            Focus::Fields
        } else {
            Focus::Groups
        };
    }

    pub(super) fn navigate(&mut self, delta: isize) -> Result<()> {
        let next = |i: usize, len: usize| i.saturating_add_signed(delta).min(len.saturating_sub(1));
        match self.focus {
            Focus::Groups => {
                let count = if self.tab == THEMES {
                    self.presets.len()
                } else {
                    TABS[self.tab].1.len()
                };
                self.select(self.tab, next(self.group, count))?;
            }
            Focus::Fields => self.field = next(self.field, self.fields.len()),
            Focus::Items => self.item = next(self.item, self.value().as_array().unwrap().len() + 1),
        }
        Ok(())
    }

    pub(super) fn enter(&mut self) -> Result<()> {
        match self.focus {
            Focus::Groups if self.tab == THEMES => {
                let preset = themes::apply(&self.doc, self.group)?;
                self.change(preset);
                self.preview = None;
                self.message = Some(format!(
                    "{} applied to draft. Ctrl+S to save",
                    self.presets[self.group]
                ));
            }
            Focus::Groups => self.focus = Focus::Fields,
            Focus::Fields if self.effect_field() => {
                self.effects = Some(super::effects::Effects::new(self.name(), &self.value()));
            }
            Focus::Fields if self.name().is_empty() => {
                if let Some(example) = sections::example(self.section()) {
                    self.edit = Some(Edit::new(Value::from(example), false, true));
                }
            }
            Focus::Fields => {
                let value = self.value();
                if value.is_array() {
                    self.focus = Focus::Items;
                    self.item = 0;
                } else if value.is_bool()
                    || !sections::choices(self.section(), self.name()).is_empty()
                {
                    self.adjust(true)?;
                } else {
                    self.edit = Some(Edit::new(value, false, false));
                }
            }
            Focus::Items => {
                let value = self.value();
                let item = value.as_array().unwrap().get(self.item);
                let entry = item
                    .cloned()
                    .unwrap_or_else(|| sections::new_entry(self.section(), self.name()));
                self.edit = Some(Edit::new(entry, item.is_none(), false));
            }
        }
        Ok(())
    }

    fn adjust(&mut self, forward: bool) -> Result<bool> {
        if self.effect_field() {
            return Ok(false);
        }
        let value = self.value();
        let delta = if forward { 1 } else { -1 };
        let choices = sections::choices(self.section(), self.name());
        let next = if let Some(flag) = value.as_bool() {
            Value::from(!flag)
        } else if let Some(slider) = self.slider(self.name()) {
            let n = self
                .numeric(self.section(), self.name())
                .unwrap_or_else(|| self.opacity());
            slider.adjust(n, forward)
        } else if let Some(n) = value.as_integer() {
            Value::from(n.saturating_add(delta).max(0))
        } else if let Some(n) = value.as_float() {
            let step = if matches!(self.name(), "size" | "font_size") {
                1.0
            } else {
                0.1
            };
            Value::from(((n + step * delta as f64) * 100.).round() / 100.)
        } else if !choices.is_empty() {
            let index = choices
                .iter()
                .position(|c| Some(c.as_str()) == value.as_str())
                .unwrap_or_default();
            Value::from(
                choices[(index as i64 + delta).rem_euclid(choices.len() as i64) as usize].as_str(),
            )
        } else {
            return Ok(false);
        };
        self.apply(next)?;
        Ok(true)
    }

    fn record(&mut self, event: KeyEvent) -> Result<()> {
        let mut keys = self.value();
        let entry = keys
            .as_array_mut()
            .and_then(|a| a.get_mut(self.item))
            .and_then(Value::as_inline_table_mut)
            .ok_or_else(|| anyhow::anyhow!("Select a shortcut to record"))?;
        let mut mods = event.modifiers;
        let key = match event.code {
            KeyCode::Char(' ') => "Space".to_owned(),
            KeyCode::Char(c) => {
                if c.is_ascii_uppercase() {
                    mods.insert(KeyModifiers::SHIFT);
                }
                c.to_ascii_lowercase().to_string()
            }
            KeyCode::F(n) => format!("F{n}"),
            KeyCode::BackTab => {
                mods.insert(KeyModifiers::SHIFT);
                "Tab".to_owned()
            }
            other => format!("{other:?}"),
        };
        let names = [
            (KeyModifiers::CONTROL, "ctrl"),
            (KeyModifiers::ALT, "alt"),
            (KeyModifiers::SHIFT, "shift"),
            (KeyModifiers::SUPER, "super"),
        ];
        let with = names
            .iter()
            .filter_map(|(flag, name)| mods.contains(*flag).then_some(*name))
            .collect::<Vec<_>>()
            .join("|");
        entry.insert("key", Value::from(key));
        if with.is_empty() {
            entry.remove("with");
        } else {
            entry.insert("with", Value::from(with));
        }
        self.apply(keys)
    }

    fn reorder(&mut self, down: bool) -> Result<()> {
        let mut value = self.value();
        let array = value.as_array_mut().unwrap();
        let to = self.item.saturating_add_signed(if down { 1 } else { -1 });
        if self.item < array.len() && to < array.len() && self.item != to {
            let item = array.remove(self.item);
            array.insert_formatted(to, item);
            self.item = to;
            self.apply(value)?;
        }
        Ok(())
    }

    pub(super) fn accept(&mut self) -> Result<()> {
        let edit = self.edit.as_ref().unwrap();
        let (key, entry) = edit.value()?;
        if let Some(key) = key {
            ensure!(
                self.doc.get(self.section(), &key).is_none(),
                "That name already exists"
            );
            self.write(Some(&key), Some(entry))?;
            self.field = self
                .fields
                .iter()
                .position(|k| k == &key)
                .unwrap_or_default();
        } else if self.focus == Focus::Items {
            let mut value = self.value();
            let array = value.as_array_mut().unwrap();
            if edit.append {
                self.item = array.len();
                array.push(entry);
            } else {
                array.replace(self.item, entry);
            }
            self.apply(value)?;
        } else {
            self.apply(entry)?;
        }
        self.edit = None;
        Ok(())
    }
}
