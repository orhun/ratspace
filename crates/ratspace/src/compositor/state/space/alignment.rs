//! Snap to visible edges and centers. All distances are measured from the grab,
//! so snapping never changes the pointer's origin or accumulates rounding errors.
use super::{Drag, PaneId, State, Target};
use smithay::{
    backend::renderer::element::Id,
    utils::{Physical, Rectangle},
};

type Point = (f64, f64);
type Span = [f64; 2];
type Bounds = [Span; 2];

#[derive(Clone, Copy, PartialEq)]
struct Line {
    at: f64,
    span: Span,
}

pub(in crate::compositor) struct Alignment {
    start: Point,
    bounds: Bounds,
    peers: Vec<Bounds>,
    cell: [f64; 2],
    offset: Point,
    lines: [Option<Line>; 2],
    // A guide that stays put while the pointer moves causes no new damage.
    ids: [Option<Id>; 2],
}

impl State {
    pub(in crate::compositor::state) fn drag_alignment(
        &self,
        start: Point,
        panes: &[PaneId],
    ) -> Box<Alignment> {
        let (w, h) = self.terminal_size();
        let (cw, ch) = self.space_cell_size().unwrap_or((1., 1.));
        let space = &self.space;
        let mut bounds = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        let mut peers = Vec::new();
        let now = std::time::Instant::now();
        for item in &space.items {
            // Each app shares its terminal's placement.
            let Target::Terminal(id) = item.target else {
                continue;
            };
            let (x, y, width, height) = space.geometry_at(item, now);
            let (x, y) = (x.floor(), y.floor());
            let rect = [[x, x + f64::from(width)], [y, y + f64::from(height)]];
            if panes.binary_search(&id).is_ok() {
                for axis in 0..2 {
                    bounds[axis][0] = bounds[axis][0].min(rect[axis][0]);
                    bounds[axis][1] = bounds[axis][1].max(rect[axis][1]);
                }
            } else if rect[0][1] > space.x.floor()
                && rect[1][1] > space.y.floor()
                && x < space.x.floor() + f64::from(w)
                && y < space.y.floor() + f64::from(h)
            {
                peers.push(rect);
            }
        }
        Box::new(Alignment {
            start,
            bounds,
            peers,
            cell: [cw, ch],
            offset: (0., 0.),
            lines: [None; 2],
            ids: [None, None],
        })
    }

    pub(crate) fn alignment_guides(&self, mut draw: impl FnMut(Id, Rectangle<i32, Physical>)) {
        let Some(Drag::Item { alignment, .. } | Drag::Resize { alignment, .. }) = &self.space.drag
        else {
            return;
        };
        let Some(renderer) = &self.terminal_renderer else {
            return;
        };
        let (cw, ch) = renderer.cell_pixel_size();
        let cells = [cw as f64, ch as f64];
        let origin = [self.space.x.floor(), self.space.y.floor()];
        let extent = [self.output_size.0 as i32, self.output_size.1 as i32];
        for (axis, line) in alignment.lines.iter().enumerate() {
            let (Some(line), Some(id)) = (line, &alignment.ids[axis]) else {
                continue;
            };
            let other = 1 - axis;
            let pixel = |i: usize, n: f64| ((n - origin[i]) * cells[i]).round() as i32;
            let at = pixel(axis, line.at);
            let from = pixel(other, line.span[0]).max(0);
            let to = pixel(other, line.span[1]).min(extent[other]);
            if at < 0 || at >= extent[axis] || to <= from {
                continue;
            }
            let (pos, size) = if axis == 0 {
                ((at, from), (1, to - from))
            } else {
                ((from, at), (to - from, 1))
            };
            draw(id.clone(), Rectangle::new(pos.into(), size.into()));
        }
    }
}

impl Alignment {
    fn snap(&self, axis: usize, delta: f64, resizing: bool) -> (f64, Option<Line>) {
        let [lo, hi] = self.bounds[axis];
        // Pure horizontal movement must never shift a pane vertically (and
        // vice versa), even when several grid cells fit inside the snap radius.
        let mut best = if delta.round() == 0. {
            0.
        } else {
            6. / self.cell[axis]
        };
        let mut result = delta.round();
        let mut line = None;
        for rect in &self.peers {
            let [a, b] = rect[axis];
            let mut consider = |moving: f64, fixed: f64| {
                let shift = fixed - moving;
                let distance = (shift - delta).abs();
                // Odd and even widths cannot share a center on an integer grid.
                if distance > best
                    || shift.fract() != 0.
                    || (resizing && hi - lo + shift < [8., 4.][axis])
                {
                    return;
                }
                if distance == best && line.is_some() {
                    return;
                }
                best = distance;
                result = shift;
                line = Some(Line {
                    at: fixed,
                    span: rect[1 - axis],
                });
            };
            consider(hi, b);
            consider(hi, a);
            let gap = [2., 1.][axis];
            consider(hi, a - gap);
            if !resizing {
                consider(lo, b + gap);
            }
            if !resizing {
                consider(lo, a);
                consider(lo, b);
                consider((hi + lo) / 2., (a + b) / 2.);
            }
        }
        (result, line)
    }

    /// Return incremental movement for a translation, absolute size delta for a resize.
    pub(in crate::compositor::state) fn update(
        &mut self,
        point: Point,
        resizing: bool,
        bypass: bool,
    ) -> (Point, bool) {
        let raw = [point.0 - self.start.0, point.1 - self.start.1];
        let mut delta = raw.map(f64::round);
        let mut lines = [None; 2];
        if !bypass && (delta != [0., 0.] || self.offset != (0., 0.)) {
            for axis in 0..2 {
                (delta[axis], lines[axis]) = self.snap(axis, raw[axis], resizing);
            }
            for (axis, line) in lines.iter_mut().enumerate() {
                if let Some(line) = line {
                    self.ids[axis].get_or_insert_with(Id::new);
                    let i = 1 - axis;
                    let [lo, hi] = self.bounds[i];
                    line.span[0] = line.span[0].min(if resizing { lo } else { lo + delta[i] });
                    line.span[1] = line.span[1].max(hi + delta[i]);
                }
            }
        }
        let redraw = self.lines != lines;
        self.lines = lines;
        let old = self.offset;
        self.offset = (delta[0], delta[1]);
        let change = if resizing {
            self.offset
        } else {
            (delta[0] - old.0, delta[1] - old.1)
        };
        (change, redraw)
    }

    pub(in crate::compositor::state) fn offset(&self) -> Point {
        self.offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grab() -> Alignment {
        Alignment {
            start: (1., 2.),
            bounds: [[-20., 0.], [0., 10.]],
            peers: vec![[[4., 24.], [2., 12.]]],
            cell: [6., 10.],
            offset: (0., 0.),
            lines: [None; 2],
            ids: [None, None],
        }
    }

    #[test]
    fn snaps_both_axes_and_releases_without_drift() {
        let mut drag = grab();
        assert_eq!(drag.update((4.1, 3.55), false, false).0, (4., 2.));
        assert_eq!(drag.lines[0].unwrap().span, [2., 12.]);
        assert_eq!(drag.update((4.1, 3.55), false, true).0, (-1., 0.));
        assert!(drag.lines.iter().all(Option::is_none));
        assert_eq!(drag.update((1., 2.), false, false).0, (-3., -2.));
        assert_eq!(drag.offset(), (0., 0.));
    }

    #[test]
    fn moving_along_one_axis_does_not_snap_the_other_at_minimum_zoom() {
        let mut drag = grab();
        drag.cell = [3., 6.];
        drag.peers[0][0] = [1., 21.];
        assert_eq!(drag.update((1., 4.), false, false).0, (0., 2.));
        assert!(drag.lines[0].is_none());
        let id = drag.ids[1].clone().unwrap();
        drag.update((1., 5.), false, false);
        assert_eq!(drag.ids[1].as_ref(), Some(&id));
    }

    #[test]
    fn centers_respect_cell_parity_and_resizing_uses_far_edges_only() {
        let mut drag = grab();
        drag.peers[0][0] = [10., 20.];
        assert_eq!(drag.snap(0, 24.2, false).0, 25.);
        assert!(drag.snap(0, 24.2, true).1.is_none());
        drag.peers[0][0] = [10., 21.];
        assert!(drag.snap(0, 25.5, false).1.is_none());
        assert_eq!(drag.update((21.25, 4.), true, false).0, (21., 2.));
        assert_eq!(drag.update((21.25, 4.), true, false).0, (21., 2.));
    }
}
