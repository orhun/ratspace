//! Preview the highlighted effect independently of the checked rotation.
use super::{Editor, sections};
use anyhow::Result;
use toml_edit::{Array, Value};

pub(super) struct Effects {
    pub names: Vec<String>,
    pub cursor: usize,
    pub checked: Vec<usize>,
    original: Vec<usize>,
}

impl Effects {
    pub fn new(key: &str, value: &Value) -> Self {
        let names = sections::choices("spacelock", key);
        let mut checked: Vec<_> = names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                let selected = |v: &Value| v.as_str() == Some(name.as_str());
                (selected(value) || value.as_array().is_some_and(|a| a.iter().any(selected)))
                    .then_some(i)
            })
            .collect();
        if checked.is_empty() {
            checked.push(0);
        }
        Self {
            cursor: checked[0],
            original: checked.clone(),
            checked,
            names,
        }
    }

    // The editor prepends Random to the renderer's ordered list of named effects.
    #[cfg(feature = "lock")]
    pub fn highlighted<T: Default + Copy>(&self, all: &[T]) -> T {
        self.cursor
            .checked_sub(1)
            .and_then(|i| all.get(i))
            .copied()
            .unwrap_or_default()
    }

    pub fn navigate(&mut self, step: isize) {
        self.cursor = self
            .cursor
            .saturating_add_signed(step)
            .min(self.names.len() - 1);
    }

    pub fn toggle(&mut self) {
        if self.cursor == 0 || self.checked == [0] {
            self.checked = vec![self.cursor];
        } else if let Some(i) = self.checked.iter().position(|&n| n == self.cursor) {
            self.checked.remove(i);
            if self.checked.is_empty() {
                self.checked.push(0);
            }
        } else {
            self.checked.push(self.cursor);
            self.checked.sort_unstable();
        }
    }

    fn value(&self) -> Value {
        if let [i] = self.checked[..] {
            Value::from(self.names[i].as_str())
        } else {
            Value::Array(
                self.checked
                    .iter()
                    .map(|&i| self.names[i].as_str())
                    .collect::<Array>(),
            )
        }
    }
}

impl Editor {
    pub(super) fn effect_field(&self) -> bool {
        self.section() == "spacelock" && matches!(self.name(), "animation" | "shader")
    }

    pub(super) fn accept_effects(&mut self) -> Result<()> {
        if let Some(effects) = &self.effects
            && effects.checked != effects.original
        {
            self.apply(effects.value())?;
        }
        self.effects = None;
        Ok(())
    }
}
