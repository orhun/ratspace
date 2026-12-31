//! Connecting a widget seeds the editor. Only a change signal can start a job.
use super::{BLUE, GREEN, MUTED, TEXT};
use ratspace_component::prelude::*;
use serde_json::Value;
use std::process::Command;

pub(super) const SPACEBAR: Port<Value> = Port::state("spacebar");

// A widget can supply data, never arbitrary environment variable names.
const FIELDS: &[(&str, &str)] = &[
    ("percent", "RATSPACE_PERCENT"),
    ("muted", "RATSPACE_MUTED"),
    ("status", "RATSPACE_STATUS"),
    ("used_gib", "RATSPACE_USED_GIB"),
    ("interface", "RATSPACE_INTERFACE"),
    ("address", "RATSPACE_ADDRESS"),
    ("blocked", "RATSPACE_BLOCKED"),
    ("celsius", "RATSPACE_CELSIUS"),
    ("target", "RATSPACE_TARGET"),
    ("connected", "RATSPACE_CONNECTED"),
];

#[derive(Clone, Default)]
pub(super) struct Variables(Vec<(&'static str, String)>);

impl Variables {
    fn from_message(message: &PortMessage) -> Self {
        let data = &message.data;
        let mut entries = Vec::new();
        if message.source.starts_with("spacebar:") {
            let value = &data["value"];
            for &(field, name) in FIELDS {
                let text = match &value[field] {
                    Value::String(s) => s.clone(),
                    v @ (Value::Bool(_) | Value::Number(_)) => v.to_string(),
                    _ => continue,
                };
                entries.push((name, text));
            }
            if let Some(text) = data["text"].as_str() {
                entries.push(("RATSPACE_TEXT", text.to_owned()));
            }
            if let Some(widget) = data["widget"].as_str() {
                entries.push(("RATSPACE_WIDGET", widget.to_owned()));
            }
            entries.push(("RATSPACE_VALUE", value.to_string()));
            entries.push(("RATSPACE_EVENT", "spacebar".into()));
        } else {
            entries.push(("RATSPACE_EVENT", message.port.name.clone()));
            entries.push(("RATSPACE_SOURCE", message.source.clone()));
            if !data.is_null() {
                entries.push(("RATSPACE_VALUE", data.to_string()));
            }
        }
        Self(entries)
    }

    pub fn apply(&self, shell: &mut Command) {
        for name in FIELDS.iter().map(|(_, name)| *name).chain([
            "RATSPACE_TEXT",
            "RATSPACE_WIDGET",
            "RATSPACE_VALUE",
            "RATSPACE_EVENT",
            "RATSPACE_SOURCE",
        ]) {
            shell.env_remove(name);
        }
        for (name, value) in &self.0 {
            shell.env(name, value);
        }
    }
}

#[derive(Default)]
pub(super) struct Inputs {
    // Enter and timers use the latest source. Queued jobs keep their own snapshot.
    samples: Vec<(String, Variables)>,
    links: Vec<(Rect, &'static str)>,
}

impl Inputs {
    pub fn current(&self) -> Variables {
        self.samples
            .last()
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }

    pub fn disconnect(&mut self, source: &str) {
        self.samples.retain(|(id, _)| id != source);
    }

    pub fn update(&mut self, message: &PortMessage) {
        self.disconnect(&message.source);
        self.samples
            .push((message.source.clone(), Variables::from_message(message)));
    }

    pub fn hit(&self, x: u16, y: u16) -> Option<&'static str> {
        self.links
            .iter()
            .find(|(rect, _)| rect.contains((x, y).into()))
            .map(|(_, name)| *name)
    }

    pub fn draw(&mut self, buf: &mut Buffer, area: Rect) -> u16 {
        self.links.clear();
        let Some((_, vars)) = self.samples.last() else {
            return 0;
        };
        if area.is_empty() {
            return 0;
        }
        let entries = &vars.0;
        let header = usize::from(usize::from(area.height) > entries.len());
        if header != 0 {
            Line::from(vec![
                " Inputs".fg(BLUE).bold(),
                "   click to insert".fg(MUTED),
            ])
            .render(Rect { height: 1, ..area }, buf);
        }
        for (row, &(name, ref value)) in area.rows().skip(header).zip(entries) {
            let label = format!(" ${name}");
            let value = value.replace(char::is_control, " ");
            let [key, data] =
                Layout::horizontal([Constraint::Length(20), Constraint::Fill(1)]).areas(row);
            Line::from(label).fg(GREEN).render(key, buf);
            Line::from(value).fg(TEXT).render(data, buf);
            self.links.push((row, name));
        }
        (header + self.links.len()) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_is_available_on_connect_and_queued_runs_keep_their_sample() {
        let mut inputs = Inputs::default();
        let sample = |percent: u64| PortMessage {
            port: SPACEBAR.spec(),
            source: "spacebar:volume".into(),
            sequence: 1,
            data: serde_json::json!({
                "widget": "volume",
                "text": format!("♪ {percent}%"),
                "value": {"percent": percent, "muted": false}
            }),
        };
        let output = |vars: Variables| {
            let mut shell = Command::new("/bin/sh");
            shell.env("RATSPACE_PERCENT", "inherited");
            vars.apply(&mut shell);
            shell
                .arg("-c")
                .arg(r#"printf '%s' "$RATSPACE_PERCENT""#)
                .output()
                .unwrap()
                .stdout
        };
        inputs.update(&sample(37));
        let area = Rect::new(0, 0, 61, 8);
        let mut buf = Buffer::empty(area);
        inputs.draw(&mut buf, area);
        assert_eq!(inputs.hit(1, 1), Some("RATSPACE_PERCENT"));
        assert_eq!(buf[(20, 1)].symbol(), "3");
        assert_eq!(inputs.hit(1, 2), Some("RATSPACE_MUTED"));
        let queued = inputs.current();
        inputs.update(&sample(41));
        assert_eq!(output(queued), b"37");
        assert_eq!(output(inputs.current()), b"41");
        inputs.disconnect("spacebar:volume");
        assert!(output(inputs.current()).is_empty());
        assert_eq!(inputs.draw(&mut buf, area), 0);
        assert_eq!(inputs.hit(1, 1), None);
    }
}
