//! Temporary Space selection. Never create a snapshot or mutate tab membership.
use super::{Drag, PaneId, Space, State, Target};
use smithay::{
    backend::renderer::element::Id,
    utils::{Physical, Rectangle},
};

type Point = (f64, f64);
type Pixels = Rectangle<i32, Physical>;

#[derive(Default)]
pub(in crate::compositor::state) struct Marquee {
    pub(in crate::compositor::state) panes: Vec<PaneId>,
    // Reuse render element identities so a stationary outline causes no damage.
    edges: Vec<[Id; 4]>,
}

impl Space {
    pub(in crate::compositor::state) fn select_rect(&mut self, start: Point, end: Point) {
        let (x0, y0) = (start.0.min(end.0), start.1.min(end.1));
        let (x1, y1) = (start.0.max(end.0), start.1.max(end.1));
        self.marquee.panes.clear();
        let now = std::time::Instant::now();
        for item in &self.items {
            let Target::Terminal(id) = item.target else {
                continue;
            };
            let (x, y, w, h) = self.geometry_at(item, now);
            let (x, y) = (x.floor(), y.floor());
            if x < x1 && x + f64::from(w) > x0 && y < y1 && y + f64::from(h) > y0 {
                self.marquee.panes.push(id);
            }
        }
        self.marquee.panes.sort_unstable();
        if self.marquee.edges.len() < self.marquee.panes.len() {
            self.marquee
                .edges
                .resize_with(self.marquee.panes.len(), || {
                    std::array::from_fn(|_| Id::new())
                });
        }
    }

    pub(in crate::compositor::state) fn in_marquee(&self, id: PaneId) -> bool {
        !self.marquee.panes.is_empty() && self.marquee.panes.binary_search(&id).is_ok()
    }
}

impl State {
    pub(in crate::compositor::state) fn clear_marquee(&mut self) -> bool {
        if matches!(self.space.drag, Some(Drag::Marquee { .. })) {
            self.space.drag = None;
        } else if let Some(Drag::Item {
            group, alignment, ..
        }) = &self.space.drag
            && !group.is_empty()
        {
            let (dx, dy) = alignment.offset();
            self.space.drag = None;
            let ids = std::mem::take(&mut self.space.marquee.panes);
            if (dx, dy) != (0., 0.)
                && self.move_space_panes(&ids, (-dx, -dy))
                && let Err(error) = self.update_space_placements(false)
            {
                self.stop_with_error(error.context("cancel group move"));
            }
        } else if self.space.marquee.panes.is_empty() {
            return false;
        }
        self.space.marquee = Marquee::default();
        self.request_redraw();
        true
    }

    pub(crate) fn marquee_outline(&self, scale: f64) -> Option<Pixels> {
        let Some(Drag::Marquee { start, end }) = &self.space.drag else {
            return None;
        };
        let px = |n: f64| (n * scale).round() as i32;
        Some(Rectangle::new(
            (px(start.0.min(end.0)), px(start.1.min(end.1))).into(),
            (
                px((start.0 - end.0).abs()).max(1),
                px((start.1 - end.1).abs()).max(1),
            )
                .into(),
        ))
    }

    pub(crate) fn selection_edges(&self, mut draw: impl FnMut(Id, Pixels)) {
        let space = &self.space;
        if space.marquee.panes.is_empty() {
            return;
        }
        let Some(renderer) = &self.terminal_renderer else {
            return;
        };
        let (cw, ch) = renderer.cell_pixel_size();
        let (cw, ch) = (cw as i32, ch as i32);
        let screen =
            Pixels::from_size((self.output_size.0 as i32, self.output_size.1 as i32).into());
        let now = std::time::Instant::now();
        for item in &space.items {
            let Target::Terminal(id) = item.target else {
                continue;
            };
            let Ok(i) = space.marquee.panes.binary_search(&id) else {
                continue;
            };
            let (x, y, w, h) = space.geometry_at(item, now);
            let x = (x.floor() - space.x.floor()) * f64::from(cw);
            let y = (y.floor() - space.y.floor()) * f64::from(ch);
            let w = i32::from(w) * cw;
            let h = i32::from(h) * ch;
            if x > f64::from(screen.size.w)
                || y > f64::from(screen.size.h)
                || x < -f64::from(w)
                || y < -f64::from(h)
            {
                continue;
            }
            let (x, y) = (x as i32, y as i32);
            for (id, (left, top, width, height)) in space.marquee.edges[i].iter().zip([
                (x, y, w, 2),
                (x, y, 2, h),
                (x + w - 2, y, 2, h),
                (x, y + h - 2, w, 2),
            ]) {
                if let Some(rect) =
                    screen.intersection(Pixels::new((left, top).into(), (width, height).into()))
                {
                    draw(id.clone(), rect);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::state::space::SpaceItem;
    #[test]
    fn reversed_selection_respects_folded_panes_and_negative_coordinates() {
        let mut space = Space::default();
        for n in [3, 2, 1] {
            space.items.push(SpaceItem {
                target: Target::Terminal(PaneId::from_external(n).unwrap()),
                x: -18. + (n as f64) * 10.,
                y: -2.,
                width: 8,
                height: 10,
                from: (0., 0., 8, 10),
                moved: false,
            });
        }
        let id = |n| PaneId::from_external(n).unwrap();
        space.collapsed.insert(id(2));
        space.select_rect((13., 4.), (-1., 0.));
        assert_eq!(space.marquee.panes, [id(1), id(3)]);
        space.select_rect((0., -2.), (12., 0.));
        assert_eq!(space.marquee.panes, [id(2)]);
        space.forget(&Target::Terminal(id(2)));
        assert!(space.marquee.panes.is_empty());
    }
}
