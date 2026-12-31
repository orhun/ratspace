//! Component inputs form a directed acyclic graph. Mutations run on the compositor loop.
use super::{PaneId, Request, RpcError, State, Value, json};
use rustc_hash::FxHashSet;

impl State {
    /// Compute only when entering a connector or starting a wire, never per frame.
    pub(in crate::compositor::state) fn link_payload(
        &self,
        source: PaneId,
        target: PaneId,
    ) -> Option<String> {
        let mux = self.multiplexer.as_ref()?;
        let a = mux.pane(source)?;
        let b = mux.pane(target)?;
        if source == target
            || b.is_dialog()
            || !a.is_open()
            || !b.is_open()
            || self.closing_panes.contains(&source)
            || self.closing_panes.contains(&target)
        {
            return None;
        }
        if let (Some(left), Some(right)) = (a.remote(), b.remote()) {
            if left.key != right.key
                || left.dimmed()
                || right.dimmed()
                || !self
                    .api
                    .imports
                    .get(&left.key)
                    .is_some_and(|c| c.capabilities & ratspace_protocol::COMPONENTS != 0)
            {
                return None;
            }
        } else if (a.remote().is_some() && b.scope().is_none())
            || b.remote()
                .is_some_and(|r| r.component.is_none() && r.graphical)
        {
            return None;
        }
        if b.data_scope().is_none() {
            return a.can_paste().then(|| {
                match a.component_name() {
                    Some("window-capture") => "Screenshot path",
                    Some("explorer" | "watcher") => "File path",
                    Some("prompt-builder") => "Prompt",
                    Some("voice") => "Transcript",
                    Some("diff") => "Diff",
                    _ => "Command output",
                }
                .into()
            });
        }
        let terminal = a.data_scope().is_none();
        let kind = b.component_name()?;
        let implicit = match kind {
            "window-capture" => Some("Live capture"),
            "voice"
                if terminal
                    && !a.is_dialog()
                    && self.visible_app(source).is_none()
                    && !a.remote().is_some_and(|r| r.graphical) =>
            {
                Some("Read aloud")
            }
            "notifications" | "activity" => Some("Status and alerts"),
            "costs" => Some("Usage"),
            "processes" | "ports" => Some("Processes and ports"),
            "explorer" | "watcher" | "worktrees" | "diff" | "runner" if terminal => {
                Some("Working directory")
            }
            "prompt-builder"
                if terminal
                    && !a.is_dialog()
                    && self.visible_app(source).is_none()
                    && !a.remote().is_some_and(|r| r.graphical) =>
            {
                Some("Terminal output")
            }
            _ => None,
        };
        let mut names = self.api.ports.shared_names(source, target, terminal);
        if names.is_empty() {
            return implicit.map(str::to_owned).or_else(|| {
                (!crate::components::Builtin::recognizes(kind)).then(|| "Pane context".into())
            });
        }
        if kind == "window-capture" {
            names.insert(0, "Live capture");
        }
        Some(names.join(" · "))
    }

    pub(in crate::compositor::state) fn surface_title(
        surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ) -> Option<String> {
        use smithay::wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData};
        with_states(surface, |states| {
            let attrs = states
                .data_map
                .get::<XdgToplevelSurfaceData>()?
                .lock()
                .ok()?;
            attrs
                .title
                .clone()
                .filter(|t| !t.is_empty())
                .or_else(|| attrs.app_id.clone())
        })
    }

    pub(in crate::compositor::state) fn set_link(
        &mut self,
        source: PaneId,
        target: PaneId,
        connect: bool,
    ) -> Result<(), RpcError> {
        if self.update_link(source, target, connect)? {
            let summary = if connect { "Connected" } else { "Disconnected" };
            self.notify_connection(summary, source, target);
        }
        Ok(())
    }

    // A rewire changes two edges, but should only report the final connection.
    pub(in crate::compositor::state) fn update_link(
        &mut self,
        source: PaneId,
        target: PaneId,
        connect: bool,
    ) -> Result<bool, RpcError> {
        let app = self
            .visible_app(target)
            .map(|surface| self.api.app_number(surface));
        let mux = self
            .multiplexer
            .as_mut()
            .ok_or_else(|| RpcError::not_found("workspace"))?;
        let dest = mux
            .pane(target)
            .filter(|p| p.is_open() && !p.is_dialog())
            .ok_or_else(|| RpcError::not_found("component"))?;
        if self.closing_panes.contains(&source)
            || self.closing_panes.contains(&target)
            || !mux.pane(source).is_some_and(|p| p.is_open())
        {
            return Err(RpcError::not_found("source or target"));
        }
        let origin = mux.pane(source).unwrap();
        if let (Some(a), Some(b)) = (origin.remote(), dest.remote()) {
            if a.key != b.key {
                return Err(RpcError::invalid(
                    "Connect panes from the same remote workspace",
                ));
            }
            if a.dimmed()
                || b.dimmed()
                || !self
                    .api
                    .imports
                    .get(&a.key)
                    .is_some_and(|c| c.capabilities & ratspace_protocol::COMPONENTS != 0)
            {
                return Err(RpcError::invalid("Remote connection unavailable"));
            }
            if (dest.sources.contains(&source)
                || origin.destination.is_some_and(|d| d.pane == target))
                == connect
            {
                return Ok(false);
            }
            // Let the owning graph enforce cycle checks and resolve graphical
            // paste destinations. Its next metadata update carries the edge.
            a.sender.as_ref().unwrap().send(
                ratspace_protocol::Kind::Component,
                b.id,
                &ratspace_protocol::model::ComponentRequest::Link {
                    source: a.id,
                    connect,
                },
            )?;
            return Ok(true);
        }
        if origin.remote().is_some() && dest.scope().is_none() {
            return Err(RpcError::invalid(
                "Use a local component to paste into a local pane",
            ));
        }
        if dest
            .remote()
            .is_some_and(|r| r.component.is_none() && r.graphical)
        {
            return Err(RpcError::invalid(
                "Use a component on the remote host to paste into this app",
            ));
        }
        // A paste endpoint receives data only. It never becomes an input,
        // grants access to its screen, or owns the sending component.
        if dest.data_scope().is_none() {
            let sender = mux
                .pane_mut(source)
                .filter(|p| p.can_paste())
                .ok_or_else(|| RpcError::invalid("This pane has no pasteable output"))?;
            let old = sender.destination;
            let next = connect.then_some(crate::multiplexer::Destination { pane: target, app });
            if old == next || (!connect && old.is_none_or(|d| d.pane != target)) {
                return Ok(false);
            }
            sender.destination = next;
            sender.invalidate();
            if let Some(renderer) = &mut self.terminal_renderer {
                if let Some(old) = old {
                    renderer.transfers.disconnect(source, old.pane);
                }
                if connect {
                    renderer.transfers.delivery(source, target);
                }
            }
            self.queue_terminal_redraw();
            return Ok(true);
        }
        if dest.sources.contains(&source) == connect {
            return Ok(false);
        }
        if connect {
            let mut seen = FxHashSet::default();
            let mut stack = vec![source];
            while let Some(id) = stack.pop() {
                if id == target {
                    return Err(RpcError::invalid("a connection would create a cycle"));
                }
                if seen.insert(id)
                    && let Some(p) = mux.pane(id)
                {
                    stack.extend_from_slice(&p.sources);
                }
            }
        }
        let dest = mux.pane_mut(target).unwrap();
        if connect {
            dest.sources.push(source);
            if let Some(renderer) = &mut self.terminal_renderer {
                renderer.transfers.delivery(source, target);
            }
        } else {
            dest.sources.retain(|id| *id != source);
            if let Some(renderer) = &mut self.terminal_renderer {
                renderer.transfers.disconnect(source, target);
            }
        }
        dest.invalidate();
        if connect {
            self.api.ports.connect(source, target, mux);
        } else {
            self.api.ports.disconnect(source, target, mux);
        }
        self.api.links_changed(mux, &[source]);
        self.schedule_save();
        self.queue_terminal_redraw();
        Ok(true)
    }

    pub(super) fn api_links(&mut self, request: &Request) -> Result<Value, RpcError> {
        let id = PaneId::from_external(request.numeric_id("pane")?)
            .ok_or_else(|| RpcError::invalid("invalid pane id"))?;
        if matches!(
            request.method.as_str(),
            "component.connect" | "component.disconnect"
        ) {
            let source = request.params["source"]
                .as_str()
                .ok_or_else(|| RpcError::invalid("source required"))?;
            if let Some(name) = source.strip_prefix("spacebar:") {
                let connect = request.method == "component.connect";
                if self.update_widget_link(name, id, connect)? {
                    self.notify_widget(
                        if connect { "Connected" } else { "Disconnected" },
                        name,
                        id,
                    );
                }
                return Ok(json!({"connected":connect,"source":source,"id":id.external()}));
            }
            let source = source
                .strip_prefix("pane-")
                .and_then(|n| n.parse().ok())
                .and_then(PaneId::from_external)
                .or_else(|| self.pane_by_label(source))
                .ok_or_else(|| RpcError::not_found("source"))?;
            let connect = request.method == "component.connect";
            self.set_link(source, id, connect)?;
            return Ok(
                json!({"connected": connect, "source": source.external(), "id": id.external()}),
            );
        }
        let mux = self
            .multiplexer
            .as_ref()
            .ok_or_else(|| RpcError::not_found("workspace"))?;
        let pane = mux
            .pane(id)
            .filter(|p| p.component_name().is_some())
            .ok_or_else(|| RpcError::not_found("component"))?;
        match request.method.as_str() {
            "component.received" => {
                let sources = request.params["sources"]
                    .as_array()
                    .ok_or_else(|| RpcError::invalid("expected source pane IDs"))?;
                if !self.detached()
                    && let Some(renderer) = &mut self.terminal_renderer
                {
                    for &source in &pane.sources {
                        let name = source.external();
                        if sources.iter().any(|id| id == &name) {
                            renderer.transfers.delivery(source, id);
                        }
                    }
                }
                Ok(json!({}))
            }
            "component.snapshot" => {
                let mut snapshot = self.snapshot_for(
                    Some(&pane.sources),
                    pane.component_name() == Some("window-capture"),
                )?;
                if let Some(d) = pane.destination {
                    snapshot["destination"] = d.json();
                }
                if !self.detached()
                    && let Some(renderer) = &mut self.terminal_renderer
                {
                    renderer.transfers.snapshot(&pane.sources, id, &snapshot);
                }
                Ok(snapshot)
            }
            "component.inputs" => {
                let detached = self.detached();
                let mut inputs = Vec::with_capacity(pane.sources.len());
                for &source in &pane.sources {
                    let Some(p) = mux.pane(source) else { continue };
                    let cwd = p.working_directory();
                    let window = self.visible_app(source);
                    let window_title = window.and_then(Self::surface_title);
                    let title = window_title
                        .as_deref()
                        .or(p.label.as_deref())
                        .unwrap_or(p.title());
                    let state = self.api.ports.state(source);
                    // The original Explorer contract exposed the selection under data.file.
                    let mut input = json!({
                        "id": source.external(),
                        "title": title.replace(char::is_control, " "),
                        "component": p.component_name(),
                        "app": window.map(|s| format!("app-{}", self.api.app_number(s))),
                        "dialog": p.is_dialog(),
                        "cwd": cwd.as_deref().and_then(std::path::Path::to_str),
                        "data": p.output,
                    });
                    if let Some(r) = p.remote() {
                        input["remote"] = json!({
                            "target": r.key,
                            "pane": format!("pane-{}", r.id),
                            "connected": r.sender.is_some(),
                            "graphical": r.graphical,
                        });
                        input["component"] = json!(r.component);
                    }
                    if p.component_name() == Some("explorer") && p.output.is_null() {
                        input["data"] =
                            json!({"file":state["file"].as_str().filter(|s| !s.is_empty())});
                    }
                    input["state"] = state;
                    if !detached && let Some(renderer) = &mut self.terminal_renderer {
                        renderer.transfers.inputs(source, id, &input);
                    }
                    inputs.push(input);
                }
                inputs.extend(
                    pane.widget_sources
                        .iter()
                        .filter_map(|name| self.space.widgets.named(name).map(|w| w.input())),
                );
                if request.params["route"] == true {
                    return Ok(
                        json!({"inputs": inputs, "destination":pane.destination.map(|d|d.json())}),
                    );
                }
                Ok(Value::Array(inputs))
            }
            "component.voice" => {
                if pane.component_name() != Some("voice") || pane.remote().is_some() {
                    return Err(RpcError::invalid("expected a local Voice component"));
                }
                if let Some(value) = request.params.get("backend") {
                    self.voice.backend = serde_json::from_value(value.clone())
                        .map_err(|_| RpcError::invalid("expected whisper or vosk"))?;
                }
                if let Some(value) = request.params.get("device") {
                    let name = value
                        .as_str()
                        .filter(|s| s.len() <= 512 && !s.contains(char::is_control))
                        .ok_or_else(|| RpcError::invalid("expected a PipeWire input name"))?;
                    self.voice.device = name.to_owned();
                }
                Ok(json!({"backend": self.voice.backend, "device": self.voice.device}))
            }
            "component.emoji" => {
                if pane.component_name() != Some("emoji") || pane.remote().is_some() {
                    return Err(RpcError::invalid("expected an emoji picker"));
                }
                self.choose_emoji(id, pane.source(), &request.params)
            }
            "component.collapse" => {
                self.fold_component(id, true)?;
                Ok(json!({}))
            }
            "component.title" => {
                let title = request.params["title"]
                    .as_str()
                    .filter(|s| s.len() <= 1024 && !s.contains(char::is_control))
                    .ok_or_else(|| {
                        RpcError::invalid("expected a single-line title up to 1024 bytes")
                    })?;
                if let Some(pane) = self.multiplexer.as_mut().and_then(|mux| mux.pane_mut(id))
                    && pane.set_component_title(title)
                {
                    self.redraw_terminal()?;
                    self.request_redraw();
                }
                Ok(json!({"title":title}))
            }
            "component.publish" => {
                let data = request
                    .params
                    .get("data")
                    .ok_or_else(|| RpcError::invalid("missing data"))?;
                if data != &pane.output {
                    if data.to_string().len() > 8192 {
                        return Err(RpcError::invalid("published data exceeds 8 KiB"));
                    }
                    if let Some(mux) = self.multiplexer.as_mut() {
                        mux.publish(id, data.clone());
                    }
                }
                Ok(json!({"published": true}))
            }
            _ => unreachable!("checked component method"),
        }
    }
}
