use ratatui::layout::{Constraint, Direction, Layout, Rect};

/// Assigns equal-width columns to the panes in a multiplexer.
#[derive(Default)]
pub(crate) struct PaneLayout;

impl PaneLayout {
    /// Returns one column rectangle per pane, in pane order.
    pub(crate) fn arrange_columns(&self, area: Rect, pane_count: usize) -> Vec<Rect> {
        if pane_count == 0 {
            return Vec::new();
        }

        let count = u32::try_from(pane_count).expect("pane count fits a Ratatui ratio");
        let constraints = vec![Constraint::Ratio(1, count); pane_count];
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints(constraints)
            .split(area)
            .to_vec()
    }
}
