//! Keyboard navigation is opt-in. The live pane records are the queue.
use super::{PaneId, State};
use crate::{
    multiplexer::{MultiplexerAction, Pane},
    terminal::status::State as Status,
};
use std::time::Instant;

fn work_priority(pane: &Pane, summaries: bool) -> Option<u8> {
    if pane.remote().is_some_and(|remote| remote.dimmed()) {
        return None;
    }
    let summary = summaries && pane.component_name() == Some("runner") && pane.compact().is_some();
    pane.statuses()
        .records()
        .filter(|(r, _)| r.state == Status::Working)
        .map(|(r, app)| {
            if summary {
                2
            } else if r.progress.is_some() {
                0
            } else if spacebar::task_label(
                r.app.as_deref().or(app),
                r.message.as_deref(),
                r.title.as_deref(),
                pane.label.as_deref(),
                pane.title(),
                pane.remote().is_some(),
            )
            .is_some()
            {
                1
            } else {
                2
            }
        })
        .min()
}

#[derive(Default)]
pub(super) struct Navigation {
    origin: Option<PaneId>,
    last: Option<PaneId>,
    visit: u64,
}

impl State {
    pub(in crate::compositor::state) fn navigate_attention(&mut self, action: MultiplexerAction) {
        let back = action == MultiplexerAction::ReturnFromAttention;
        let working = action == MultiplexerAction::NextActivity;
        self.prune_approvals();
        let Some(mux) = &self.multiplexer else { return };
        let current = mux.active_pane_id();
        let focused = (!self.space.visible || self.space.focus.is_some()).then_some(current);
        let nav = &self.api.attention;
        let target = if back {
            nav.origin.filter(|&id| {
                Some(id) != focused
                    && !self.closing_panes.contains(&id)
                    && mux.pane(id).is_some_and(|p| p.is_open())
            })
        } else if working {
            // Start with the task shown on the bar. Subsequent presses visit
            // every running pane, including ones with no displayable label.
            let summaries = self
                .bar
                .panel
                .as_ref()
                .is_some_and(|p| p.has("runner") || p.has("live"));
            let order = |id, pane: &Pane| Some((work_priority(pane, summaries)?, id));
            let after = focused
                .filter(|id| Some(*id) == nav.last)
                .and_then(|id| order(id, mux.pane(id)?));
            mux.panes()
                .filter(|(id, pane)| {
                    Some(*id) != focused && pane.is_open() && !self.closing_panes.contains(id)
                })
                .filter_map(|(id, pane)| order(id, pane))
                .min_by_key(|key| (Some(*key) <= after, *key))
                .map(|(_, id)| id)
        } else {
            // New requests first. Revisit unresolved questions in least recently
            // visited order, so one waiting program can't starve another.
            mux.panes()
                .filter(|(id, pane)| {
                    Some(*id) != focused && pane.is_open() && !self.closing_panes.contains(id)
                })
                .filter_map(|(id, pane)| Some((pane.statuses().attention_order()?, id)))
                .min()
                .map(|(_, id)| id)
        };
        let Some(target) = target else {
            let message = if back {
                "No previous pane"
            } else if working {
                "No other work in progress"
            } else {
                "Nothing else needs attention"
            };
            self.notice = Some((Instant::now(), message));
            self.queue_terminal_redraw();
            return;
        };
        // Use the ordinary tab transition or Space camera. Preserve whichever
        // side of the pane (graphical app or shell) the user left in front.
        self.notice = if back || working {
            None
        } else if self.api.approvals.iter().any(|entry| entry.pane == target)
            || mux
                .pane(target)
                .and_then(|p| p.remote())
                .is_some_and(|r| r.approval.is_some())
        {
            Some((Instant::now(), "Review in Notifications"))
        } else {
            mux.pane(target)
                .and_then(|p| p.statuses().attention())
                .map(|report| (Instant::now(), report.label()))
        };
        let surface = self.focused_window_for_pane(target);
        if self.api_focus_target(target, surface).is_err() {
            self.notice = Some((Instant::now(), "Pane unavailable"));
            self.queue_terminal_redraw();
            return;
        }
        self.schedule_save();
        let nav = &mut self.api.attention;
        if back {
            nav.origin = None;
            nav.last = None;
            return;
        }
        if nav.last != Some(current) || nav.origin.is_none() {
            nav.origin = Some(current);
        }
        nav.last = Some(target);
        if working {
            return;
        } // A visit for progress must not acknowledge an alert.
        nav.visit += 1;
        if let Some(pane) = self.multiplexer.as_mut().and_then(|m| m.pane_mut(target)) {
            pane.statuses_mut().visit(nav.visit);
        }
    }
}
