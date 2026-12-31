//! Keyboard selection uses the same compatible targets and mutations as dragging.
use super::{Choice, Handle, State, Target, Wire, handles};
use smithay::input::keyboard::Keysym;

impl Wire {
    pub(in crate::compositor) fn selected(self, choice: &Choice) -> bool {
        self.target == Some(choice.handle.endpoint)
            && (!self.keyboard || self.original == choice.existing)
    }

    pub(in crate::compositor) fn removing(self) -> bool {
        self.keyboard && self.original.is_some()
    }
}

impl State {
    pub(in crate::compositor::state) fn keyboard_link_active(&self) -> bool {
        self.space.wire.is_some_and(|w| w.keyboard)
    }

    pub(in crate::compositor::state) fn start_keyboard_link(&mut self) {
        if !self.space.visible || self.cancel_link() || self.space.drag.is_some() {
            return;
        }
        let pane = match self.space.selected.as_ref().or(self.space.focus.as_ref()) {
            Some(Target::Terminal(id)) => *id,
            Some(Target::App(surface)) => {
                let Some(id) = self.window_pane_id(surface) else {
                    return;
                };
                id
            }
            None => {
                self.notice = Some((std::time::Instant::now(), "Select a pane first"));
                self.queue_terminal_redraw();
                return;
            }
        };
        let Some(item) = self.space.item(&Target::Terminal(pane)) else {
            return;
        };
        let point = handles(self.space.geometry(item))[1];
        let wire = Wire {
            from: Handle {
                endpoint: pane.into(),
                point,
            },
            to: point,
            keyboard: true,
            target: None,
            original: None,
            pressed_at: None,
        };
        if !self.space_pane_in_view(pane) {
            self.follow_space_pane();
        }
        self.space.last_blank_click = None;
        self.prepare_wire(wire);
        self.wire_key(Keysym::Right);
    }

    pub(in crate::compositor::state) fn wire_key(&mut self, key: Keysym) -> bool {
        use Keysym as K;
        let Some(mut wire) = self.space.wire.filter(|w| w.pressed_at.is_none()) else {
            return false;
        };
        let backwards = match key {
            K::Return | K::KP_Enter => {
                if let Some(id) = wire.target {
                    self.cancel_link();
                    if !wire.keyboard || wire.original.is_none() {
                        self.drop_wire(wire, id);
                    }
                }
                return true;
            }
            K::j | K::l | K::Tab | K::Down | K::Right => false,
            K::k | K::h | K::Up | K::Left => true,
            _ => return false,
        };
        let choices = &self.space.guides.choices;
        let count = choices.iter().take_while(|c| c.label.is_some()).count();
        if count == 0 {
            if wire.keyboard {
                self.cancel_link();
                self.notice = Some((std::time::Instant::now(), "No compatible panes"));
            }
            return true;
        }
        let current = choices.iter().position(|c| wire.selected(c));
        let i = if backwards {
            (current.unwrap_or(0) + count - 1) % count
        } else {
            current.map_or(0, |i| (i + 1) % count)
        };
        let choice = &choices[i];
        wire.target = Some(choice.handle.endpoint);
        wire.to = choice.handle.point;
        if wire.keyboard {
            wire.original = choice.existing;
            if let Some(id) = wire.from.endpoint.pane()
                && let Some(item) = self.space.item(&Target::Terminal(id))
            {
                wire.from.point = handles(self.space.geometry(item))
                    .into_iter()
                    .min_by_key(|&(x, y)| x.abs_diff(wire.to.0) + 2 * y.abs_diff(wire.to.1))
                    .unwrap();
            }
        }
        self.space.wire = Some(wire);
        self.queue_terminal_redraw();
        true
    }
}
