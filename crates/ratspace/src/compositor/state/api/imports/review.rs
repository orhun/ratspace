use super::{Kind, PaneId, State};
use crate::terminal::remote::TerminalUpdate;

impl State {
    pub(in crate::compositor::state) fn remote_review(&mut self, editor: bool) -> bool {
        let Some(id) = self.focused_pane_id() else {
            return false;
        };
        let Some(pane) = self.multiplexer.as_mut().and_then(|m| m.pane_mut(id)) else {
            return false;
        };
        if pane.editing_scrollback() {
            return false;
        }
        let Some(r) = pane.remote_mut() else {
            return false;
        };
        if !editor && (r.reviewing() || r.pending.is_some()) {
            r.end_review();
            self.queue_terminal_redraw();
            return true;
        }
        if !r.is_terminal() {
            return false;
        }
        if r.pending.is_some() {
            return true;
        }
        let supported = self
            .api
            .imports
            .get(&r.key)
            .is_some_and(|c| c.capabilities & ratspace_protocol::TERMINAL != 0);
        match r.request_history(editor, supported) {
            Ok(Some(token)) => {
                // Older hosts only have the rendered viewport.
                let text = r
                    .grid()
                    .map(super::super::component::rendered_text)
                    .unwrap_or_default();
                self.remote_terminal_update(
                    id,
                    TerminalUpdate::History {
                        token,
                        text,
                        cursor: (0, 0),
                        offset: 0,
                    },
                );
            }
            Ok(None) => {}
            Err(e) => self.notify(
                Kind::Warning,
                "Cannot fetch scrollback",
                e.to_string(),
                Some(id),
            ),
        }
        true
    }

    pub(super) fn remote_terminal_update(&mut self, id: PaneId, update: TerminalUpdate) {
        let Some(pane) = self.multiplexer.as_mut().and_then(|m| m.pane_mut(id)) else {
            return;
        };
        let Some(r) = pane
            .remote_mut()
            .filter(|r| !r.graphical && r.component.is_none())
        else {
            return;
        };
        match update {
            TerminalUpdate::Links { targets, with_grid } => {
                r.set_links(targets, with_grid);
                if with_grid {
                    return;
                }
                self.refresh_link_hover();
            }
            TerminalUpdate::History {
                token,
                text,
                cursor,
                offset,
            } => {
                // The peer cannot choose to launch a local editor. Only a
                // matching, still-pending local shortcut can do that.
                let Some(pending) = r.pending.take_if(|p| p.token == token) else {
                    return;
                };
                let result = if pending.editor {
                    pane.edit_scrollback(&self.host, id, Some(&text))
                } else {
                    r.start_review(&text, cursor, offset)
                };
                if let Err(e) = result {
                    self.notify(
                        Kind::Warning,
                        "Cannot review scrollback",
                        e.to_string(),
                        Some(id),
                    );
                } else if self.focused_pane_id() == Some(id) {
                    for key in pending.keys {
                        if !self
                            .multiplexer
                            .as_ref()
                            .and_then(|m| m.pane(id))
                            .and_then(|p| p.terminal())
                            .is_some_and(|t| t.vi_active())
                        {
                            break;
                        }
                        let _ = self.send_pane_key(key);
                    }
                }
            }
        }
        self.queue_terminal_redraw();
    }
}
