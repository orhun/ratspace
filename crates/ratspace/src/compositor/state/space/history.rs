//! Navigation follows pane identities across group edits, never stale coordinates.
use super::{PaneId, State};
use std::collections::VecDeque;

#[derive(Default)]
pub(in crate::compositor::state) struct Trail {
    visits: VecDeque<PaneId>,
    cursor: usize,
}

impl Trail {
    pub(in crate::compositor::state) fn observe(&mut self, pane: PaneId) {
        if self.visits.get(self.cursor) == Some(&pane) {
            return;
        }
        self.visits.truncate(self.cursor + 1);
        if self.visits.len() == 32 {
            self.visits.pop_front();
        }
        self.cursor = self.visits.len();
        self.visits.push_back(pane);
    }
}

impl State {
    pub(in crate::compositor::state) fn revisit(&mut self, forward: bool) {
        if self.space.drag.is_some() || self.space.transition.is_some() {
            return;
        }
        let Some(mux) = &self.multiplexer else { return };
        let current = mux.active_pane_id();
        let trail = &mut self.space.history;
        if !mux.active_tab_empty() {
            trail.observe(current);
        }
        let start = trail.cursor;
        let mut i = start;
        while let Some(next) = i.checked_add_signed(if forward { 1 } else { -1 }) {
            let Some(&id) = trail.visits.get(next) else {
                return;
            };
            i = next;
            if id == current
                || self.closing_panes.contains(&id)
                || !mux.pane(id).is_some_and(|p| p.is_open())
            {
                continue;
            }
            trail.cursor = i;
            let surface = self.visible_app(id).cloned();
            if self.api_focus_target(id, surface).is_err() {
                self.space.history.cursor = start;
            }
            return;
        }
    }
}
