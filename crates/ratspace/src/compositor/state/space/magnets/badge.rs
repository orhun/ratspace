//! Give the shared edge a small pulse when it catches. Reuse the same pixels
//! throughout the drag and animate only the compositor element.
use super::super::{Drag, State};
use super::{PaneId, Rect, Target, bounds, touches};
use font8x8::{BASIC_FONTS, UnicodeFonts};
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Physical, Rectangle, Transform},
};
use std::time::{Duration, Instant};

const TEXT: &str = "Ctrl+drag apart";
const WIDTH: usize = 22 + TEXT.len() * 8;
const HEIGHT: usize = 17;
const POP: Duration = Duration::from_millis(220);
const LINGER: Duration = Duration::from_millis(1400);

pub(in crate::compositor::state::space) struct Hint {
    pane: PaneId,
    peer: PaneId,
    center: (f64, f64),
    started: Option<Instant>,
    unit: usize,
    pixels: MemoryRenderBuffer,
}

fn seam(a: Rect, b: Rect) -> Option<(f64, f64)> {
    for axis in 0..2 {
        if touches(a, b, axis) || touches(b, a, axis) {
            // On the separated axis this is the midpoint of the gap.
            // On the other axis it is the midpoint of the overlap.
            let midpoint = |i: usize| (a[i].1.min(b[i].1) as f64 + a[i].0.max(b[i].0) as f64) / 2.;
            return Some((midpoint(0), midpoint(1)));
        }
    }
    None
}

impl State {
    pub(in crate::compositor::state) fn drag_magnet(&mut self) {
        let pane = match &self.space.drag {
            Some(Drag::Item { target, .. } | Drag::Resize { target, .. }) => match target {
                Target::Terminal(id) => Some(*id),
                Target::App(surface) => self.window_pane_id(surface),
            },
            _ => None,
        };
        self.hover_magnet(pane);
    }

    pub(in crate::compositor::state) fn hover_magnet(&mut self, pane: Option<PaneId>) {
        let hit = pane.and_then(|id| {
            let rect = bounds(self.space.item(&Target::Terminal(id))?);
            self.space.items.iter().find_map(|other| {
                let Target::Terminal(peer) = other.target else {
                    return None;
                };
                Some((id, peer, seam(rect, bounds(other))?))
            })
        });
        let Some((pane, peer, center)) = hit else {
            if self.space.magnet.take().is_some() {
                self.request_redraw();
            }
            return;
        };
        if let Some(hint) = &mut self.space.magnet
            && hint.pane == pane
            && hint.peer == peer
        {
            hint.center = center;
            return;
        }
        let unit = if self.space.mux_font_size >= 20. && self.output_size.0 >= 2 * WIDTH as i32 {
            2
        } else {
            1
        };
        self.space.magnet = Some(Hint {
            pane,
            peer,
            center,
            started: Some(Instant::now()),
            unit,
            pixels: badge(unit),
        });
        self.request_redraw();
    }

    pub(in crate::compositor::state) fn tick_magnet(&mut self, now: Instant) {
        let Some(hint) = &mut self.space.magnet else {
            return;
        };
        let Some(started) = hint.started else { return };
        let age = now.saturating_duration_since(started);
        if self.space.camera_animation.is_some() || self.space.wire.is_some() {
            self.space.magnet = None;
            self.request_redraw();
        } else if age >= LINGER {
            // Remember the contact until the pointer leaves. A slow drag must
            // not restart the pulse every time the timer expires.
            hint.started = None;
            self.request_redraw();
        } else if self.animations.enabled && age < POP {
            self.request_redraw();
        }
    }

    pub(crate) fn magnet_badge(
        &self,
    ) -> Option<(&MemoryRenderBuffer, Rectangle<i32, Physical>, f32)> {
        let hint = self.space.magnet.as_ref()?;
        if !self.space.visible || self.fullscreen.is_some() || self.space.transition.is_some() {
            return None;
        }
        let started = hint.started?;
        let (cw, ch) = self.terminal_renderer.as_ref()?.cell_pixel_size();
        let x = ((hint.center.0 - self.space.x.floor()) * cw as f64).round() as i32;
        let y = ((hint.center.1 - self.space.y.floor()) * ch as f64).round() as i32;
        let (w, h) = self.output_size;
        if !(0..w).contains(&x) || !(0..h).contains(&y) {
            return None;
        }
        let t = if self.animations.enabled {
            (started.elapsed().as_secs_f64() / POP.as_secs_f64()).min(1.)
        } else {
            1.
        };
        let lift = ((1. - t) * (1. - t) * 8. * hint.unit as f64).round() as i32;
        let width = (WIDTH * hint.unit) as i32;
        let height = (HEIGHT * hint.unit) as i32;
        let loc = (
            (x - width / 2).clamp(0, (w - width).max(0)),
            (y - height / 2 + lift).clamp(0, (h - height).max(0)),
        );
        Some((
            &hint.pixels,
            Rectangle::new(loc.into(), (width, height).into()),
            (0.55 + 0.45 * t) as f32,
        ))
    }
}

fn badge(unit: usize) -> MemoryRenderBuffer {
    let mut pixels = vec![[17u8, 24, 39, 255]; WIDTH * HEIGHT];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let dx = x.min(WIDTH - 1 - x);
            let dy = y.min(HEIGHT - 1 - y);
            if dx + dy < 3 {
                pixels[y * WIDTH + x] = [0; 4];
            } else if dx + dy == 3 || dx.min(dy) == 0 {
                pixels[y * WIDTH + x] = [90, 111, 133, 255];
            }
        }
    }
    for (y, row) in [
        "###    ###",
        "###    ###",
        "###    ###",
        "###    ###",
        "###    ###",
        "###    ###",
        "###    ###",
        " ###  ### ",
        " ######## ",
        "  ######  ",
    ]
    .iter()
    .enumerate()
    {
        for (x, mark) in row.bytes().enumerate() {
            if mark == b'#' {
                pixels[(y + 3) * WIDTH + x + 5] = if y < 3 {
                    [231, 240, 255, 255]
                } else {
                    [255, 101, 114, 255]
                };
            }
        }
    }
    for (i, c) in TEXT.chars().enumerate() {
        for (y, bits) in BASIC_FONTS
            .get(c)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            for x in 0..8 {
                if bits & (1 << x) != 0 {
                    pixels[(y + 5) * WIDTH + i * 8 + x + 18] = [246, 196, 83, 255];
                }
            }
        }
    }
    let mut scaled = Vec::with_capacity(WIDTH * HEIGHT * unit * unit);
    for row in pixels.chunks_exact(WIDTH) {
        for _ in 0..unit {
            scaled.extend(row.iter().flat_map(|&p| std::iter::repeat_n(p, unit)));
        }
    }
    MemoryRenderBuffer::from_slice(
        scaled.as_flattened(),
        Fourcc::Abgr8888,
        ((WIDTH * unit) as i32, (HEIGHT * unit) as i32),
        1,
        Transform::Normal,
        None,
    )
}

#[test]
fn magnet_is_centered_on_the_shared_edge_in_either_direction() {
    let a = [(0, 12), (0, 6)];
    let b = [(14, 26), (2, 8)];
    assert_eq!(seam(a, b), Some((13., 4.)));
    assert_eq!(seam(b, a), seam(a, b));
    assert_eq!(seam(a, [(2, 14), (7, 13)]), Some((7., 6.5)));
    assert_eq!(seam(a, [(14, 26), (6, 12)]), None);
}
