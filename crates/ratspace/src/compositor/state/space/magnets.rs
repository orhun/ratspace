//! Two columns or one row form a deliberate seam. The ordinary six-by-three
//! workflow gutter stays loose. Compute membership once, on pointer down.
use super::{PaneId, Space, SpaceItem, Target};

mod badge;

fn bounds(item: &SpaceItem) -> Rect {
    let (x, y) = (item.x.floor() as i64, item.y.floor() as i64);
    [
        (x, x + i64::from(item.width)),
        (y, y + i64::from(item.height)),
    ]
}

pub(super) use badge::Hint;

type Rect = [(i64, i64); 2];

fn touches(a: Rect, b: Rect, axis: usize) -> bool {
    let (a0, a1) = a[1 - axis];
    let (b0, b1) = b[1 - axis];
    b[axis].0 - a[axis].1 == [2, 1][axis] && a0 < b1 && b0 < a1
}

impl Space {
    pub(in crate::compositor::state) fn magnets(
        &self,
        root: Option<PaneId>,
        axis: Option<usize>,
    ) -> Vec<PaneId> {
        let Some(id) = root else { return Vec::new() };
        let mut panes: Vec<_> = self
            .items
            .iter()
            .filter_map(|i| {
                let Target::Terminal(p) = i.target else {
                    return None;
                };
                Some((p, bounds(i)))
            })
            .collect();
        let Some(index) = panes.iter().position(|p| p.0 == id) else {
            return Vec::new();
        };
        panes.swap(0, index);
        let mut n = 1;
        let mut i = 0;
        while i < n {
            let a = panes[i].1;
            let unseen = n..panes.len();
            for j in unseen {
                let b = panes[j].1;
                let neighbor = match axis {
                    Some(k) => touches(a, b, k),
                    None => (0..2).any(|k| touches(a, b, k) || touches(b, a, k)),
                };
                if neighbor {
                    panes.swap(n, j);
                    n += 1;
                }
            }
            i += 1;
        }
        if n == 1 {
            return Vec::new();
        }
        let mut result: Vec<_> = panes[usize::from(axis.is_some())..n]
            .iter()
            .map(|p| p.0)
            .collect();
        result.sort_unstable();
        result
    }
}

#[test]
fn seams_require_projected_overlap_and_explicit_gutter() {
    let a = [(0, 12), (0, 6)];
    assert!(touches(a, [(14, 26), (2, 8)], 0));
    assert!(!touches(a, [(14, 26), (6, 12)], 0));
    assert!(!touches(a, [(18, 30), (0, 6)], 0));
    assert!(touches(a, [(0, 12), (7, 13)], 1));
}
