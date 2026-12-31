//! Shared conventions for automation components.
use ratspace_component::prelude::*;
use serde_json::json;
use std::path::PathBuf;

// Only the arrival crosses the wire. Message contents never become command input.
pub(super) const NOTIFICATION: Port<()> = Port::signal("notification");
pub(super) const CHANGED: Port<serde_json::Value> = Port::signal("changed");
pub(super) const ROOT: Port<String> = Port::state("root");
pub(super) const ERRORS: Port<String> = Port::state("errors");
pub(super) const LATEST: Port<String> = Port::state("latest");
pub(super) const EXIT: Port<i64> = Port::signal("exit");

pub(super) fn project_inputs() -> Ports {
    Ports::new()
        .input(ROOT)
        .input(CHANGED)
        .input(EXIT)
        .input(super::REFRESH)
}

pub(super) fn project_update(msg: &PortMessage) -> bool {
    [
        ROOT.name(),
        CHANGED.name(),
        EXIT.name(),
        super::REFRESH.name(),
    ]
    .contains(&msg.port.name.as_str())
}

// A remote path must never be treated as a project on this machine.
fn published_root(input: &workspace::Input) -> Option<PathBuf> {
    if input.remote.is_some() || !matches!(input.component.as_deref(), Some("watcher" | "runner")) {
        return None;
    }
    let path = PathBuf::from(input.state.get(ROOT.name())?.as_str()?);
    path.is_absolute().then_some(path)
}

pub(super) fn project_directory(input: workspace::Input) -> Option<PathBuf> {
    published_root(&input).or(input.cwd)
}

pub(super) fn directory() -> Option<PathBuf> {
    let inputs = workspace::inputs().ok()?;
    inputs
        .iter()
        .find_map(published_root)
        .or_else(|| inputs.into_iter().find_map(|i| i.cwd))
}

pub(super) fn status(app: &str, state: &str, message: &str) {
    if let Ok(id) = std::env::var("RATSPACE_PANE") {
        let message = message.replace(char::is_control, " ");
        let _ = workspace::call(
            "pane.status",
            &json!({"id":id,"status":{
            "app":app,"state":state,"message":&message[..message.floor_char_boundary(2048)]}}),
        );
    }
}

// Allow for JSON escaping in the 8 KiB per-port payload.
pub(super) fn tail(text: &str) -> String {
    let start = text.ceil_char_boundary(text.len().saturating_sub(4000));
    text[start..]
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}
