//! Find a slot only when opening a pane. Never move a user's existing arrangement.
use super::{PaneId, Space, SpaceItem, State, Target};
use ratatui::layout::Rect;
use rustc_hash::FxHashMap;

/// Lay out a workflow from the multiplexer in reading order. An unrelated
/// split or popup keeps the user's existing arrangement. This runs on
/// layout changes only, and saved Space positions still win.
pub(super) fn workflow(mux: &super::Multiplexer, tab: usize, panes: &mut [(PaneId, Rect)]) -> bool {
    if panes.len() < 2
        || !panes
            .iter()
            .any(|(id, _)| mux.pane(*id).is_some_and(|p| p.data_scope().is_some()))
        || mux.tab_has_floating(tab)
    {
        return false;
    }
    let edges = panes
        .iter()
        .flat_map(|(id, _)| {
            mux.pane(*id)
                .into_iter()
                .flat_map(move |p| p.sources.iter().map(move |&s| (s, *id)))
        })
        .collect::<Vec<_>>();
    columns(panes, &edges)
}

pub(super) fn columns(panes: &mut [(PaneId, Rect)], edges: &[(PaneId, PaneId)]) -> bool {
    if edges.is_empty() {
        return false;
    }
    let index: FxHashMap<_, _> = panes
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (*id, i))
        .collect();
    let mut incoming = vec![0usize; panes.len()];
    let mut children = vec![Vec::new(); panes.len()];
    for (a, b) in edges {
        if let (Some(&source), Some(&target)) = (index.get(a), index.get(b)) {
            children[source].push(target);
            incoming[target] += 1;
        }
    }
    let mut levels = vec![0usize; panes.len()];
    let mut ready = Vec::new();
    for (i, &n) in incoming.iter().enumerate() {
        if n == 0 {
            if children[i].is_empty() {
                return false;
            }
            ready.push(i);
        }
    }
    let mut visited = 0;
    while let Some(i) = ready.pop() {
        visited += 1;
        for &child in &children[i] {
            levels[child] = levels[child].max(levels[i] + 1);
            incoming[child] -= 1;
            if incoming[child] == 0 {
                ready.push(child);
            }
        }
    }
    if visited != panes.len() {
        return false;
    }
    let mut sizes = vec![(0u32, 0u32); levels.iter().copied().max().unwrap_or(0) + 1];
    for ((_, rect), &level) in panes.iter().zip(&levels) {
        let size = &mut sizes[level];
        size.0 = size.0.max(u32::from(rect.width));
        size.1 += u32::from(rect.height) + 3;
    }
    let height = sizes.iter().map(|&(_, h)| h).max().unwrap_or(0);
    let mut x = 0;
    for size in &mut sizes {
        let (w, h) = *size;
        *size = (x, (height - h) / 2);
        x += w + 6;
    }
    if x > u16::MAX as u32 || height > u16::MAX as u32 {
        return false;
    }
    for ((_, rect), level) in panes.iter_mut().zip(levels) {
        let (x, y) = &mut sizes[level];
        (rect.x, rect.y) = (*x as u16, *y as u16);
        *y += u32::from(rect.height) + 3;
    }
    true
}

impl Space {
    pub(super) fn vacant_slot(
        &self,
        id: PaneId,
        anchor: (f64, f64),
        (w, h): (f64, f64),
        parent: Option<&SpaceItem>,
    ) -> (f64, f64) {
        let obstacles = self
            .items
            .iter()
            .filter(|p| matches!(p.target,Target::Terminal(i) if i!=id));
        let (x, y) = (anchor.0.round(), anchor.1.round());
        let free = |x: f64, y: f64| {
            !obstacles.clone().any(|p| {
                x < p.x + f64::from(p.width) + 2.
                    && x + w + 2. > p.x
                    && y < p.y + f64::from(p.height) + 1.
                    && y + h + 1. > p.y
            })
        };
        if free(x, y) {
            return (x, y);
        }
        if let Some(p) = parent {
            // Prefer a forward flow. Fan out below the first child before going upstream.
            for (u, v) in [
                (p.x, p.y + f64::from(p.height) + 3.),
                (x, y + h + 3.),
                (p.x, p.y - h - 3.),
                (p.x - w - 6., y),
            ] {
                let (u, v) = (u.round(), v.round());
                if free(u, v) {
                    return (u, v);
                }
            }
        }
        // Stay near the selected pane even if its direct neighbors are taken.
        // Bound the search before falling back to the sorted sweep.
        if parent.is_some() {
            for ring in 1..=3 {
                for (i, j) in [
                    (0, -ring),
                    (ring, 0),
                    (ring, ring),
                    (-ring, ring),
                    (-ring, -ring),
                ] {
                    let u = x + f64::from(i) * (w + 6.);
                    let v = y + f64::from(j) * (h + 3.);
                    if free(u, v) {
                        return (u, v);
                    }
                }
            }
        }
        // Sweep one row on crowded canvases. Always terminates, even with no
        // free space inside the viewport.
        let mut row: Vec<_> = obstacles
            .filter(|p| y < p.y + f64::from(p.height) + 1. && y + h + 1. > p.y)
            .collect();
        row.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
        let mut slot = x;
        for p in row {
            if slot + w + 2. <= p.x {
                break;
            }
            if slot < p.x + f64::from(p.width) + 2. {
                slot = (p.x + f64::from(p.width) + 6.).ceil();
            }
        }
        (slot, y)
    }
}

impl State {
    // Pan the shortest distance required. Never zoom the rest of the workspace
    // when a new pane fits at the current scale.
    pub(super) fn reveal_placement(&mut self, x: f64, y: f64, w: u16, h: u16) {
        let Some(renderer) = self.terminal_renderer.as_ref() else {
            return;
        };
        let font = renderer.font_size();
        let (cols, rows) = self.terminal_size();
        let reveal = |start: f64, point: f64, size: u16, view: u16, margin: f64| {
            let span = f64::from(view);
            let low = point + f64::from(size) + margin - span;
            let high = point - margin;
            if low <= high {
                start.clamp(low, high)
            } else {
                high
            }
        };
        let left = reveal(self.space.x, x, w, cols, 2.);
        let top = reveal(self.space.y, y, h, rows, 1.);
        if (left, top) != (self.space.x, self.space.y) {
            self.animate_space_camera(
                (left, top, left + f64::from(cols), top + f64::from(rows)),
                font,
                self.animations.camera,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn branches_align_and_joins_follow_the_last_input() {
        let [a, b, c, d] = [1, 2, 3, 4].map(|i| PaneId::from_external(i).unwrap());
        let mut panes = [a, b, c, d].map(|id| (id, Rect::new(0, 0, 20, 6)));
        assert!(!columns(&mut panes, &[(a, b)]));
        assert!(columns(&mut panes, &[(a, b), (a, c), (c, d), (b, d)]));
        let [first, second, third, last] = panes.map(|(_, r)| r);
        assert!(first.right() < second.left() && third.right() < last.left());
        assert_eq!(second.x, third.x);
        assert!(second.bottom() < third.top());
        assert_eq!(first.y, last.y);
    }

    #[test]
    fn branches_avoid_siblings_and_full_viewports() {
        let mut space = Space::default();
        let id = |i| PaneId::from_external(i).unwrap();
        for i in 1..=32 {
            let source = space.items.first();
            let (x, y) = space.vacant_slot(
                id(i),
                (if i == 1 { 0. } else { 70. }, 0.),
                (64., 20.),
                source,
            );
            if i == 2 {
                assert_eq!((x, y), (70., 0.));
            }
            if i == 3 {
                assert_eq!((x, y), (0., 23.));
            }
            assert!(
                space
                    .items
                    .iter()
                    .all(|p| (x - p.x).abs() >= 66. || (y - p.y).abs() >= 21.)
            );
            space.items.push(SpaceItem {
                target: Target::Terminal(id(i)),
                x,
                y,
                width: 64,
                height: 20,
                from: (x, y, 64, 20),
                moved: true,
            });
        }
    }
}
