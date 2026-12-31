//! Spacebar's expanded, interactive view. The compositor owns the camera and
//! geometry so dragging doesn't need workspace snapshots or a round trip over IPC.
mod draw;
mod input;
pub(super) mod jump;
mod layout;
mod windows;

use layout::Projection;

use super::{PaneId, State};
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Physical, Rectangle, Transform},
};
use std::time::{Duration, Instant};

type Pixels = Rectangle<i32, Physical>;
type Color = [u8; 3];
type Point = (f64, f64);

// Only cell-backed panes need a new map texture when their contents change.
// Wayland windows are composited directly from their latest surface buffers.
#[derive(Clone, Copy, PartialEq)]
enum Preview {
    Window,
    Still,
    Terminal { revision: u64, scroll: usize },
    Component(u64),
}

#[derive(PartialEq)]
struct Tile {
    pane: PaneId,
    tab: usize,
    rect: Pixels,
    color: Color,
    active: bool,
    preview: Preview,
}

impl Tile {
    fn interior(&self, unit: i32) -> Option<Pixels> {
        let mut r = self.rect;
        r.loc.x += unit;
        r.loc.y += unit;
        r.size.w -= 2 * unit;
        r.size.h -= 2 * unit;
        (r.size.w > 0 && r.size.h > 0).then_some(r)
    }
}

#[derive(PartialEq)]
struct Tab {
    number: usize,
    center: Option<i32>,
}

#[derive(PartialEq)]
struct Scene {
    frame: Pixels,
    space: bool,
    projection: Projection,
    tiles: Vec<Tile>,
    tabs: Vec<Tab>,
    active: usize,
    viewport: Pixels,
    unit: i32,
}

pub(super) struct Minimap {
    scene: Scene,
    pixels: MemoryRenderBuffer,
    drag: Option<input::Drag>,
    checked: Instant,
}

impl State {
    pub(super) fn minimap_deadline(&self) -> Option<Instant> {
        let start = self.leader_pressed_at?;
        (self.integrated_panel() && self.bar.panel.as_ref()?.tabs.minimap)
            .then_some(start + Duration::from_millis(150))
    }

    pub(super) fn sync_minimap(&mut self, now: Instant) {
        // Release input immediately, but retain the uploaded texture until the fade ends.
        if self.leader_pressed_at.is_none() {
            if let Some(map) = self.minimap.as_mut() {
                map.drag = None;
                if self.minimap_opacity() <= 0. || !self.panel_visible() {
                    self.minimap = None;
                    self.request_redraw();
                }
            }
            return;
        }
        // Throttle pane previews while the camera is stationary. Follow
        // motion at frame rate, including keyboard camera moves and zoom.
        if let Some(map) = &self.minimap
            && map.drag.is_none()
            && self.space.camera_animation.is_none()
            && self.space.pending_zoom == 0.
            && self.space.visible == map.scene.space
            && self.panel_visible()
            && self.space.snapshots.is_none()
            && self.cast.picker_cursor().is_none()
            && now.saturating_duration_since(map.checked) < Duration::from_millis(60)
        {
            return;
        }
        let Some(scene) = self.map_scene(now) else {
            if self.minimap.take().is_some() {
                self.request_redraw();
            }
            return;
        };
        let mut changed = Vec::new();
        if let Some(map) = &mut self.minimap {
            // The viewport has its own layer. Compare layout separately from
            // content so one busy terminal only damages its own thumbnail.
            let moved = map.scene.viewport != scene.viewport;
            map.scene.viewport = scene.viewport;
            map.checked = now;
            for (i, (old, new)) in map.scene.tiles.iter_mut().zip(&scene.tiles).enumerate() {
                if old.preview != new.preview {
                    old.preview = new.preview;
                    changed.push(i);
                }
            }
            if map.scene != scene {
                changed.clear(); // Full repaint for a layout change.
            } else if changed.is_empty() {
                if moved {
                    self.request_redraw();
                }
                return;
            }
        }
        let mut map = match self.minimap.take() {
            Some(m) if m.scene.frame == scene.frame && m.scene.space == scene.space => {
                Minimap { scene, ..m }
            }
            _ => {
                let size = scene.frame.size;
                let pixels = MemoryRenderBuffer::new(
                    Fourcc::Abgr8888,
                    (size.w, size.h),
                    1,
                    Transform::Normal,
                    None,
                );
                Minimap {
                    pixels,
                    scene,
                    drag: None,
                    checked: now,
                }
            }
        };
        map.paint(self, self.bar.panel.as_ref().unwrap(), &changed);
        self.minimap = Some(map);
        self.request_redraw();
    }

    pub(crate) fn minimap_outline(&self) -> Option<Pixels> {
        let scene = &self.minimap.as_ref()?.scene;
        let mut r = scene.viewport;
        let pad = 2 * scene.unit;
        r.loc.x += scene.frame.loc.x - pad;
        r.loc.y += scene.frame.loc.y - pad;
        r.size.w += 2 * pad - scene.unit;
        r.size.h += 2 * pad - scene.unit;
        Some(r)
    }

    pub(crate) fn minimap_overlay(&self) -> Option<(&MemoryRenderBuffer, Pixels)> {
        let map = self.minimap.as_ref()?;
        Some((&map.pixels, map.scene.frame))
    }
}
