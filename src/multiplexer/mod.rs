mod layout;
mod pane;

use ratatui::layout::Rect;

use self::layout::PaneLayout;

pub(crate) use pane::Pane;

/// Identifies a pane independently of its position in the layout tree.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct PaneId(usize);

/// Owns panes and assigns each one a terminal-cell area.
pub(crate) struct Multiplexer {
    /// Shell processes and terminal state indexed by pane ID.
    panes: Vec<Pane>,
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
            panes: vec![pane],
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
        self.panes.get(id.0)
    }

    /// Returns a pane mutably by its stable identifier.
    pub(crate) fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        self.panes.get_mut(id.0)
    }

    /// Returns every stable pane identifier in creation order.
    pub(crate) fn pane_ids(&self) -> impl Iterator<Item = PaneId> + '_ {
        (0..self.panes.len()).map(PaneId)
    }

    /// Returns every pane identifier with its terminal-cell rectangle.
    pub(crate) fn arrange(&self, area: Rect) -> Vec<(PaneId, Rect)> {
        self.layout.arrange(area)
    }

    /// Adds a pane to the right of the active pane and focuses it.
    pub(crate) fn split_active(&mut self, pane: Pane) -> Option<PaneId> {
        let new_id = PaneId(self.panes.len());
        if !self.layout.split(self.active_pane, new_id) {
            return None;
        }
        self.panes.push(pane);
        self.active_pane = new_id;
        Some(new_id)
    }

    /// Focuses the next live pane in creation order.
    pub(crate) fn focus_next_pane(&mut self) -> bool {
        if self.panes.len() < 2 {
            return false;
        }
        for offset in 1..=self.panes.len() {
            let index = (self.active_pane.0 + offset) % self.panes.len();
            let id = PaneId(index);
            if self.panes[index].is_open() {
                let changed = self.active_pane != id;
                self.active_pane = id;
                return changed;
            }
        }
        false
    }

    /// Focuses another pane when the active shell exits.
    pub(crate) fn focus_next_open_pane(&mut self) {
        if self
            .pane(self.active_pane)
            .is_some_and(|pane| !pane.is_open())
        {
            self.focus_next_pane();
        }
    }

    /// Returns whether every pane's shell has exited.
    pub(crate) fn all_panes_closed(&self) -> bool {
        self.panes.iter().all(|pane| !pane.is_open())
    }

    /// Waits for every shell and joins its PTY reader thread.
    pub(crate) fn wait(&mut self) -> anyhow::Result<()> {
        for pane in &mut self.panes {
            pane.wait()?;
        }
        Ok(())
    }
}
