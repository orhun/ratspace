//! Bound the first layout before spawning a tool. Measure changed frames only
//! for list-like tools, never a terminal, image, editor or imported frame.
use super::{HEIGHT, PaneId, State, Target, WIDTH};

pub(in crate::compositor::state) fn preferred(name: &str) -> (u16, u16) {
    match name {
        "watcher" => (46, 15),
        "runner" => (54, 18),
        "costs" | "worktrees" | "ports" => (52, 16),
        "processes" | "explorer" | "diff" => (62, 22),
        "notifications" | "clipboard" | "snapshots" => (54, 17),
        "remotes" | "sessions" => (64, 18),
        "voice" => (58, 16),
        "window-capture" => (54, 17),
        _ => (WIDTH, HEIGHT),
    }
}

pub(in crate::compositor::state) fn popup(name: &str, cells: (u16, u16)) -> (u16, u16) {
    let (w, h) = preferred(name);
    if (w, h) == (WIDTH, HEIGHT) {
        cells
    } else {
        (cells.0.min(w + 6), cells.1.min(h + 2))
    }
}

pub(super) struct Fit {
    limit: u16,
    measured: bool,
}
impl Fit {
    pub fn new(limit: u16) -> Self {
        Self {
            limit,
            measured: false,
        }
    }
}

impl State {
    pub(in crate::compositor::state) fn fit_component_output(&mut self, id: PaneId) -> bool {
        if self.space.drag.is_some()
            || self.space.transition.is_some()
            || self.space.collapsed.contains(&id)
        {
            return false;
        }
        let Some(fit) = self.space.fit.get_mut(&id) else {
            return false;
        };
        let Some(pane) = self.multiplexer.as_ref().and_then(|m| m.pane(id)) else {
            return false;
        };
        let Some(buf) = pane.component_frame() else {
            return false;
        };
        let Some(index) = self
            .space
            .items
            .iter()
            .position(|p| p.target == Target::Terminal(id))
        else {
            return false;
        };
        let tile = &self.space.items[index];
        let (w, h) = (usize::from(buf.area.width), buf.area.height);
        if w == 0 || h < 4 || (fit.measured && tile.height >= fit.limit) {
            return false;
        }
        // Ignore the fixed shortcut row and decorative stars. Keep breathing
        // room under the last occupied line and grow in steps as output arrives.
        let used = buf
            .content
            .chunks_exact(w)
            .take(usize::from(h - 1))
            .rposition(|row| {
                row.iter()
                    .any(|c| !matches!(c.symbol(), " " | "·" | "." | "✦" | "⋆" | "✧" | "*"))
            })
            .map_or(0, |i| i as u16 + 1);
        let margin = tile.height.saturating_sub(h);
        let wanted = (used + margin + 2).max(9).min(fit.limit);
        let next = if !fit.measured {
            wanted
        } else if wanted > tile.height {
            tile.height.saturating_add(4).min(fit.limit)
        } else {
            return false;
        };
        fit.measured = true;
        if next == tile.height {
            return false;
        }
        if next > tile.height
            && self.space.items.iter().any(|other| {
                other.y >= tile.y + f64::from(tile.height)
                    && other.y < tile.y + f64::from(next)
                    && other.x < tile.x + f64::from(tile.width)
                    && other.x + f64::from(other.width) > tile.x
            })
        {
            return false;
        }
        self.space.items[index].height = next;
        true
    }
}
