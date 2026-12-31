mod scene;
use super::State;
use scene::Universe;
use smithay::{
    backend::{
        allocator::Fourcc,
        input::{
            AbsolutePositionEvent, Axis, ButtonState, InputBackend, InputEvent, MouseButton,
            PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
        },
        renderer::element::memory::MemoryRenderBuffer,
    },
    utils::{Rectangle, Transform},
};
use std::time::{Duration, Instant};

pub(super) struct Gravity {
    scene: Universe,
    frame: MemoryRenderBuffer,
    size: (i32, i32),
    next: Instant,
}

impl State {
    pub(super) fn toggle_gravity(&mut self) {
        if self.gravity.take().is_some() {
            self.queue_terminal_redraw();
            return;
        }
        if self.touchscreen.active()
            || self.workspace_focus_blocked()
            || self.space.wire.is_some()
            || self.locked()
            || self
                .attachment
                .as_ref()
                .is_none_or(|a| !a.buttons.is_empty())
        {
            return;
        }
        let Some(renderer) = self.terminal_renderer.as_ref() else {
            return;
        };
        let size = self.output_size;
        let Some(mut raw) = self.front_region(Rectangle::from_size(size.into())) else {
            return;
        };
        let visible = renderer.last_cells().area;
        let mut ids = Vec::new();
        let regions: Vec<_> = if self.space.visible && self.fullscreen.is_none() {
            self.space
                .items
                .iter()
                .filter_map(|item| {
                    let super::space::Target::Terminal(id) = item.target else {
                        return None;
                    };
                    let (x, y, w, h) = self.space.geometry(item);
                    let x = (x - self.space.x.floor()).clamp(-65535., 65535.) as i32;
                    let y = (y - self.space.y.floor()).clamp(-65535., 65535.) as i32;
                    let r = ratatui::layout::Rect::new(
                        x.max(0) as u16,
                        y.max(0) as u16,
                        w.saturating_sub((-x).max(0) as u16),
                        h.saturating_sub((-y).max(0) as u16),
                    );
                    if r.intersection(visible).is_empty() {
                        return None;
                    }
                    ids.push(id);
                    Some((r, self.visible_app(id).is_some()))
                })
                .collect()
        } else {
            self.pane_arrangement()
                .into_iter()
                .map(|(id, r)| {
                    ids.push(id);
                    (r, self.visible_app(id).is_some())
                })
                .collect()
        };
        let theme = scene::Theme {
            background: if self.space.visible && self.fullscreen.is_none() {
                renderer.space_background_rgb()
            } else {
                renderer.palette.background_rgb()
            },
            foreground: renderer.palette.foreground_rgb(),
            wallpaper: self.wallpaper().is_some(),
            animations: self.animations.enabled,
        };
        let mut scene = None;
        let _ = raw.render().draw::<_, ()>(|pixels| {
            scene = Some(Universe::new(
                pixels,
                size,
                renderer.last_cells(),
                &regions,
                theme,
            ));
            Ok(Vec::new())
        });
        let Some(mut scene) = scene else { return };
        if let Some(mux) = &self.multiplexer {
            let indices: rustc_hash::FxHashMap<_, _> = ids
                .iter()
                .copied()
                .enumerate()
                .map(|(n, id)| (id, n))
                .collect();
            for (a, b) in ids
                .iter()
                .flat_map(|&id| mux.pane(id).into_iter().flat_map(move |p| p.links(id)))
                .filter_map(|(a, b)| Some((*indices.get(&a)?, *indices.get(&b)?)))
                .take(12)
            {
                scene.route(a, b);
            }
        }
        if let Some((x, y)) = self.pointer_location
            && let Some(s) = self
                .output
                .as_ref()
                .and_then(|o| self.desktop.output_geometry(o))
        {
            scene.pointer((
                x / f64::from(s.size.w.max(1)),
                y / f64::from(s.size.h.max(1)),
            ));
        }
        self.stop_tour(false);
        self.shell_key_repeat = None;
        self.pane_repeat = None;
        self.space.motion = Default::default();
        let size = Universe::size(size);
        let frame = MemoryRenderBuffer::new(Fourcc::Abgr8888, size, 1, Transform::Normal, None);
        self.gravity = Some(Box::new(Gravity {
            scene,
            frame,
            size,
            next: Instant::now(),
        }));
        self.request_redraw();
    }

    pub(crate) fn gravity_frame(&self) -> Option<(&MemoryRenderBuffer, (i32, i32))> {
        self.gravity.as_ref().map(|g| (&g.frame, g.size))
    }

    pub(super) fn tick_gravity(&mut self, now: Instant) {
        if self.gravity.as_ref().is_some_and(|g| g.next <= now) {
            self.request_redraw();
        }
    }

    // Only simulate on a frame the viewer can actually consume.
    pub(super) fn paint_gravity(&mut self, now: Instant) {
        let Some(g) = &mut self.gravity else { return };
        if now < g.next {
            return;
        }
        let _ = g.frame.render().draw::<_, ()>(|buf| {
            g.scene.draw(now, buf);
            Ok(vec![Rectangle::from_size(g.size.into())])
        });
        g.next = now + Duration::from_millis(16);
    }

    pub(super) fn gravity_input<I: InputBackend>(&mut self, event: InputEvent<I>) {
        let Some(g) = &mut self.gravity else { return };
        let Some(area) = self
            .output
            .as_ref()
            .and_then(|o| self.desktop.output_geometry(o))
        else {
            return;
        };
        let (w, h) = (f64::from(area.size.w.max(1)), f64::from(area.size.h.max(1)));
        let point = match event {
            InputEvent::PointerMotionAbsolute { event } => {
                let p = event.position_transformed(area.size);
                (p.x, p.y)
            }
            InputEvent::PointerMotion { event } => {
                let (x, y) = self.pointer_location.unwrap_or((w / 2., h / 2.));
                let d = event.delta();
                ((x + d.x).clamp(0., w), (y + d.y).clamp(0., h))
            }
            InputEvent::PointerButton { event } => {
                if event.state() == ButtonState::Pressed {
                    self.overlay_pointer_buttons.insert(event.button_code());
                } else {
                    self.overlay_pointer_buttons.remove(&event.button_code());
                }
                g.scene.button(
                    event.button() == Some(MouseButton::Left),
                    event.state() == ButtonState::Pressed,
                );
                return;
            }
            InputEvent::PointerAxis { event } => {
                g.scene.scroll(
                    event
                        .amount(Axis::Vertical)
                        .or_else(|| event.amount_v120(Axis::Vertical).map(|a| a / 8.))
                        .unwrap_or_default(),
                );
                return;
            }
            _ => return,
        };
        g.scene.pointer((point.0 / w, point.1 / h));
        self.pointer_location = Some(point);
    }
}
