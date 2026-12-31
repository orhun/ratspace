use super::{Point, Scene, State};
use smithay::backend::input::{
    AbsolutePositionEvent, InputBackend, InputEvent, PointerMotionEvent,
};

pub(super) struct Drag {
    start: Point,
    offset: Point,
    moved: bool,
}

impl Scene {
    fn nearest_tab(&self, x: f64) -> Option<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter_map(|(i, tab)| Some((i, (x - f64::from(tab.center?)).abs())))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

impl State {
    fn map_point(&self, location: Point) -> Option<Point> {
        self.leader_pressed_at?;
        let map = self.minimap.as_ref()?;
        let scale = self.output.as_ref()?.current_scale().fractional_scale();
        let frame = map.scene.frame;
        let point = (
            location.0 * scale - f64::from(frame.loc.x),
            location.1 * scale - f64::from(frame.loc.y),
        );
        (map.drag.is_some()
            || super::Pixels::from_size(frame.size)
                .to_f64()
                .contains(point))
        .then_some(point)
    }

    pub(in crate::compositor::state) fn over_minimap(&self, location: Point) -> bool {
        self.map_point(location).is_some()
    }

    pub(in crate::compositor::state) fn minimap_press(&mut self, location: Point) {
        let Some(start) = self.map_point(location) else {
            return;
        };
        let map = self.minimap.as_mut().unwrap();
        let view = map.scene.viewport;
        let offset = if view.to_f64().contains(start) {
            (
                start.0 - f64::from(view.loc.x),
                start.1 - f64::from(view.loc.y),
            )
        } else {
            (f64::from(view.size.w) / 2., f64::from(view.size.h) / 2.)
        };
        map.drag = Some(Drag {
            start,
            offset,
            moved: false,
        });
    }

    pub(in crate::compositor::state) fn minimap_release(&mut self) {
        if self.leader_pressed_at.is_none() {
            return;
        }
        let Some(map) = self.minimap.as_mut() else {
            return;
        };
        let Some(drag) = map.drag.take() else { return };
        if drag.moved {
            return;
        }
        let scene = &map.scene;
        let point = drag.start;
        if let Some(tile) = scene
            .tiles
            .iter()
            .rev()
            .find(|t| t.rect.to_f64().contains(point))
        {
            let (tab, pane) = (tile.tab, tile.pane);
            // Select the clicked copy of a pinned pane.
            if !scene.space
                && tab != scene.active
                && let Err(e) = self.select_tab(tab)
            {
                eprintln!("minimap tab: {e}");
                return;
            }
            if let Err(e) = self.api_focus_target(pane, self.visible_app(pane).cloned()) {
                eprintln!("minimap focus: {}", e.message);
            }
        } else if let Some(tab) = scene.nearest_tab(point.0)
            && (!scene.space
                || (point.1 >= f64::from(scene.frame.size.h - 10 * scene.unit)
                    && scene.tabs[tab].center.is_some_and(|x| {
                        (point.0 - f64::from(x)).abs() <= f64::from(6 * scene.unit)
                    })))
        {
            if let Err(e) = self.select_tab(tab) {
                eprintln!("minimap tab: {e}");
            } else if self.space.visible {
                self.sync_space_focus();
                self.pan_space_tab();
                self.queue_terminal_redraw();
            }
        } else {
            let view = scene.viewport.size;
            let target = scene.projection.world((
                point.0 - f64::from(view.w) / 2.,
                point.1 - f64::from(view.h) / 2.,
            ));
            self.pan_minimap(target);
        }
    }

    pub(in crate::compositor::state) fn minimap_motion<I: InputBackend>(
        &mut self,
        event: &InputEvent<I>,
    ) -> bool {
        let navigating = self.jump.is_some() || self.space.bookmark_menu.is_some();
        if !navigating
            && (self.minimap.is_none()
                || self.space.drag.is_some()
                || self.dragged_pane.is_some()
                || self.resize_drag.is_some()
                || self.terminal_grabbed()
                || !self.space.pointer_to_app.is_empty()
                || !self.layer_pointer_buttons.is_empty()
                || self.space.wire.is_some()
                || self.seat.get_pointer().is_some_and(|p| p.is_grabbed()))
        {
            return false;
        }
        let Some(output) = self
            .output
            .as_ref()
            .and_then(|o| self.desktop.output_geometry(o))
        else {
            return false;
        };
        let location = match event {
            InputEvent::PointerMotionAbsolute { event } => {
                let p = event.position_transformed(output.size);
                (p.x, p.y)
            }
            InputEvent::PointerMotion { event } => {
                let (x, y) = self.pointer_location.unwrap_or_default();
                let delta = event.delta();
                (
                    (x + delta.x).clamp(0., f64::from(output.size.w)),
                    (y + delta.y).clamp(0., f64::from(output.size.h)),
                )
            }
            _ => return false,
        };
        if navigating {
            self.set_pointer_location(location);
            return true;
        }
        let Some(point) = self.map_point(location) else {
            return false;
        };
        self.set_pointer_location(location);
        let map = self.minimap.as_mut().unwrap();
        let Some(drag) = &mut map.drag else {
            return true;
        };
        if !drag.moved && (point.0 - drag.start.0).hypot(point.1 - drag.start.1) < 3. {
            return true;
        }
        drag.moved = true;
        let scene = &map.scene;
        if scene.space {
            // Keep the grab point fixed in world coordinates throughout a drag.
            let view = scene.viewport.size;
            let size = scene.frame.size;
            let pad = 2 * scene.unit;
            let x = (point.0 - drag.offset.0)
                .clamp(f64::from(pad), f64::from((size.w - view.w - pad).max(pad)));
            let y = (point.1 - drag.offset.1).clamp(
                f64::from(pad),
                f64::from((size.h - 10 * scene.unit - view.h - pad).max(pad)),
            );
            let origin = scene.projection.world((x, y));
            self.pan_minimap(origin);
        } else if let Some(tab) = scene.nearest_tab(point.0)
            && tab != scene.active
            && let Err(e) = self.select_tab(tab)
        {
            eprintln!("minimap tab: {e}");
        }
        true
    }

    fn pan_minimap(&mut self, origin: Point) {
        self.cancel_space_camera();
        self.space.pending_zoom = 0.;
        (self.space.x, self.space.y) = origin;
        if let Err(e) = self.update_space_placements(false) {
            self.stop_with_error(e);
        }
        self.request_redraw();
    }
}
