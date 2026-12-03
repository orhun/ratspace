//! Manages shell panes, layout and keyboard navigation.
//!
//! Key bindings use key names such as `F2`, `Enter`, or `t`, with optional modifiers.

mod layout;
mod pane;

use ratatui::layout::Rect;
use serde::Deserialize;

use self::layout::PaneLayout;

pub(crate) use layout::SplitAxis;
pub(crate) use pane::Pane;

/// Actions available to multiplexer key bindings.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub(crate) enum MultiplexerAction {
    /// Open a new shell pane beside the active pane.
    NewPane,
    /// Toggle focus between the active pane's app and its shell.
    ToggleTerminalFocus,
    /// Focus the next pane and its app, when available.
    FocusNextPane,
    /// Focus the previous pane and its app, when available.
    FocusPreviousPane,
}

/// Identifies a pane independently of its position in the layout tree.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct PaneId(usize);

/// Owns panes and assigns each one a terminal-cell area.
pub(crate) struct Multiplexer {
    /// Shell processes and terminal state indexed by stable pane ID.
    panes: Vec<Option<Pane>>,
    /// Recursive pane geometry.
    layout: PaneLayout,
    /// Pane receiving keyboard input.
    active_pane: PaneId,
}

impl Multiplexer {
    /// Creates a multiplexer with one pane using the full available area.
    pub(crate) fn new(pane: Pane) -> Self {
        let first_pane = PaneId(0);
        Self {
            panes: vec![Some(pane)],
            layout: PaneLayout::new(first_pane),
            active_pane: first_pane,
        }
    }

    /// Returns the pane currently receiving keyboard input.
    pub(crate) fn active_pane(&self) -> Option<&Pane> {
        self.pane(self.active_pane)
    }

    /// Returns the active pane mutably.
    pub(crate) fn active_pane_mut(&mut self) -> Option<&mut Pane> {
        self.pane_mut(self.active_pane)
    }

    /// Returns the active pane's stable identifier.
    pub(crate) fn active_pane_id(&self) -> PaneId {
        self.active_pane
    }

    /// Returns a pane by its stable identifier.
    pub(crate) fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.get(id.0)?.as_ref()
    }

    /// Returns a pane mutably by its stable identifier.
    pub(crate) fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.get_mut(id.0)?.as_mut()
    }

    /// Returns every stable pane identifier in creation order.
    pub(crate) fn pane_ids(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.panes
            .iter()
            .enumerate()
            .filter_map(|(index, pane)| pane.as_ref().map(|_| PaneId(index)))
    }

    /// Returns every pane identifier with its terminal-cell rectangle.
    pub(crate) fn arrange(&self, area: Rect, share_borders: bool) -> Vec<(PaneId, Rect)> {
        self.layout.arrange(area, share_borders)
    }

    /// Adds a pane along the selected axis and focuses it.
    pub(crate) fn split_active(&mut self, pane: Pane, axis: SplitAxis) -> Option<PaneId> {
        let new_id = PaneId(self.panes.len());
        if !self.layout.split(self.active_pane, new_id, axis) {
            return None;
        }
        self.panes.push(Some(pane));
        self.active_pane = new_id;
        Some(new_id)
    }

    /// Removes a closed pane from the layout and returns its shell state.
    pub(crate) fn remove_closed_pane(&mut self, id: PaneId) -> Option<Pane> {
        if self.pane(id).is_none_or(Pane::is_open) || !self.layout.remove(id) {
            return None;
        }
        let pane = self.panes.get_mut(id.0)?.take()?;
        if self.active_pane == id {
            self.focus_previous_pane();
        }
        Some(pane)
    }

    /// Focuses the next live pane in creation order.
    pub(crate) fn focus_next_pane(&mut self) -> bool {
        if self.panes.is_empty() {
            return false;
        }
        for offset in 1..=self.panes.len() {
            let index = (self.active_pane.0 + offset) % self.panes.len();
            let id = PaneId(index);
            if self.pane(id).is_some_and(Pane::is_open) {
                let changed = self.active_pane != id;
                self.active_pane = id;
                return changed;
            }
        }
        false
    }

    /// Focuses the previous live pane in creation order.
    pub(crate) fn focus_previous_pane(&mut self) -> bool {
        if self.panes.is_empty() {
            return false;
        }
        for offset in 1..=self.panes.len() {
            let index = (self.active_pane.0 + self.panes.len() - offset) % self.panes.len();
            let id = PaneId(index);
            if self.pane(id).is_some_and(Pane::is_open) {
                let changed = self.active_pane != id;
                self.active_pane = id;
                return changed;
            }
        }
        false
    }

    /// Returns whether every pane's shell has exited.
    pub(crate) fn all_panes_closed(&self) -> bool {
        self.panes.iter().flatten().all(|pane| !pane.is_open())
    }

    /// Waits for every shell and joins its PTY reader thread.
    pub(crate) fn wait(&mut self) -> anyhow::Result<()> {
        for pane in self.panes.iter_mut().flatten() {
            pane.wait()?;
        }
        Ok(())
    }
}
