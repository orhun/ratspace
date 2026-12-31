//! Pack workflows into tabs and tabs into rows without changing the split trees.
use super::{Animation, PaneId, State, Target, placement};
use anyhow::Result;
use ratatui::layout::Rect;
use rustc_hash::FxHashMap;
use std::time::Instant;

#[derive(Default)]
struct Block {
    width: f64,
    height: f64,
    panes: Vec<(PaneId, (f64, f64))>,
}

impl Block {
    fn pane(id: PaneId, rect: Rect) -> Self {
        Self {
            width: rect.width.into(),
            height: rect.height.into(),
            panes: vec![(id, (0., 0.))],
        }
    }

    fn place(&mut self, other: Self, x: f64, y: f64) {
        self.width = self.width.max(x + other.width);
        self.height = self.height.max(y + other.height);
        self.panes.extend(
            other
                .panes
                .into_iter()
                .map(|(id, (u, v))| (id, (x + u, y + v))),
        );
    }
}

// Use the screen's aspect in cells, not pixels. Try nearby row widths so
// rounding to whole panes doesn't leave an almost empty last row.
fn pack(mut blocks: Vec<Block>, aspect: f64, (gx, gy): (f64, f64)) -> Block {
    if blocks.len() <= 1 {
        return blocks.pop().unwrap_or_default();
    }
    let area: f64 = blocks
        .iter()
        .map(|b| (b.width + gx) * (b.height + gy))
        .sum();
    let ideal = (area * aspect).sqrt();
    let layout = |limit: f64| {
        let (mut x, mut y, mut width, mut bottom) = (0., 0., 0_f64, 0_f64);
        let mut points = Vec::with_capacity(blocks.len());
        for b in &blocks {
            if x > 0. && x + b.width > limit {
                x = 0.;
                y = bottom + gy;
            }
            points.push((x, y));
            width = width.max(x + b.width);
            bottom = bottom.max(y + b.height);
            x += b.width + gx;
        }
        (width.max(bottom * aspect), points)
    };
    let (_, positions) = [1., 1.25, 0.75, 1.5]
        .into_iter()
        .map(|factor| layout(ideal * factor))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap();
    let mut result = Block::default();
    for (block, (x, y)) in blocks.into_iter().zip(positions) {
        result.place(block, x, y);
    }
    result
}

fn workflow(mut panes: Vec<(PaneId, Rect)>, edges: &[(PaneId, PaneId)], aspect: f64) -> Block {
    if let [(id, rect)] = panes.as_slice() {
        return Block::pane(*id, *rect);
    }
    // Use the same input-to-output order as newly opened components. Cycles
    // and snapshots containing unrelated panes fall back to compact rows.
    if !placement::columns(&mut panes, edges) {
        return pack(
            panes
                .into_iter()
                .map(|(id, r)| Block::pane(id, r))
                .collect(),
            aspect,
            (6., 3.),
        );
    }
    let mut result = Block::default();
    for (id, r) in panes {
        result.place(Block::pane(id, r), r.x.into(), r.y.into());
    }
    result
}

impl State {
    pub(in crate::compositor::state) fn organize_space(&mut self) -> Result<()> {
        if !self.space.visible || self.space.drag.is_some() {
            return Ok(());
        }
        self.finish_space_animations()?;
        if !self.space.visible {
            return Ok(());
        }
        let Some(mux) = &self.multiplexer else {
            return Ok(());
        };
        let (cols, rows) = self.space.layout_size;
        let aspect = f64::from(cols.max(1)) / f64::from(rows.max(1));
        let mut sizes: FxHashMap<_, _> = self
            .space
            .items
            .iter()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                Some((id, Rect::new(0, 0, item.width, item.height)))
            })
            .collect();

        // Walk each connected group once. Snapshot members travel together,
        // even when a selection spanned multiple tabs.
        let tabs: Vec<_> = mux.tab_info().collect();
        let mut owners = FxHashMap::default();
        for tab in &tabs {
            for id in &tab.panes {
                owners.entry(*id).or_insert(tab.index);
            }
        }
        let mut neighbors = FxHashMap::<_, Vec<_>>::default();
        let mut outputs = FxHashMap::<_, Vec<_>>::default();
        for (a, b) in mux.panes().flat_map(|(id, p)| p.links(id)) {
            if sizes.contains_key(&a) && sizes.contains_key(&b) && owners.get(&a) == owners.get(&b)
            {
                neighbors.entry(a).or_default().push(b);
                neighbors.entry(b).or_default().push(a);
                outputs.entry(a).or_default().push(b);
            }
        }
        for frame in &self.space.frames {
            for pair in frame.panes.windows(2) {
                neighbors.entry(pair[0]).or_default().push(pair[1]);
                neighbors.entry(pair[1]).or_default().push(pair[0]);
            }
        }
        let mut layouts = Vec::new();
        for tab in tabs {
            let mut groups = Vec::new();
            for root in tab.panes {
                if !sizes.contains_key(&root) {
                    continue;
                }
                let mut stack = vec![root];
                let mut panes = Vec::new();
                let mut edges = Vec::new();
                while let Some(id) = stack.pop() {
                    let Some(rect) = sizes.remove(&id) else {
                        continue;
                    };
                    panes.push((id, rect));
                    if let Some(next) = neighbors.get(&id) {
                        stack.extend_from_slice(next);
                    }
                    if let Some(children) = outputs.get(&id) {
                        edges.extend(children.iter().map(|&child| (id, child)));
                    }
                }
                panes.sort_unstable_by_key(|(id, _)| *id);
                groups.push(workflow(panes, &edges, aspect));
            }
            if !groups.is_empty() {
                layouts.push(pack(groups, aspect, (10., 5.)));
            }
        }
        let layout = pack(layouts, aspect, (18., 9.));
        if layout.panes.is_empty() {
            return Ok(());
        }
        let positions: FxHashMap<_, _> = layout.panes.into_iter().collect();
        let mut changed = false;
        for item in &mut self.space.items {
            let id = match &item.target {
                Target::Terminal(id) => *id,
                Target::App(surface) => {
                    let Some((_, id)) = self.window_panes.iter().find(|(s, _)| s == surface) else {
                        continue;
                    };
                    *id
                }
            };
            if let Some(&(x, y)) = positions.get(&id) {
                changed |= (item.x, item.y) != (x, y);
                item.from = (item.x, item.y, item.width, item.height);
                (item.x, item.y) = (x, y);
                item.moved = true;
            }
        }
        self.cancel_link();
        self.space.guides = Default::default();
        self.space.resize_anchor = None;
        self.reset_space_camera(true)?;
        if changed {
            // Keep the viewport and panes in step even after a long pan.
            let clock = Animation::new(Instant::now(), self.animations.space);
            if let Some(camera) = &mut self.space.camera_animation {
                camera.clock = clock;
            }
            self.space.transition = Some((clock, false));
            self.schedule_save();
        }
        self.animate_space()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_and_mixed_sizes_pack_without_overlap() {
        let [a, b, c, d] = [1, 2, 3, 4].map(|i| PaneId::from_external(i).unwrap());
        let panes = [(a, 80, 40), (b, 30, 10), (c, 140, 20), (d, 24, 64)];
        let cycle = workflow(
            panes[..2]
                .iter()
                .map(|&(id, w, h)| (id, Rect::new(0, 0, w, h)))
                .collect(),
            &[(a, b), (b, a)],
            3.,
        );
        let layout = pack(
            vec![
                cycle,
                Block::pane(c, Rect::new(0, 0, 140, 20)),
                Block::pane(d, Rect::new(0, 0, 24, 64)),
            ],
            3.,
            (10., 5.),
        );
        assert_eq!(layout.panes.len(), panes.len());
        let positions: FxHashMap<_, _> = layout.panes.into_iter().collect();
        for (i, &(id, w, h)) in panes.iter().enumerate() {
            let (x, y) = positions[&id];
            for &(other, width, height) in &panes[..i] {
                let (u, v) = positions[&other];
                assert!(
                    x + f64::from(w) < u
                        || u + f64::from(width) < x
                        || y + f64::from(h) < v
                        || v + f64::from(height) < y
                );
            }
        }
    }
}
