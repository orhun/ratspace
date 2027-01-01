//! Space object placement and synchronization with multiplexer tabs.

use anyhow::{Context, Result};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

use super::super::State;
use super::{HEIGHT, SpaceItem, Target, WIDTH, spaced_tabs, tab_grid_position};
use crate::multiplexer::{Pane, PaneId, SplitAxis};

impl State {
    /// Change membership only on release. Passing over another group while
    /// dragging, or nudging a tile with the keyboard, must never move a tab.
    pub(in crate::compositor::state) fn drop_pane_in_space(
        &mut self,
        target: &Target,
        at: (f64, f64),
    ) -> Result<()> {
        let source = match target {
            Target::Terminal(id) => Some(*id),
            Target::App(s) => self.window_pane_id(s),
        };
        let (Some(id), Some(mux)) = (source, &self.multiplexer) else {
            return Ok(());
        };
        if mux.pinned(id) || mux.popup_size(id).is_some() {
            return Ok(());
        }
        let Some(tile) = self.space.item(&Target::Terminal(id)) else {
            return Ok(());
        };
        let group = mux.tab_for_pane(id);
        let mut clear = true;
        let mut destination = None;
        for other in self.space.items.iter().rev() {
            let Target::Terminal(neighbor) = other.target else {
                continue;
            };
            if id == neighbor || mux.popup_size(neighbor).is_some() {
                continue;
            }
            let end = (
                other.x + f64::from(other.width),
                other.y + f64::from(other.height),
            );
            if (other.x..end.0).contains(&at.0)
                && (other.y..end.1).contains(&at.1)
                && !mux.pinned(neighbor)
            {
                destination = Some(neighbor);
                break;
            }
            if tile.x < end.0 + 8.
                && tile.y < end.1 + 4.
                && tile.x + f64::from(tile.width) + 8. > other.x
                && tile.y + f64::from(tile.height) + 4. > other.y
            {
                clear = false;
            }
        }
        let mux = self.multiplexer.as_mut().unwrap();
        let changed = if let Some(other) = destination.filter(|p| mux.tab_for_pane(*p) != group) {
            mux.move_beside(id, other, SplitAxis::LeftRight)
        } else if clear && destination.is_none() && mux.active_tab_pane_ids().len() > 1 {
            mux.move_to_tab(
                id,
                mux.next_tab_number(),
                self.space.layout_size,
                self.output_size,
            )
        } else {
            false
        };
        if changed {
            mux.select_pane_anywhere(id);
            if destination.is_none() {
                // Keep the remaining tiles where the user left them. Expanding
                // the source group here could cover the newly detached pane.
                for item in &mut self.space.items {
                    if let Target::Terminal(pane) = item.target
                        && mux.tab_for_pane(pane) == group
                    {
                        item.moved = true;
                    }
                }
            } else {
                // Retile at the destination. An independent pane keeps its drop position.
                for item in &mut self.space.items {
                    if let Target::Terminal(pane) = item.target
                        && mux.tab_for_pane(pane) == mux.tab_for_pane(id)
                    {
                        item.moved = false;
                    }
                }
            }
            self.sync_space_layout();
            self.update_space_placements(true)?;
            self.follow_space_pane();
        } else {
            self.reorder_space_pane(target);
        }
        self.schedule_save();
        Ok(())
    }

    /// Reflect a space pane drop in its tab's multiplexer split tree.
    pub(in crate::compositor::state) fn reorder_space_pane(&mut self, target: &Target) {
        let source = match target {
            Target::Terminal(id) => Some(*id),
            Target::App(surface) => self.window_pane_id(surface),
        };
        let Some(source) = source else { return };
        let (cw, ch) = self.space_cell_size().unwrap_or((1.0, 1.0));
        let positions: Vec<_> = self
            .space
            .items
            .iter()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                Some((
                    id,
                    (item.x + f64::from(item.width) / 2.0) * cw,
                    (item.y + f64::from(item.height) / 2.0) * ch,
                ))
            })
            .collect();
        if let Some(mux) = &mut self.multiplexer {
            mux.reorder_space(source, &positions);
            mux.select_pane_anywhere(source);
        }
    }

    pub(in crate::compositor::state) fn space_create_terminal(
        &mut self,
        x: f64,
        y: f64,
    ) -> Result<()> {
        let (cw, ch) = self.space_cell_size().unwrap_or((1.0, 1.0));
        let nearest = self
            .space
            .items
            .iter()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                let dx = (item.x - x)
                    .max(x - item.x - f64::from(item.width))
                    .max(0.0);
                let dy = (item.y - y)
                    .max(y - item.y - f64::from(item.height))
                    .max(0.0);
                Some((id, (dx * cw).powi(2) + (dy * ch).powi(2)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id);
        if self.remote_space_terminal(nearest, x, y) {
            for item in &mut self.space.items {
                item.moved = true;
            }
            return Ok(());
        }
        let pane = Pane::new(
            WIDTH,
            HEIGHT,
            &self.host,
            self.multiplexer
                .as_ref()
                .context("multiplexer unavailable")?
                .next_pane_id(),
        )?;
        let mux = self
            .multiplexer
            .as_mut()
            .context("multiplexer unavailable")?;
        let empty = mux.active_tab_empty();
        if !empty && let Some(nearest) = nearest {
            mux.select_pane_anywhere(nearest);
        }
        let id = mux
            .split_active(pane, SplitAxis::LeftRight)
            .context("split terminal")?;
        for item in &mut self.space.items {
            item.moved = true;
        }
        self.sync_space_layout();
        self.place_space_terminal(id, x, y, !empty)
    }

    pub(in crate::compositor::state) fn place_space_terminal(
        &mut self,
        id: PaneId,
        x: f64,
        y: f64,
        reorder: bool,
    ) -> Result<()> {
        let target = Target::Terminal(id);
        let (side, _, _, _) = self.pane_style.space_content(WIDTH, HEIGHT);
        let (w, h) = (WIDTH + side * 2, HEIGHT + 1 + side);
        // A double-click explicitly places the top-left cell. Keep the camera
        // still even if the new pane overlaps a neighbor or extends offscreen.
        if let Some(item) = self
            .space
            .items
            .iter_mut()
            .find(|item| item.target == target)
        {
            item.x = x.floor();
            item.y = y.floor();
            item.width = w;
            item.height = h;
            item.moved = true;
        }
        if reorder {
            self.reorder_space_pane(&target);
        }
        self.space.selected = Some(target.clone());
        self.space_focus(Some(target));
        self.update_space_placements(true)?;
        self.request_redraw();
        Ok(())
    }

    /// Rejoin the destination group even if the pane had a pinned position.
    pub(in crate::compositor::state) fn relocate_space_pane(&mut self, pane: PaneId) {
        let Some(mux) = &self.multiplexer else { return };
        let focused = mux.active_pane_id() == pane;
        let group = mux.tab_for_pane(pane);
        if focused {
            self.space.drag = None;
            self.cancel_link();
            self.space.temporary_view = None;
        }
        let target = Target::Terminal(pane);
        self.space.items.retain(|item| item.target != target);
        self.sync_space_layout();
        self.space.terminal_entrances.remove(&pane);

        // A manually arranged tab may be far from its automatic grid position.
        // Place the incoming pane just beyond its right edge.
        let Some(mux) = &self.multiplexer else { return };
        let Some(item) = self.space.item(&target) else {
            return;
        };
        let others = self
            .space
            .items
            .iter()
            .filter(|other| matches!(other.target, Target::Terminal(id) if id != pane));
        let (mut x, y) = others
            .clone()
            .filter_map(|other| {
                let Target::Terminal(id) = other.target else {
                    return None;
                };
                (other.moved && mux.tab_for_pane(id) == group)
                    .then(|| (other.x + f64::from(other.width) + 6., other.y))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((item.x, item.y));

        // A pinned pane from another tab can occupy the new slot.
        let mut row: Vec<_> = others
            .filter(|other| {
                other.y < y + f64::from(item.height) && other.y + f64::from(other.height) > y
            })
            .collect();
        row.sort_unstable_by(|a, b| a.x.total_cmp(&b.x));
        for other in row {
            if x + f64::from(item.width) <= other.x {
                break;
            }
            let right = other.x + f64::from(other.width);
            if right > x {
                x = right + 6.;
            }
        }
        if (x, y) != (item.x, item.y) {
            self.move_space_item(&target, (x - item.x, y - item.y));
        }
        if focused {
            self.raise_space_pane(&target);
            self.follow_space_pane();
        }
    }

    /// Keep a keyboard-created pane inside the current viewport. Prefer free
    /// space next to its source, even when the source has been moved by hand.
    fn place_split(&mut self, parent: PaneId, id: PaneId) {
        let (cols, rows) = self.terminal_size();
        self.space.fit.remove(&id);
        if let Some((width, height)) = self.multiplexer.as_ref().and_then(|mux| mux.popup_size(id))
        {
            if let Some(item) = self
                .space
                .items
                .iter_mut()
                .find(|p| p.target == Target::Terminal(id))
            {
                item.width = width.min(cols);
                item.height = height.min(rows);
                item.x = self.space.x.round() + f64::from((cols - item.width) / 2);
                item.y = self.space.y.round() + f64::from((rows - item.height) / 2);
                item.moved = true;
            }
            return;
        }
        let name = self
            .multiplexer
            .as_ref()
            .and_then(|m| m.pane(id))
            .and_then(Pane::component_name);
        let (mut width, mut height) = name.map_or((WIDTH, HEIGHT), super::sizing::preferred);
        width = width.min(cols.saturating_sub(4)).max(1);
        height = height.min(rows.saturating_sub(2)).max(1);
        if matches!(
            name,
            Some(
                "watcher"
                    | "runner"
                    | "worktrees"
                    | "ports"
                    | "processes"
                    | "explorer"
                    | "clipboard"
            )
        ) {
            self.space.fit.insert(id, super::sizing::Fit::new(height));
        }
        let (w, h) = (f64::from(width), f64::from(height));
        let (left, top) = (self.space.x.ceil(), self.space.y.ceil());
        let right = left + f64::from(cols.saturating_sub(width + 1));
        let bottom = top + f64::from(rows.saturating_sub(height + 1));
        let center = ((left + right) * 0.5, (top + bottom) * 0.5);
        let parent = self.space.item(&Target::Terminal(parent)).filter(|item| {
            item.target != Target::Terminal(id)
                && item.x < left + f64::from(cols)
                && item.y < top + f64::from(rows)
                && item.x + f64::from(item.width) > left
                && item.y + f64::from(item.height) > top
        });
        let anchor = parent.map_or(center, |p| (p.x + f64::from(p.width) + 6., p.y));
        let (x, y) = self.space.vacant_slot(id, anchor, (w, h), parent);
        if let Some(item) = self
            .space
            .items
            .iter_mut()
            .find(|p| p.target == Target::Terminal(id))
        {
            (item.x, item.y, item.width, item.height) = (x, y, width, height);
            item.moved = true;
            self.reveal_placement(x, y, width, height);
        }
    }

    /// Refresh the overview after the multiplexer changes its tabs or splits.
    pub(in crate::compositor::state) fn sync_space_layout(&mut self) {
        if !self.space.visible {
            return;
        }
        if self.space.transition.is_some() {
            self.space.layout_dirty = true;
            return;
        }
        self.space.layout_dirty = false;
        let Some(mux) = &self.multiplexer else { return };
        let (cols, rows) = self.space.layout_size;
        let tabs = spaced_tabs(mux, ratatui::layout::Rect::new(0, 0, cols, rows));
        let group_width = tabs
            .iter()
            .flat_map(|(_, panes)| panes.iter())
            .map(|(_, rect)| rect.x.saturating_add(rect.width))
            .max()
            .unwrap_or(cols)
            .max(cols);
        let group_height = tabs
            .iter()
            .flat_map(|(_, panes)| panes.iter())
            .map(|(_, rect)| rect.y.saturating_add(rect.height))
            .max()
            .unwrap_or(rows)
            .max(rows);
        let tab_count = tabs.len().max(1);
        let grid_columns = (tab_count as f64).sqrt().ceil() as usize;
        let stride_x = f64::from(group_width) + 16.0;
        let stride_y = f64::from(group_height) + 8.0;
        // Keep the stacking order established by space clicks across layout refreshes.
        let order: rustc_hash::FxHashMap<_, _> = self
            .space
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.target.clone(), index))
            .collect();
        // A close must not expand the remaining splits over the outgoing
        // frames, especially when an entire component tree closes at once.
        let closing = !self.space.exits.is_empty()
            && tabs
                .iter()
                .flat_map(|(_, panes)| panes)
                .all(|(id, _)| order.contains_key(&Target::Terminal(*id)));
        // Split in the live group unless the user has left the grid or is
        // opening a tool with its own preferred dimensions.
        if let Some((parent, id)) = self.space.pending_split
            && mux.pane(id).is_some_and(|p| p.component_name().is_none())
            && mux.popup_size(id).is_none()
            && !self
                .space
                .item(&Target::Terminal(parent))
                .is_some_and(|item| item.moved)
        {
            self.space.pending_split = None;
        }
        let placing = self.space.pending_split.and_then(|(_, id)| {
            mux.popup_size(id)
                .is_none()
                .then(|| mux.tab_for_pane(id))
                .flatten()
        });
        let mut items = Vec::new();
        for (tab, panes) in tabs {
            let (base, base_y) =
                tab_grid_position(tab, tab_count, grid_columns, stride_x, stride_y);
            for (id, rect) in panes {
                let x = base + f64::from(rect.x);
                let y = base_y + f64::from(rect.y);
                let width = rect.width.max(1);
                let height = rect.height.max(1);
                let from = (x, y, width, height);
                for (surface, pane) in &self.window_panes {
                    if *pane == id {
                        items.push(SpaceItem {
                            target: Target::App(surface.clone()),
                            x,
                            y,
                            width,
                            height,
                            from,
                            moved: false,
                        });
                    }
                }
                items.push(SpaceItem {
                    target: Target::Terminal(id),
                    x,
                    y,
                    width,
                    height,
                    from,
                    moved: false,
                });
            }
        }
        for item in &mut items {
            if let Target::Terminal(id) = item.target
                && let Some(&index) = order.get(&item.target)
                && (self.space.items[index].moved
                    || closing
                    || placing.is_some_and(|group| mux.tab_for_pane(id) == Some(group)))
            {
                let old = &self.space.items[index];
                (item.x, item.y, item.width, item.height) = (old.x, old.y, old.width, old.height);
                item.moved =
                    old.moved || placing.is_some_and(|group| mux.tab_for_pane(id) == Some(group));
            }
        }
        for (surface, pane) in &self.window_panes {
            let geometry = items
                .iter()
                .find(|item| item.target == Target::Terminal(*pane))
                .map(|item| (item.x, item.y, item.width, item.height));
            if let Some((x, y, width, height)) = geometry
                && let Some(app) = items
                    .iter_mut()
                    .find(|item| item.target == Target::App(surface.clone()))
            {
                (app.x, app.y, app.width, app.height) = (x, y, width, height);
            }
        }
        let now = std::time::Instant::now();
        for item in &items {
            if let Target::Terminal(id) = item.target
                && !self.detached()
                && !self.animations.open.is_zero()
                && !order.contains_key(&item.target)
            {
                self.space
                    .terminal_entrances
                    .insert(id, super::Animation::new(now, self.animations.open));
            }
        }
        items.sort_by_key(|item| order.get(&item.target).copied().unwrap_or(usize::MAX));
        self.space.items = items;
        self.space.fit.retain(|id, _| mux.pane(*id).is_some());
        if let Some((parent, id)) = self.space.pending_split.take() {
            self.place_split(parent, id);
        }
        let items = &self.space.items;
        self.space.terminal_entrances.retain(|id, _| {
            items
                .iter()
                .any(|item| item.target == Target::Terminal(*id))
        });
    }

    pub(in crate::compositor::state) fn space_register_app(
        &mut self,
        surface: WlSurface,
        pane: PaneId,
    ) {
        let geometry = self
            .space
            .item(&Target::Terminal(pane))
            .map(|item| ((item.x, item.y, item.width, item.height), item.from));
        let (geometry, from) = geometry.unwrap_or_else(|| {
            let (side, _, _, _) = self.pane_style.space_content(WIDTH, HEIGHT);
            let geometry = (
                self.space.x + 4.0,
                self.space.y + 3.0,
                WIDTH + side * 2,
                HEIGHT + 1 + side,
            );
            (geometry, geometry)
        });
        self.space.items.push(SpaceItem {
            target: Target::App(surface.clone()),
            x: geometry.0,
            y: geometry.1,
            width: geometry.2,
            height: geometry.3,
            from,
            moved: true,
        });
    }
}
