//! A temporary session switcher. The viewer stays in the same window or VT.
use crate::session::{
    Info, Name,
    picker::{Action, Entry, Mode, Picker, entries},
};
use ratspace_component::prelude::*;
use serde_json::json;

fn sessions() -> anyhow::Result<Vec<Entry>> {
    let names = workspace::call("session.saved", &json!({}))?;
    let live = workspace::call("session.list", &json!({}))?;
    Ok(entries(
        serde_json::from_value(live)?,
        serde_json::from_value(names)?,
    ))
}

pub(super) fn run() -> anyhow::Result<()> {
    let current: Info = serde_json::from_value(workspace::call("session.get", &json!({}))?)?;
    let picker = Picker::load(Mode::Switch, Some(current.name), sessions()?)?;
    ratspace_component::run(picker)?;
    Ok(())
}

fn switch(name: Option<Name>, start: Option<&str>) -> std::io::Result<()> {
    let params = name.map_or_else(|| json!({}), |name| json!({"name": name}));
    let target = match start {
        Some(method) => workspace::call(method, &params)?,
        None => params,
    };
    workspace::call("session.switch", &json!({"name":target["name"]}))?;
    Ok(())
}

impl Component for Picker {
    fn render(&mut self, buf: &mut Buffer) {
        self.draw(buf);
    }

    fn event(&mut self, event: Event) -> bool {
        let collapse =
            matches!(&event,Event::Key(k) if k.code==KeyCode::Char('c') && k.modifiers.is_empty());
        let result = match Picker::event(self, event) {
            Action::Ignore if collapse => {
                super::collapse();
                return false;
            }
            Action::Open(name) => switch(Some(name), None),
            Action::Create(name) => switch(name, Some("session.create")),
            Action::Restore(name) => switch(Some(name), Some("session.open")),
            Action::Cancel => std::process::exit(0),
            Action::Redraw => return true,
            Action::Ignore => return false,
        };
        match result {
            Ok(()) => std::process::exit(0),
            Err(error) => self.message = Some(error.to_string()),
        }
        true
    }

    fn tick(&mut self) -> bool {
        self.animate();
        match sessions() {
            Ok(sessions) => self.refresh(sessions) || self.interval().is_some(),
            Err(error) => {
                self.message = Some(error.to_string());
                true
            }
        }
    }
}
