mod layout;
mod pane;

use ratatui::layout::Rect;

use self::layout::PaneLayout;

pub(crate) use pane::Pane;

/// Owns panes and assigns each one a terminal-cell area.
pub(crate) struct Multiplexer {
    /// Shell panes in their display order.
    panes: Vec<Pane>,
    /// Current equal-column layout policy.
    layout: PaneLayout,
}

impl Multiplexer {
    /// Creates a multiplexer with one pane using the full available area.
    pub(crate) fn new(pane: Pane) -> Self {
        Self {
            panes: vec![pane],
            layout: PaneLayout,
        }
    }

    /// Returns the first pane, which is the only pane until focus handling is added.
    pub(crate) fn active_pane(&self) -> Option<&Pane> {
        self.panes.first()
    }

    /// Returns the first pane mutably, which is the only pane until focus handling is added.
    pub(crate) fn active_pane_mut(&mut self) -> Option<&mut Pane> {
        self.panes.first_mut()
    }

    /// Calculates one cell rectangle per pane for the given output area.
    pub(crate) fn arrange(&self, area: Rect) -> Vec<Rect> {
        self.layout.arrange_columns(area, self.panes.len())
    }
}
