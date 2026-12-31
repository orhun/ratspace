//! Report semantic values and the actual hit regions of the integrated panel.
//! Hidden widgets still emit values. Truncation and animation never change them.
use super::{Action, Item, Model, Settings, draw::Painter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Widget {
    pub name: String,
    pub text: String,
    pub value: Value,
    pub owner: Option<String>,
    /// Logical pixel bounds, excluding inter-widget spacing.
    pub range: Option<[u32; 2]>,
}

impl Item {
    pub(super) fn value(mut self, data: Value) -> Self {
        self.value = data;
        self
    }

    pub(super) fn identify(&mut self, module: &str, index: usize) {
        self.key = match (module, &self.action) {
            ("tabs" | "live", Action::Api(_, args)) => {
                format!("{module}.{}", args["id"].as_str().unwrap_or_default())
            }
            ("remotes", _) => format!(
                "remotes.{}",
                self.value["target"].as_str().unwrap_or_default()
            ),
            ("i3status", _) => format!("{module}.{index}"),
            (_, Action::Api("component.popup", args)) if index > 0 => {
                format!("{module}.{}", args["id"].as_str().unwrap_or_default())
            }
            _ => module.into(),
        };
    }

    fn output(&self) -> Widget {
        let text = self.text.trim().to_owned();
        let value = if self.value.is_null() {
            if self.key.starts_with("tabs.") {
                json!({"tab":text.trim_end_matches(['!','✓']),"selected":self.selected})
            } else if let Some(percent) = self.progress {
                json!({"text":text,"progress":percent})
            } else {
                Value::String(text.clone())
            }
        } else {
            self.value.clone()
        };
        Widget {
            name: self.key.clone(),
            owner: match &self.action {
                Action::Api("component.popup" | "pane.focus", params) => {
                    params["id"].as_str().map(str::to_owned)
                }
                _ => None,
            },
            text,
            value,
            range: None,
        }
    }
}

impl Model {
    pub(super) fn outputs(&self, settings: &Settings, painter: Option<&Painter>) -> Vec<Widget> {
        let mut items = Vec::new();
        for module in settings.modules() {
            if let Some(group) = self
                .workspace
                .modules
                .get(module)
                .or_else(|| self.modules.get(module))
            {
                for item in group {
                    if !item.key.is_empty() && !item.text.is_empty() {
                        items.push(item.output());
                    }
                }
            }
        }
        items.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        items.dedup_by(|a, b| a.name == b.name);
        if let Some(painter) = painter {
            painter.place_outputs(&mut items);
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tone, Update};
    #[test]
    fn hidden_items_keep_their_full_values_and_stable_names() {
        let settings = Settings::default();
        let mut model = Model::default();
        let battery = Item::new("   43% 1h20", Tone::Normal)
            .value(json!({"percent":43,"status":"Discharging"}));
        model.update(Update::Module("battery".into(), Some(battery)), &settings);
        let outputs = model.outputs(&settings, None);
        let out = outputs.iter().find(|o| o.name == "battery").unwrap();
        assert_eq!(out.text, "43% 1h20");
        assert_eq!(out.value["percent"], 43);
        assert!(out.range.is_none());
        let mut tab =
            Item::new("1", Tone::Normal).click(Action::Api("tab.focus", json!({"id":"tab-7"})));
        tab.identify("tabs", 0);
        assert_eq!(tab.output().name, "tabs.tab-7");
    }
}
