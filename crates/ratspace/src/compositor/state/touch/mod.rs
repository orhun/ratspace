//! Touchscreen input. Keep the gesture on the target of the first finger,
//! even if it moves across a pane boundary or a second finger joins it.
mod target;

use super::{State, windows::WindowMapping};
use crate::{
    multiplexer::PaneId,
    session::wire::{Pointer, Request, Touch},
};
use smithay::{
    backend::input::TouchSlot,
    input::touch::{MotionEvent, UpEvent},
    utils::SERIAL_COUNTER,
};

type Point = (f64, f64);
type Cell = (PaneId, u16, u16);
const LEFT: u32 = 0x110;
const SLOP: f64 = 7.0;

#[derive(Default)]
pub(super) struct Touchscreen {
    pub(super) available: bool,
    pub(super) cursor_active: bool,
    fingers: Vec<Finger>,
    gesture: Gesture,
}

struct Finger {
    id: i32,
    slot: TouchSlot,
    point: Point,
}

#[derive(Default, Clone, Copy)]
enum Gesture {
    #[default]
    Ignore,
    Splash(Point),
    Native(WindowMapping),
    Pending {
        start: Point,
        cell: Option<Cell>,
    },
    Drag,
    Scroll {
        cell: Cell,
        y: f64,
        row_height: f64,
        rows: bool,
    },
    Pinch,
}

impl Touchscreen {
    pub(super) fn active(&self) -> bool {
        !self.fingers.is_empty()
    }

    pub(super) fn tap_radius(&self) -> f64 {
        if matches!(self.gesture, Gesture::Pending { .. }) {
            22.
        } else {
            6.
        }
    }

    // Winit IDs may grow indefinitely. Smithay retains per-slot state, so
    // recycle a small set of slots rather than exposing backend IDs directly.
    fn insert(&mut self, id: i32, point: Point) -> Option<TouchSlot> {
        if self.fingers.iter().any(|f| f.id == id) {
            return None;
        }
        let slot = (0..16)
            .map(|i| TouchSlot::from(Some(i)))
            .find(|slot| self.fingers.iter().all(|f| f.slot != *slot))?;
        self.fingers.push(Finger { id, slot, point });
        Some(slot)
    }

    fn pinch(&self) -> (Point, f64) {
        let a = self.fingers[0].point;
        let b = self.fingers[1].point;
        (
            ((a.0 + b.0) / 2., (a.1 + b.1) / 2.),
            (a.0 - b.0).hypot(a.1 - b.1).max(16.),
        )
    }
}

impl State {
    pub(crate) fn touch_input(&mut self, event: Touch, tty: bool) {
        if let Some(viewer) = &self.viewer {
            if matches!(event, Touch::Down { .. } | Touch::Available) {
                self.touchscreen.available = true;
            }
            if viewer.touch_ready {
                self.viewer_touch_cursor(&event);
                self.forward(Request::Touch(event));
            }
        } else {
            self.handle_touch(event, tty);
            let _ = self.display_handle.flush_clients();
        }
    }

    // A viewer draws its own cursor. Follow the first contact locally without
    // waiting for a session frame or forwarding a second, synthetic mouse event.
    fn viewer_touch_cursor(&mut self, event: &Touch) {
        match *event {
            Touch::Down { id, at, .. } => {
                if let Some(point) = self.touch_point(at)
                    && self.touchscreen.insert(id, point).is_some()
                    && self.touchscreen.fingers.len() == 1
                {
                    self.follow_touch(point);
                }
            }
            Touch::Motion { id, at, .. } => {
                if self.touchscreen.fingers.first().is_some_and(|f| f.id == id)
                    && let Some(point) = self.touch_point(at)
                {
                    self.follow_touch(point);
                }
            }
            Touch::Up { id, .. } => self.touchscreen.fingers.retain(|f| f.id != id),
            Touch::Cancel => self.touchscreen.fingers.clear(),
            _ => {}
        }
    }

    fn follow_touch(&mut self, point: Point) {
        if !self.touchscreen.cursor_active {
            self.touchscreen.cursor_active = true;
            self.request_redraw();
        }
        self.set_pointer_location(point);
    }

    pub(super) fn handle_touch(&mut self, event: Touch, tty: bool) {
        if matches!(event, Touch::Available | Touch::Down { .. }) && self.seat.get_touch().is_none()
        {
            self.seat.add_touch();
        }
        match event {
            Touch::Available => return,
            Touch::Cancel => return self.cancel_touches(),
            Touch::Frame => {}
            Touch::Down { id, at, time } => {
                let Some(point) = self.touch_point(at) else {
                    return;
                };
                let Some(slot) = self.touchscreen.insert(id, point) else {
                    return;
                };
                if self.touchscreen.fingers.len() == 1 {
                    self.follow_touch(point);
                    self.touchscreen.gesture = self.begin_touch(slot, point, time);
                } else if let Gesture::Native(mapping) = self.touchscreen.gesture {
                    // Smithay's implicit touch grab keeps all fingers on the first surface.
                    self.native_down(slot, mapping, None, point, time);
                } else if self.touchscreen.fingers.len() == 2 {
                    self.second_finger();
                }
            }
            Touch::Motion { id, at, time } => {
                if let Some(point) = self.touch_point(at) {
                    self.move_touch(id, point, time);
                }
            }
            Touch::Up { id, time } => self.end_touch(id, time),
        }
        // Libinput provides a frame boundary. Winit delivers individual events.
        if (!tty || matches!(event, Touch::Frame))
            && let Some(touch) = self.seat.get_touch()
        {
            touch.frame(self);
        }
    }

    fn second_finger(&mut self) {
        match self.touchscreen.gesture {
            Gesture::Drag if matches!(self.space.drag, Some(super::space::Drag::Pan { .. })) => {
                self.touch_button(0, false);
            }
            Gesture::Pending { .. } | Gesture::Scroll { .. } => {}
            Gesture::Splash(_) => {
                self.touchscreen.gesture = Gesture::Ignore;
                return;
            }
            _ => return,
        }
        self.touchscreen.gesture = if self.space.visible
            && self.fullscreen.is_none()
            && self.jump.is_none()
            && self.space.bookmark_menu.is_none()
            && self.space.snapshots.is_none()
            && self.cast.picker_cursor().is_none()
            && self.space.transition.is_none()
            && self.space.wire.is_none()
        {
            self.cancel_space_camera();
            self.space.pinch_remainder = 0.;
            Gesture::Pinch
        } else {
            Gesture::Ignore
        };
    }

    fn touch_point(&self, [x, y]: [f64; 2]) -> Option<Point> {
        let size = self.desktop.output_geometry(self.output.as_ref()?)?.size;
        let axis = |value: f64, extent: i32| {
            (value * f64::from(extent)).clamp(0., f64::from(extent) - 0.001)
        };
        (x.is_finite() && y.is_finite() && size.w > 0 && size.h > 0)
            .then(|| (axis(x, size.w), axis(y, size.h)))
    }

    fn move_touch(&mut self, id: i32, point: Point, time: u32) {
        let Some(index) = self.touchscreen.fingers.iter().position(|f| f.id == id) else {
            return;
        };
        let gesture = self.touchscreen.gesture;
        let pinch = matches!(gesture, Gesture::Pinch).then(|| self.touchscreen.pinch());
        // The drag handler computes its delta from the previous location.
        if index == 0 && !matches!(gesture, Gesture::Drag) {
            self.follow_touch(point);
        }
        let finger = &mut self.touchscreen.fingers[index];
        finger.point = point;
        if let Gesture::Native(mapping) = gesture {
            let event = MotionEvent {
                slot: finger.slot,
                location: mapping.window_point(point.into()),
                time,
            };
            self.seat.get_touch().unwrap().motion(self, None, &event);
            return;
        }
        if let Some((old, distance)) = pinch {
            let (center, span) = self.touchscreen.pinch();
            self.pinch_zoom(span / distance, center);
            if let Some((cw, ch)) = self.space_cell_size() {
                let before = (self.space.x.floor(), self.space.y.floor());
                self.space.x += (old.0 - center.0) / cw;
                self.space.y += (old.1 - center.1) / ch;
                if before != (self.space.x.floor(), self.space.y.floor()) {
                    if let Err(e) = self.update_space_placements(false) {
                        self.stop_with_error(e.context("pan Space"));
                    }
                    self.request_redraw();
                }
            }
            return;
        }
        if index != 0 {
            return;
        }
        if let Gesture::Splash(start) = gesture
            && (start.0 - point.0).hypot(start.1 - point.1) >= SLOP
        {
            self.touchscreen.gesture = Gesture::Ignore;
        }
        if let Gesture::Pending { start, cell } = gesture {
            if (start.0 - point.0).hypot(start.1 - point.1) < SLOP {
                return;
            }
            if let Some(cell) = cell {
                let rows = self.scroll_by_row(cell.0);
                let scale = self
                    .multiplexer
                    .as_ref()
                    .and_then(|m| m.pane(cell.0))
                    .map_or(1., |p| p.font_scale);
                let row_height = self
                    .space_cell_size()
                    .map_or(24., |(_, h)| h * f64::from(scale));
                self.touchscreen.gesture = Gesture::Scroll {
                    cell,
                    y: start.1,
                    row_height: row_height.max(4.),
                    rows,
                };
            } else {
                // A drag starting near the last tap must not become a double-tap.
                self.space.last_blank_click = None;
                self.space.last_header_click = None;
                self.touch_motion(start);
                self.touch_button(time, true);
                self.touchscreen.gesture = Gesture::Drag;
            }
        }
        match &mut self.touchscreen.gesture {
            Gesture::Drag => self.touch_motion(point),
            Gesture::Scroll {
                cell,
                y,
                row_height,
                rows,
            } => {
                let steps = ((*y - point.1) / *row_height).trunc();
                *y -= steps * *row_height;
                let (cell, rows) = (*cell, *rows);
                self.scroll_pane(cell, steps.clamp(-20., 20.) as i32, rows);
            }
            _ => {}
        }
    }

    fn end_touch(&mut self, id: i32, time: u32) {
        let Some(index) = self.touchscreen.fingers.iter().position(|f| f.id == id) else {
            return;
        };
        let finger = self.touchscreen.fingers.remove(index);
        let gesture = self.touchscreen.gesture;
        if let Gesture::Native(_) = gesture {
            self.seat.get_touch().unwrap().up(
                self,
                &UpEvent {
                    slot: finger.slot,
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                },
            );
            if self.touchscreen.active() {
                return;
            }
        } else if index == 0 || matches!(gesture, Gesture::Pinch) && index == 1 {
            match gesture {
                Gesture::Splash(point) if self.splash.is_some() => {
                    let key = self
                        .splash_key_at(point)
                        .unwrap_or(crossterm::event::KeyCode::Enter);
                    self.splash_action(key);
                }
                Gesture::Pending { start, .. } => {
                    self.touch_motion(start);
                    self.touch_button(time, true);
                    self.touch_button(time, false);
                    self.set_pointer_location(finger.point);
                }
                Gesture::Drag => self.touch_button(time, false),
                Gesture::Pinch => self.space.pinch_remainder = 0.,
                _ => {}
            }
        } else {
            return;
        }
        self.schedule_save();
        self.touchscreen.gesture = Gesture::Ignore;
    }

    pub(super) fn cancel_touches(&mut self) {
        match std::mem::take(&mut self.touchscreen.gesture) {
            Gesture::Native(mapping) => {
                let touch = self.seat.get_touch().unwrap();
                // Smithay 0.7 only cancels slots with a pending frame. Mark
                // even stationary contacts pending before cancelling the grab.
                for i in 0..self.touchscreen.fingers.len() {
                    let finger = &self.touchscreen.fingers[i];
                    let event = MotionEvent {
                        slot: finger.slot,
                        location: mapping.window_point(finger.point.into()),
                        time: self.start_time.elapsed().as_millis() as u32,
                    };
                    touch.motion(self, None, &event);
                }
                touch.cancel(self);
            }
            Gesture::Drag => {
                self.selecting = None;
                self.dragged_pane = None;
                self.drag_target_pane = None;
                self.drag_preview_area = None;
                self.cancel_link();
                self.touch_button(0, false);
            }
            Gesture::Pinch => self.space.pinch_remainder = 0.,
            _ => {}
        }
        self.touchscreen.fingers.clear();
    }

    fn touch_motion(&mut self, point: Point) {
        if let Some(size) = self
            .output
            .as_ref()
            .and_then(|o| self.desktop.output_geometry(o))
            .map(|g| g.size)
        {
            self.touch_pointer(Pointer::position(
                point.0 / f64::from(size.w),
                point.1 / f64::from(size.h),
            ));
        }
    }

    fn touch_button(&mut self, time: u32, pressed: bool) {
        self.touch_pointer(Pointer::button(u64::from(time), LEFT, pressed));
    }

    fn touch_pointer(&mut self, event: Pointer) {
        if !self.cast_pointer(&event) {
            self.process_input_event_inner(event.event(), false);
        }
    }
}
