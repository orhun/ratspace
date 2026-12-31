//! Navigation is calculated on demand. No grid index to update during drags.
use super::{PaneId, State, Target};
use crate::multiplexer::SplitAxis;

type Rect = (f64, f64, f64, f64);

fn distance(a: Rect, b: Rect, vertical: bool, direction: f64) -> Option<f64> {
    let axes = |(x, y, w, h): Rect| if vertical { (y, h, x, w) } else { (x, w, y, h) };
    let (u, w, v, h) = axes(a);
    let (x, width, y, height) = axes(b);
    let forward = ((x + width / 2.) - (u + w / 2.)) * direction;
    if forward <= 0. {
        return None;
    }
    let across = ((y + height / 2.) - (v + h / 2.)).abs();
    let gap = (across - (h + height) / 2.).max(0.);
    // Favor facing edges, but allow a nearby diagonal to beat a distant row.
    Some((forward - (width + w) / 2.).max(0.) + gap * 3. + across * 0.25 + forward * 0.1)
}

impl State {
    pub(in crate::compositor::state) fn space_overview(&self) -> bool {
        self.space.visible
            && self
                .terminal_renderer
                .as_ref()
                .is_some_and(|r| r.font_size() < self.space.mux_font_size * 0.5)
    }

    pub(in crate::compositor::state) fn space_neighbor(
        &self,
        axis: SplitAxis,
        delta: i16,
    ) -> Option<PaneId> {
        let mux = self.multiplexer.as_ref()?;
        let root = mux.active_pane_id();
        let rect = |item: &super::SpaceItem| {
            (
                item.x,
                item.y,
                f64::from(item.width),
                f64::from(item.height),
            )
        };
        let origin = rect(self.space.item(&Target::Terminal(root))?);
        self.space
            .items
            .iter()
            .rev()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                if id == root || self.closing_panes.contains(&id) {
                    return None;
                }
                let score = distance(
                    origin,
                    rect(item),
                    matches!(axis, SplitAxis::TopBottom),
                    f64::from(delta),
                )?;
                Some((score, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spatial_focus_prefers_facing_edges() {
        let a = (0., 0., 12., 6.);
        let b = (14., 0., 12., 6.);
        let c = (14., 9., 12., 6.);
        assert!(distance(a, b, false, 1.).unwrap() < distance(a, c, false, 1.).unwrap());
        assert_eq!(distance(a, b, false, -1.), None);
        assert!(distance(c, b, true, -1.).is_some());
    }
}
