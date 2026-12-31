//! Compact summaries from the existing event payload. Hovering never queries a host.
use super::{Value, list};
use crate::preview::Preview;
use std::collections::HashMap;
use unicode_width::UnicodeWidthChar;

fn line(text: &str) -> String {
    let mut width = 0;
    let mut result = String::new();
    for c in text.chars().take(128).filter(|c| !c.is_control()) {
        width += c.width().unwrap_or_default();
        if width > 29 {
            result.push('…');
            break;
        }
        result.push(c);
    }
    result
}

pub(super) fn apps(snapshot: &Value) -> HashMap<&str, &str> {
    list(&snapshot["apps"])
        .iter()
        .filter(|a| a["frontmost"] == true && a["hidden_by_terminal"] != true)
        .filter_map(|a| {
            Some((
                a["pane"].as_str()?,
                a["app_id"].as_str().or_else(|| a["title"].as_str())?,
            ))
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Overview {
    rows: Vec<String>,
    total: usize,
}

impl Overview {
    pub fn push(&mut self, label: &str) {
        self.total += 1;
        if self.rows.len() < 6 {
            self.rows.push(line(label));
        }
    }

    pub fn pane(&mut self, pane: &Value, app: Option<&str>) {
        let label = [
            app,
            pane["label"].as_str(),
            super::pane_title(pane),
            pane["component"].as_str(),
        ]
        .into_iter()
        .flatten()
        .find(|s| !s.trim().is_empty())
        .unwrap_or("Shell");
        if label == "~" || label.starts_with("~/") || label.starts_with('/') {
            self.push(&format!("Shell · {label}"));
        } else {
            self.push(label);
        }
    }

    pub fn preview(mut self, title: &str) -> Preview {
        if self.total > self.rows.len() {
            self.rows
                .push(format!("+ {} more", self.total - self.rows.len()));
        } else if self.rows.is_empty() {
            self.rows.push("No panes".into());
        }
        Preview::List(line(title), self.rows)
    }
}
