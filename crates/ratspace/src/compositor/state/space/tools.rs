//! Space-only pane actions. Screen anchors are separate from tab membership.
use super::{PaneId, State, Target};
use anyhow::Result;

pub(super) struct Pin {
    center: (f64, f64),
    pub(super) last: (f64, f64),
    pub(super) through: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Pin,
    Through,
    Privacy,
    Export,
    Park,
    Forget,
}

pub(super) struct Actions {
    pub(super) id: PaneId,
    pub(super) rows: Vec<(Action, &'static str)>,
}

impl State {
    pub(in crate::compositor::state) fn pane_tools(&mut self, world: (f64, f64)) -> bool {
        let Some(target) = self.space.at(
            world.0,
            world.1,
            &self.window_panes,
            &self.terminal_visible_panes,
        ) else {
            return false;
        };
        let Some(item) = self.space.item(&target) else {
            return false;
        };
        if world.1 >= item.y.floor() + 1. {
            return false;
        }
        let id = match target {
            Target::Terminal(id) => id,
            Target::App(ref s) => {
                let Some(id) = self.window_pane_id(s) else {
                    return false;
                };
                id
            }
        };
        let mut rows = Vec::new();
        if let Some(pin) = self.space.pins.get(&id) {
            rows.push((Action::Pin, "Unpin from screen"));
            rows.push((
                Action::Through,
                if pin.through {
                    "Accept clicks"
                } else {
                    "Pass clicks through body"
                },
            ));
        } else {
            rows.push((Action::Pin, "Pin to screen"));
        }
        rows.push((
            Action::Privacy,
            if self.private_pane(id) {
                "Show in captures"
            } else {
                "Hide from captures"
            },
        ));
        rows.push((Action::Export, "Save workflow screenshot"));
        if self.space.parked_title(id).is_some() {
            rows.push((Action::Forget, "Dismiss relaunch shortcut"));
        } else if self.visible_app(id).is_some() && self.parkable(id) {
            rows.push((Action::Park, "Park app (close, keep launcher)"));
        }
        self.cancel_space_camera();
        self.open_tool_panel(Actions { id, rows });
        true
    }

    pub(super) fn pane_action(&mut self, id: PaneId, action: Action) -> Result<()> {
        let target = Target::Terminal(id);
        let Some((x, y, w0, h0)) = self
            .space
            .item(&target)
            .map(|i| (i.x, i.y, i.width, i.height))
        else {
            return Ok(());
        };
        match action {
            Action::Park => return self.park_window(id),
            Action::Forget => {
                self.space.parked.remove(&id);
            }
            Action::Export => return self.export_workflow(id),
            Action::Privacy => self.toggle_privacy(id),
            Action::Pin => {
                if self.space.pins.remove(&id).is_none() {
                    let (w, h) = self.terminal_size();
                    let center = (
                        (x - self.space.x.floor() + f64::from(w0) / 2.) / f64::from(w.max(1)),
                        (y - self.space.y.floor() + f64::from(h0) / 2.) / f64::from(h.max(1)),
                    );
                    self.space.pins.insert(
                        id,
                        Pin {
                            center,
                            last: (x, y),
                            through: false,
                        },
                    );
                    self.raise_space_pane(&target);
                }
            }
            Action::Through => {
                if let Some(pin) = self.space.pins.get_mut(&id) {
                    pin.through = !pin.through;
                }
            }
        }
        self.update_space_placements(false)?;
        self.request_redraw();
        Ok(())
    }

    pub(in crate::compositor::state) fn anchor_pins(&mut self) {
        if self.space.pins.is_empty() || self.space.transition.is_some() {
            return;
        }
        let (w, h) = self.terminal_size();
        let size = (f64::from(w.max(1)), f64::from(h.max(1)));
        for item in &mut self.space.items {
            let Target::Terminal(id) = item.target else {
                continue;
            };
            let Some(pin) = self.space.pins.get_mut(&id) else {
                continue;
            };
            // Track explicit drag offsets, independent of camera motion.
            pin.center.0 += (item.x - pin.last.0) / size.0;
            pin.center.1 += (item.y - pin.last.1) / size.1;
            let position = |p: f64, n: f64, extent: u16| {
                let edge = (n - f64::from(extent)).max(0.);
                (p * n - f64::from(extent) * 0.5).clamp(0., edge).round()
            };
            item.x = self.space.x.floor() + position(pin.center.0, size.0, item.width);
            item.y = self.space.y.floor() + position(pin.center.1, size.1, item.height);
            pin.last = (item.x, item.y);
        }
        for item in &mut self.space.items {
            let Target::App(s) = &item.target else {
                continue;
            };
            if let Some((_, id)) = self.window_panes.iter().find(|(other, _)| s == other)
                && let Some(pin) = self.space.pins.get(id)
            {
                (item.x, item.y) = pin.last;
            }
        }
    }

    pub(in crate::compositor::state) fn raise_pins(&mut self) {
        if self.space.pins.is_empty() {
            return;
        }
        self.space.items.sort_by_key(|i| match &i.target {
            Target::Terminal(id) => self.space.pins.contains_key(id),
            Target::App(s) => self
                .window_panes
                .iter()
                .any(|(other, id)| s == other && self.space.pins.contains_key(id)),
        });
    }
}
