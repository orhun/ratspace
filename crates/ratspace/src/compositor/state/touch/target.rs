//! Route apps with a wl_touch binding directly to Wayland. Keep desktop
//! controls and pointer-only clients on the existing click and drag paths.
use super::{Gesture, Point, State, WindowMapping};
use crate::compositor::state::space::Target;
use smithay::{
    backend::input::TouchSlot,
    desktop::WindowSurfaceType,
    input::touch::DownEvent,
    reexports::wayland_server::{
        Resource,
        protocol::{wl_surface::WlSurface, wl_touch::WlTouch},
    },
    utils::{Logical, SERIAL_COUNTER},
};

type Focus = (WlSurface, smithay::utils::Point<f64, Logical>);

impl State {
    pub(super) fn begin_touch(&mut self, slot: TouchSlot, start: Point, time: u32) -> Gesture {
        if self.splash.is_some() {
            return Gesture::Splash(start);
        }
        let pointer = Gesture::Pending { start, cell: None };
        self.stop_tour(false);
        if self.space_overview()
            || self.jump.is_some()
            || self.space.bookmark_menu.is_some()
            || self.cast.picker_cursor().is_some()
            || self.over_minimap(start)
            || self.space.snapshots.is_some()
            || self.space.wire.is_some()
            || self.layer_at_pointer(start).is_some()
            || self.legacy_bar_visible()
                && (self.status_hit(start).is_some() || self.tab_at_pointer(start).is_some())
        {
            return pointer;
        }
        let scale = self
            .output
            .as_ref()
            .map_or(1., |o| o.current_scale().fractional_scale());
        if self.notification_overlays().any(|o| {
            o.rect
                .contains(((start.0 * scale) as i32, (start.1 * scale) as i32))
        }) {
            return pointer;
        }
        if self.terminal_grabbed()
            || self.dragged_pane.is_some()
            || self.resize_drag.is_some()
            || self.space.drag.is_some()
            || !self.space.pointer_to_app.is_empty()
        {
            return Gesture::Ignore;
        }
        if self.drag_leader_down() || self.popup_grab.as_ref().is_some_and(|g| !g.has_ended()) {
            return pointer;
        }
        let in_space = self.space.visible && self.fullscreen.is_none();
        let root = if in_space {
            if self.space.transition.is_some() {
                return Gesture::Ignore;
            }
            let world = self.space_point(start);
            let Some(target) = self.space.at(
                world.0,
                world.1,
                &self.window_panes,
                &self.terminal_visible_panes,
            ) else {
                return pointer;
            };
            if self.space_resize_hit(&target, world).is_some() {
                return pointer;
            }
            match target {
                Target::App(root) => Some(root),
                Target::Terminal(_) => None,
            }
        } else {
            self.surface_at_pointer(start)
                .map(|(surface, _)| self.app_root_surface(&surface))
        };
        let Some(root) = root else {
            return Gesture::Pending {
                start,
                cell: self.terminal_pointer_position(start),
            };
        };
        let Some((mapping, focus)) = self.touch_surface(&root, start) else {
            return pointer;
        };
        if in_space {
            let target = Target::App(root);
            self.cancel_space_camera();
            self.raise_space_pane(&target);
            self.space.selected = Some(target.clone());
            self.space_focus(Some(target));
        } else {
            if let Some(id) = self.window_pane_id(&root)
                && let Some(mux) = &mut self.multiplexer
            {
                mux.focus_pane(id);
            }
            self.set_app_focus(Some(root));
        }
        self.queue_terminal_redraw();
        self.native_down(slot, mapping, Some(focus), start, time);
        Gesture::Native(mapping)
    }

    fn touch_surface(&self, root: &WlSurface, point: Point) -> Option<(WindowMapping, Focus)> {
        let window = self
            .desktop
            .elements()
            .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == root))?;
        let mapping = self.window_mapping(window)?;
        if !mapping.contains(point.into()) {
            return None;
        }
        let (surface, offset) =
            window.surface_under(mapping.window_point(point.into()), WindowSurfaceType::ALL)?;
        // Check once per gesture, never on motion. Sending both touch and
        // pointer events would make toolkit clients activate controls twice.
        let mut bound = false;
        self.display_handle
            .backend_handle()
            .with_all_objects_for(surface.client()?.id(), |id| {
                bound |= id.interface().name == WlTouch::interface().name;
            })
            .ok()?;
        bound.then_some((mapping, (surface, offset.to_f64())))
    }

    pub(super) fn native_down(
        &mut self,
        slot: TouchSlot,
        mapping: WindowMapping,
        focus: Option<Focus>,
        point: Point,
        time: u32,
    ) {
        self.seat.get_touch().unwrap().down(
            self,
            focus,
            &DownEvent {
                slot,
                location: mapping.window_point(point.into()),
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
    }
}
