//! Launch and reload native components through the owner-only workspace socket.
use super::super::panes::Split;
use super::{PaneId, Request, RpcError, State};
use crate::{compositor::input::PopupSize, multiplexer::Pane};
use anyhow::{Context, Result};
use ratatui::buffer::{Buffer, CellWidth};
use serde_json::{Value, json};

fn executable(request: &Request) -> Result<&str, RpcError> {
    let name = request.params["component"]
        .as_str()
        .ok_or_else(|| RpcError::invalid("component is required"))?;
    if crate::components::Builtin::recognizes(name) {
        return Ok(name);
    }
    if crate::config::registered_id(name).is_none() {
        crate::components::check_executable(name)?;
    }
    Ok(name)
}

// Inspect only component cells and keep potentially large text out of workspace events.
pub(super) fn rendered_text(frame: &Buffer) -> String {
    let mut text = String::new();
    for row in frame.content.chunks_exact(usize::from(frame.area.width)) {
        let mut x = 0;
        while x < row.len() {
            let cell = &row[x];
            if text.len() + cell.symbol().len() > 64 * 1024 {
                text.push('…');
                return text;
            }
            text.push_str(cell.symbol());
            x += usize::from(cell.cell_width().max(1));
        }
        text.truncate(text.trim_end_matches(' ').len());
        text.push('\n');
    }
    text.truncate(text.trim_end_matches('\n').len());
    text
}

pub(super) fn popup_requested(request: &Request) -> Result<Option<bool>, RpcError> {
    request
        .params
        .get("popup")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| RpcError::invalid("popup must be a boolean"))
        })
        .transpose()
}

impl State {
    pub(super) fn place_component(
        &mut self,
        id: PaneId,
        source: Option<PaneId>,
        popup: bool,
    ) -> Result<()> {
        let size = popup.then(|| {
            let cells = PopupSize::DEFAULT.cells(self.popup_grid(), false);
            let name = self
                .multiplexer
                .as_ref()
                .and_then(|m| m.pane(id))
                .and_then(Pane::component_name);
            name.map_or(cells, |name| {
                super::super::space::sizing::popup(name, cells)
            })
        });
        self.begin_pane_animation();
        let mux = self
            .multiplexer
            .as_mut()
            .context("multiplexer unavailable")?;
        mux.set_component_popup(id, size, source);
        self.finish_pane_animation();
        if self.space.visible {
            self.cancel_space_camera();
            self.space.pending_split = Some((source.unwrap_or(id), id));
            self.sync_space_layout();
            self.update_space_placements(true)?;
        } else {
            self.resize_terminal()?;
        }
        self.request_redraw();
        Ok(())
    }

    // A summary refers to a live instance, including its inputs and unsaved state.
    // Reopening by name would restart it and could select a different machine.
    pub(super) fn api_component_popup(&mut self, request: &Request) -> Result<Value, RpcError> {
        let id = PaneId::from_external(request.numeric_id("pane")?)
            .ok_or_else(|| RpcError::invalid("invalid pane id"))?;
        let pane = self
            .multiplexer
            .as_ref()
            .and_then(|mux| mux.pane(id))
            .filter(|p| {
                p.is_open() && p.data_scope().is_some() && !p.remote().is_some_and(|r| r.dimmed())
            })
            .ok_or_else(|| RpcError::not_found("component"))?;
        let source = pane.source();
        self.api_focus_target(id, None)?;
        self.fold_component(id, false)?;
        self.place_component(id, source, true)?;
        Ok(json!({"id": id.external(), "popup": true}))
    }

    pub(super) fn api_get_component(&self, request: &Request) -> Result<Value, RpcError> {
        let id = PaneId::from_external(request.numeric_id("pane")?)
            .ok_or_else(|| RpcError::invalid("invalid pane id"))?;
        let pane = self
            .multiplexer
            .as_ref()
            .and_then(|mux| mux.pane(id))
            .ok_or_else(|| RpcError::not_found("pane"))?;
        let name = pane
            .component_name()
            .ok_or_else(|| RpcError::invalid("pane is not a component"))?;
        let frame = pane.component_frame();
        let (cols, rows) = pane.size();
        let mut result = json!({
            "id": id.external(), "component": name, "pid": pane.process_id(),
            "scope": pane.data_scope(), "source_panes":pane.sources.iter().map(|id|id.external()).collect::<Vec<_>>(), "source_pane": pane.source().map(PaneId::external), "ready": frame.is_some(),
            "cols":cols, "rows":rows
        });
        if let Some(compact) = pane.compact() {
            result["compact"] = json!(compact);
        }
        if request.params["text"] == true {
            result["text"] = json!(frame.map(rendered_text));
        }
        Ok(result)
    }

    pub(super) fn api_open_component(&mut self, request: &Request) -> Result<Value, RpcError> {
        let name = executable(request)?;
        let scope = request
            .params
            .get("scope")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| RpcError::invalid("scope must be pane or workspace"))?
            .unwrap_or_default();
        let file = match request.params.get("file") {
            None => None,
            Some(Value::String(path))
                if name == "explorer"
                    && std::path::Path::new(path).is_absolute()
                    && !path.contains('\0') =>
            {
                Some(path.as_str())
            }
            _ => {
                return Err(RpcError::invalid(
                    "file requires explorer and an absolute path",
                ));
            }
        };
        let launch = crate::components::Launch {
            name,
            scope,
            file,
            position: None,
            confirm: false,
        };
        let target = match request.selector()? {
            Some(_) => PaneId::from_external(request.numeric_id("pane")?)
                .ok_or_else(|| RpcError::invalid("invalid pane id"))?,
            None => self
                .multiplexer
                .as_ref()
                .context("multiplexer unavailable")?
                .active_pane_id(),
        };
        let standalone = match request.params.get("standalone") {
            None => false,
            Some(Value::Bool(value)) => *value,
            _ => return Err(RpcError::invalid("standalone must be a boolean")),
        };
        self.open_component(launch, target, popup_requested(request)?, standalone)
    }

    pub(in crate::compositor::state) fn split_component(
        &mut self,
        launch: crate::components::Launch<'_>,
        popup: Option<PopupSize>,
        widget: Option<&str>,
    ) -> Result<PaneId, RpcError> {
        let id = self
            .multiplexer
            .as_ref()
            .context("multiplexer unavailable")?
            .next_pane_id();
        self.split_active_pane(
            Split::Component {
                launch,
                popup,
                widget,
            },
            None,
        )?;
        if self
            .multiplexer
            .as_ref()
            .is_none_or(|m| m.active_pane_id() != id)
        {
            return Err(RpcError::new(-32000, "pane is too small to split"));
        }
        if self.space.visible {
            self.sync_space_layout();
            self.update_space_placements(true)?;
            let target = super::Target::Terminal(id);
            self.space.selected = Some(target.clone());
            self.space_focus(Some(target));
            self.request_redraw();
        }
        Ok(id)
    }

    pub(in crate::compositor::state) fn open_component_for_pane(
        &mut self,
        launch: crate::components::Launch<'_>,
        target: PaneId,
        popup: Option<bool>,
    ) -> Result<Value, RpcError> {
        self.open_component(launch, target, popup, false)
    }

    fn open_component(
        &mut self,
        launch: crate::components::Launch<'_>,
        target: PaneId,
        popup: Option<bool>,
        standalone: bool,
    ) -> Result<Value, RpcError> {
        let name = launch.name;
        let mux = self
            .multiplexer
            .as_ref()
            .context("multiplexer unavailable")?;
        let active = mux.active_pane_id();
        let target_pane = mux
            .pane(target)
            .ok_or_else(|| RpcError::not_found("pane"))?;
        if !target_pane.is_open() || self.closing_panes.contains(&target) {
            return Err(RpcError::new(-32000, "pane is closing"));
        }
        if standalone
            && (target_pane.remote().is_some() || target_pane.component_name() != Some("picker"))
        {
            return Err(RpcError::invalid(
                "standalone requires a local component picker",
            ));
        }

        // Re-running a project from its launching shell or the component itself
        // replaces just the child, keeping the pane ID, layout and Space position.
        let existing = if target_pane.remote().is_none()
            && (target_pane.component_name() == Some(name)
                || target_pane.component_name() == Some("picker"))
        {
            Some(target)
        } else {
            mux.panes().find_map(|(id, pane)| {
                (pane.remote().is_none()
                    && pane.component_name() == Some(name)
                    && pane.sources.contains(&target)
                    && mux.tab_for_pane(id) == mux.tab_for_pane(target))
                .then_some(id)
            })
        };
        let id = if let Some(id) = existing {
            if self.closing_panes.contains(&id) {
                return Err(RpcError::new(-32000, "component is closing"));
            }
            let pane = mux.pane(id).context("component unavailable")?;
            // Keep the original split anchor independent of the new component's inputs.
            let anchor = pane.source();
            let source = anchor.filter(|_| !standalone);
            let from_picker = pane.component_name() == Some("picker") && name != "picker";
            let cwd = launch.directory(if standalone {
                dirs::home_dir()
            } else {
                source
                    .and_then(|id| mux.pane(id))
                    .and_then(Pane::working_directory)
                    .or_else(|| pane.working_directory())
            })?;
            let mut next = Pane::component(launch, &cwd, &self.host, id, source)?;
            // The confirmation pane for a restored external component holds its
            // settings until the user approves the actual executable.
            if pane.component_name() == Some(name)
                && let Some(config) = pane.component_config()
            {
                next.restore_component_config(config.clone())?;
            }
            if !standalone {
                next.sources.clone_from(&pane.sources);
                next.widget_sources.clone_from(&pane.widget_sources);
            }
            next.font_scale = pane.font_scale;
            let (cols, rows) = pane.size();
            next.resize(cols, rows)?;
            self.space.collapsed.remove(&id);
            self.forget_ports(id);
            let current = self
                .multiplexer
                .as_mut()
                .and_then(|mux| mux.pane_mut(id))
                .context("component unavailable")?;
            self.pty_reapers
                .extend(std::mem::replace(current, next).close());
            if let Some(renderer) = &mut self.terminal_renderer {
                renderer.transfers.forget(id);
            }
            self.api
                .record(source.unwrap_or(id), "Component opened", name);
            self.shell_key_repeat = None;
            let visible = self.space.visible && self.space_pane_in_view(id);
            self.api_focus_target(id, None)?;
            if from_picker || popup.is_some() {
                self.place_component(id, anchor, popup.unwrap_or(false))?;
            }
            if visible && !from_picker && popup.is_none() {
                self.cancel_space_camera();
            }
            id
        } else {
            if active != target {
                let window = self
                    .window_panes
                    .iter()
                    .rev()
                    .find(|(_, owner)| {
                        *owner == target && !self.terminal_visible_panes.contains(owner)
                    })
                    .map(|(surface, _)| surface.clone());
                self.api_focus_target(target, window)?;
            }
            let popup = popup
                .unwrap_or(matches!(name, "picker" | "emoji"))
                .then_some(PopupSize::DEFAULT);
            self.split_component(launch, popup, None)?
        };
        let pane = self
            .multiplexer
            .as_ref()
            .and_then(|mux| mux.pane(id))
            .context("component unavailable")?;
        if existing.is_some() {
            crate::components::remember(name);
        }
        Ok(json!({
            "id": id.external(), "component": name, "pid": pane.process_id(),
            "scope": pane.data_scope(), "source_panes":pane.sources.iter().map(|id|id.external()).collect::<Vec<_>>(), "source_pane": pane.source().map(PaneId::external), "reloaded": existing.is_some()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{layout::Rect, style::Color};

    #[test]
    fn text_keeps_indentation_and_skips_wide_continuations() {
        let mut frame = Buffer::empty(Rect::new(0, 0, 16, 5));
        frame.set_string(0, 0, "界b", Color::Red);
        frame.set_string(3, 2, "hi", Color::Blue);
        assert_eq!(rendered_text(&frame), "界b\n\n   hi");
    }

    #[test]
    fn launch_requires_builtin_or_absolute_executable() {
        for name in ["git", "./tool", "/tmp", "/missing\nname"] {
            let request = Request {
                jsonrpc: "2.0".into(),
                id: json!(1),
                method: "component.open".into(),
                params: json!({"component": name}),
            };
            assert!(executable(&request).is_err());
        }
    }
}
