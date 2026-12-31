//! Only forward declared ports. Re-key the sender at this boundary, and never
//! feed a mirror's output back into another mirror automatically.
use super::{Message, PaneId, Ports, Receipt, State, router::Router, validate};
use crate::{api::server::stream::Sample, multiplexer::Multiplexer};
use ratspace_component::ports::{Kind, PortSpec, Update};
use std::sync::{Arc, mpsc::SyncSender};

pub(in crate::compositor::state::api) struct PortWriter {
    tx: SyncSender<Sample>,
    pending: crate::multiplexer::delivery::Backlog,
}

impl PortWriter {
    pub fn new(tx: SyncSender<Sample>) -> Self {
        Self {
            tx,
            pending: Default::default(),
        }
    }

    fn send(&self, id: u64, item: &Update) -> bool {
        let Update::Data(m) = item else {
            unreachable!()
        };
        self.tx.try_send(Sample::Port(id, m.clone())).is_ok()
    }

    pub fn deliver(&self, id: u64, m: Arc<Message>) -> bool {
        self.pending
            .send(id, Update::Data(m), |id, item| self.send(id, item))
    }

    pub fn flush(&self) -> bool {
        self.pending.flush(|id, item| self.send(id, item))
    }

    pub fn forget(&self, id: u64, name: &str) {
        self.pending.forget(id, name);
    }
}

impl Router {
    pub(in crate::compositor::state::api) fn project_ports(
        &mut self,
        id: PaneId,
        spec: &str,
        mux: &Multiplexer,
    ) {
        let Ok(ports) = serde_json::from_str::<Ports>(spec) else {
            return;
        };
        if ports.outputs.len() > 40 || validate::ports(&ports.inputs, true).is_err() {
            return;
        }
        // A picker can become a different component without changing pane ID.
        if self
            .outputs
            .get(&id)
            .is_some_and(|outputs| outputs.values().any(|o| !ports.outputs.contains(&o.spec)))
            || self
                .inputs
                .get(&id)
                .is_some_and(|inputs| inputs != &ports.inputs)
        {
            self.forget(id, mux);
        }
        self.inputs.insert(id, ports.inputs);
        for p in ports.outputs {
            if validate::spec(&p, true).is_err()
                || self
                    .outputs
                    .get(&id)
                    .is_some_and(|o| o.contains_key(&p.name))
            {
                continue;
            }
            self.declare(id, p, mux);
        }
        if let Some(pane) = mux.pane(id) {
            for source in &pane.sources {
                if mux.pane(*source).is_some_and(|p| p.remote().is_none()) {
                    self.connect(*source, id, mux);
                }
            }
        }
    }

    pub(in crate::compositor::state::api) fn subscriptions(&self, id: PaneId) -> Vec<String> {
        self.outputs
            .get(&id)
            .into_iter()
            .flat_map(|o| o.values())
            .filter(|out| out.spec.kind == Kind::State || out.interested())
            .map(|out| out.spec.name.clone())
            .collect()
    }

    pub(in crate::compositor::state::api) fn watch_remote(
        &mut self,
        peer: u64,
        id: PaneId,
        names: Vec<String>,
        tx: &std::rc::Rc<PortWriter>,
        mux: &Multiplexer,
    ) {
        if names.len() > 40 || !mux.pane(id).is_some_and(|p| p.remote().is_none()) {
            return;
        }
        if names.iter().any(|n| n == "terminal.output")
            && mux.pane(id).is_some_and(|p| p.terminal().is_some())
        {
            self.terminal(id);
        }
        for port in &super::PROGRAM_PORTS {
            if names.iter().any(|n| n == port.name()) {
                self.ensure_program(id, port, mux);
            }
        }
        if let Some(outputs) = self.outputs.get_mut(&id) {
            for out in outputs.values_mut() {
                if names.contains(&out.spec.name) {
                    if out.peers.insert(peer, tx.clone()).is_none()
                        && let Some(data) = &out.latest
                    {
                        tx.deliver(id.number(), data.clone());
                    }
                } else if out.peers.remove(&peer).is_some() {
                    tx.forget(id.number(), &out.spec.name);
                }
            }
        }
    }

    pub(in crate::compositor::state::api) fn remove_peer(&mut self, peer: u64) {
        for out in self.outputs.values_mut().flat_map(|o| o.values_mut()) {
            out.peers.remove(&peer);
        }
    }

    pub(in crate::compositor::state::api) fn deliver_remote(
        &self,
        peer: u64,
        id: PaneId,
        update: Update,
        mux: &Multiplexer,
    ) {
        let Some(p) = mux.pane(id).filter(|p| p.remote().is_none()) else {
            return;
        };
        let source = |s: &str| {
            format!(
                "peer-{peer}-{}",
                s.chars()
                    .filter(char::is_ascii_alphanumeric)
                    .take(32)
                    .collect::<String>()
            )
        };
        let update = match update {
            Update::Data(mut msg) => {
                if !self
                    .inputs
                    .get(&id)
                    .is_some_and(|ports| ports.contains(&msg.port))
                    || !valid(&msg.port, &msg.data)
                {
                    return;
                }
                let Some(m) = Arc::get_mut(&mut msg) else {
                    return;
                };
                m.source = source(&m.source);
                Update::Data(msg)
            }
            Update::Disconnected(id) => Update::Disconnected(source(&id)),
        };
        p.deliver(update);
    }
}

fn valid(port: &PortSpec, data: &serde_json::Value) -> bool {
    // A full PTY read is 8 KiB *before* base64 encoding. Avoid the JSON
    // round trip and the smaller ordinary component limit for this port.
    if port.name == "terminal.output" {
        return *port == ratspace_component::ports::TERMINAL_OUTPUT.spec()
            && data
                .as_str()
                .is_some_and(|s| s.len() <= 8192_usize.div_ceil(3) * 4);
    }
    validate::samples(port, data.clone(), false).is_ok()
}

impl State {
    pub(in crate::compositor::state::api) fn imported_output(&mut self, id: PaneId, msg: Message) {
        let Some(mux) = &self.multiplexer else { return };
        let Some(out) = self
            .api
            .ports
            .outputs
            .get_mut(&id)
            .and_then(|o| o.get_mut(&msg.port.name))
        else {
            return;
        };
        if out.spec != msg.port || !valid(&msg.port, &msg.data) {
            return;
        }
        let renderer = self
            .terminal_renderer
            .as_mut()
            .filter(|_| self.space.visible)
            .map(|r| &mut r.transfers);
        let notice = out.notice(id, &msg.data, mux);
        out.track_sequence(msg.sequence);
        out.emit(id, msg.data, mux, renderer, &mut Receipt::default());
        if let Some(mut notice) = notice
            && let Some(remote) = mux.pane(id).and_then(|pane| pane.remote())
        {
            // If the host already has this link, its inbox mirrors the alert.
            // Check the whole graph, even when only the source was imported.
            if self.api.imports.get(&remote.key).is_some_and(|link| {
                link.latest.panes.iter().any(|target| {
                    matches!(
                        target.component.as_deref(),
                        Some("notifications" | "activity")
                    ) && target.sources.contains(&remote.id)
                })
            }) {
                return;
            }
            if let Some((_, session)) = remote.key.split_once(':') {
                notice.app = format!("{} · {}:{session}", notice.app, remote.display_name());
            }
            self.pane_alerts(id, [notice]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    #[test]
    fn full_size_pty_reads_fit_after_encoding() {
        let port = ratspace_component::ports::TERMINAL_OUTPUT.spec();
        let data = serde_json::Value::String(STANDARD.encode([0xff; 8192]));
        assert!(valid(&port, &data));
        assert!(!valid(&port, &serde_json::Value::String("x".repeat(16384))));
        assert!(!valid(&port, &serde_json::Value::Null));
    }
}
