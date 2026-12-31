//! A full attachment controls its server. Imported panes keep local layout controls.
use super::{Follow, Kind, Pane, PaneId, State};

impl State {
    pub(in crate::compositor::state) fn reconnect_focused_remote(&mut self) {
        let focused = self
            .focused_pane_id()
            .and_then(|id| self.multiplexer.as_ref()?.pane(id)?.remote());
        let link = if let Some(pane) = focused {
            self.api.imports.get_mut(&pane.key)
        } else {
            // A full remote desktop can have an empty tab or show the splash.
            self.api.imports.values_mut().find(|c| c.desktop)
        };
        let Some(link) = link else {
            self.notify(
                Kind::Message,
                "Reconnect",
                "Focus a remote pane first",
                None,
            );
            return;
        };
        let offline = link.sender.is_none();
        let result = link.refresh();
        if let Err(error) = result {
            self.notify(Kind::Warning, "Remote workspace", error.to_string(), None);
        } else if offline {
            let name = link.latest.host.clone();
            self.notify(Kind::Message, "Retrying connection", name, None);
        }
    }

    pub(in crate::compositor::state) fn remote_space_terminal(
        &mut self,
        nearest: Option<PaneId>,
        x: f64,
        y: f64,
    ) -> bool {
        let Some(link) = self.api.imports.values_mut().find(|c| c.desktop) else {
            return false;
        };
        let Some(mux) = &self.multiplexer else {
            return false;
        };
        let source = if mux.active_tab_empty() {
            None
        } else {
            nearest
                .and_then(|id| mux.pane(id)?.remote())
                .or_else(|| mux.active_pane()?.remote())
                .filter(|r| r.generation == link.generation)
                .map(|r| r.id)
        };
        match link.desktop_action(source, mux.active_tab_number(), "split-home") {
            Ok(()) => link.follow_new = Some(Follow::Place(x, y)),
            Err(e) => self.notify(Kind::Warning, "Remote workspace", e.to_string(), None),
        }
        true
    }

    pub(in crate::compositor::state) fn remote_shortcut(
        &mut self,
        action: crate::multiplexer::MultiplexerAction,
        component: Option<&str>,
    ) -> bool {
        use crate::multiplexer::MultiplexerAction::*;
        let command = match action {
            SpawnTerminal | NewPane | NewRemotePane => "split",
            SplitRight => "split-right",
            SplitDown => "split-down",
            NewPaneHome | NewRemotePaneHome => "split-home",
            NewTab => "tab",
            NewTabHome => "tab-home",
            ToggleComponent => match component {
                Some(name @ ("picker" | "clipboard")) => name,
                _ => return false,
            },
            CycleLayout => "layout",
            _ => return false,
        };
        if self.api.imports.is_empty() {
            return false;
        }
        let Some(mux) = &self.multiplexer else {
            return false;
        };
        let (connection, pane) = if let Some(r) = mux.active_pane().and_then(Pane::remote) {
            (
                self.api.imports.get_mut(&r.key).filter(|c| c.desktop),
                Some(r.id),
            )
        } else if mux.active_tab_empty() && action != CycleLayout {
            (self.api.imports.values_mut().find(|c| c.desktop), None)
        } else {
            return false;
        };
        let Some(connection) = connection else {
            return false;
        };
        if let Err(error) = connection.desktop_action(pane, mux.active_tab_number(), command) {
            self.notify(Kind::Warning, "Remote workspace", error.to_string(), None);
        }
        true
    }

    /// The server owns the pane until its next workspace update confirms closure.
    pub(in crate::compositor::state) fn close_attached_pane(&mut self, id: PaneId) -> bool {
        let Some(r) = self
            .multiplexer
            .as_ref()
            .and_then(|m| m.pane(id)?.remote())
            .filter(|r| self.api.imports.get(&r.key).is_some_and(|c| c.desktop))
        else {
            return false;
        };
        if r.sender.as_ref().is_none_or(|tx| tx.close(r.id).is_err()) {
            self.notify(
                Kind::Warning,
                "Remote workspace",
                "Cannot close pane while disconnected",
                None,
            );
        }
        true
    }
}
