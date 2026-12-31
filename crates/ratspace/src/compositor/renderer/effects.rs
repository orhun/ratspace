//! Schedule decoration frames only for panes that were actually drawn.
mod trace;
use crate::{
    config::Animations,
    multiplexer::{Pane, PaneId},
    terminal::status::State,
};
use ratatui::{buffer::Buffer, style::Color};
use rustc_hash::FxHashMap;
use std::time::{Duration, Instant};

const LAP: Duration = Duration::from_secs(8);
const FRAME: Duration = Duration::from_millis(80);

pub(in crate::compositor) struct Effects {
    epoch: Instant,
    now: Instant,
    next: Option<Instant>,
    orbit: bool,
    traces: FxHashMap<PaneId, trace::Trace>,
}

impl Default for Effects {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            epoch: now,
            now,
            next: None,
            orbit: false,
            traces: FxHashMap::default(),
        }
    }
}

impl Effects {
    pub(in crate::compositor) fn begin(&mut self, settings: Animations) {
        self.now = Instant::now();
        self.next = None;
        self.orbit = settings.orbiting_borders;
        if !settings.activity_traces {
            self.traces.clear();
        }
    }

    pub(in crate::compositor) fn output(&mut self, id: PaneId, now: Instant, weight: u8) {
        self.traces.entry(id).or_default().record(now, weight);
    }

    pub(in crate::compositor) fn forget(&mut self, id: PaneId) {
        self.traces.remove(&id);
    }

    pub(super) fn trace(&mut self, id: PaneId) -> Option<[char; 4]> {
        let (dots, next) = self.traces.get_mut(&id)?.sample(self.now)?;
        self.schedule(next);
        Some(dots)
    }

    fn schedule(&mut self, next: Instant) {
        self.next = Some(self.next.map_or(next, |old| old.min(next)));
    }

    pub(in crate::compositor) fn frame_due(&mut self, now: Instant) -> bool {
        self.next.take_if(|due| now >= *due).is_some()
    }

    pub(super) fn orbit(
        &mut self,
        cells: &mut Buffer,
        pane: &Pane,
        origin: (i32, i32),
        size: (u16, u16),
        accent: Color,
    ) {
        if !self.orbit
            || size.0 < 3
            || size.1 < 3
            || pane
                .statuses()
                .indicator()
                .is_none_or(|s| s.state != State::Working)
            || pane.remote().is_some_and(|r| r.dimmed())
        {
            return;
        }
        let elapsed = self.now.duration_since(self.epoch);
        let phase = (elapsed.as_millis() % LAP.as_millis()) as f32 / LAP.as_millis() as f32;
        beam(cells, origin, size, phase, accent);
        self.schedule(self.now + FRAME);
    }
}

// Walk only the lit segment. Vertical cells are about twice as tall as they
// are wide, so count them twice to keep the light moving at a steady speed.
fn beam(
    cells: &mut Buffer,
    (x, y): (i32, i32),
    (width, height): (u16, u16),
    phase: f32,
    accent: Color,
) {
    let w = i32::from(width) - 1;
    let h = i32::from(height) - 1;
    let perimeter = 2 * w + 4 * h;
    let head = phase * perimeter as f32;
    let length = (perimeter / 18).clamp(5, 28);
    for offset in 0..length {
        let p = (head as i32 - offset).rem_euclid(perimeter);
        let (dx, dy) = if p < w {
            (p, 0)
        } else if p < w + 2 * h {
            (w, (p - w) / 2)
        } else if p < 2 * w + 2 * h {
            (2 * w + 2 * h - p, h)
        } else {
            (0, (perimeter - p) / 2)
        };
        if (dx == 0 && p % 2 != 0) || (dx == w && (p - w) % 2 != 0) {
            continue;
        }
        let (Ok(cx), Ok(cy)) = (u16::try_from(x + dx), u16::try_from(y + dy)) else {
            continue;
        };
        let Some(cell) = cells.cell_mut((cx, cy)) else {
            continue;
        };
        let distance = (offset as f32 + head.fract()) / length as f32;
        let glow = (distance * 6.0).min(1.0) * (1.0 - distance);
        if dy == 0 {
            // The title replaces the top stroke. Leave glyphs and status colors intact.
            cell.bg = mix(cell.bg, accent, glow * 0.17);
        } else {
            cell.fg = mix(cell.fg, accent, glow * 0.62);
        }
    }
}

pub(super) fn mix(from: Color, to: Color, amount: f32) -> Color {
    let (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) = (from, to) else {
        return from;
    };
    let blend = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
    Color::Rgb(blend(r, x), blend(g, y), blend(b, z))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Style;

    #[test]
    fn orbit_preserves_glyphs_content_and_clipped_coordinates() {
        let mut original = Buffer::with_lines(["─title──", "│ text │", "│ body │", "────────"]);
        original.set_style(
            original.area,
            Style::default()
                .fg(Color::Rgb(90, 90, 90))
                .bg(Color::Rgb(10, 10, 10)),
        );
        let mut edges = [false; 4];
        for i in 0..80 {
            let mut cells = original.clone();
            beam(
                &mut cells,
                (0, 0),
                (8, 4),
                i as f32 / 80.,
                Color::Rgb(255, 200, 60),
            );
            for ratatui::layout::Position { x, y } in cells.area.positions() {
                let cell = &cells[(x, y)];
                assert_eq!(cell.symbol(), original[(x, y)].symbol());
                if *cell != original[(x, y)] {
                    let edge = match (x, y) {
                        (_, 0) => 0,
                        (7, _) => 1,
                        (_, 3) => 2,
                        (0, _) => 3,
                        _ => panic!("beam touched body"),
                    };
                    edges[edge] = true;
                }
            }
            beam(
                &mut cells,
                (-12, -8),
                (16, 10),
                i as f32 / 80.,
                Color::Rgb(255, 200, 60),
            );
        }
        assert_eq!(edges, [true; 4]);
    }
}
