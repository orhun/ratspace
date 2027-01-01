//! Entering, leaving, and animating the space overview.

use anyhow::{Context, Result};
use std::time::Instant;

use super::super::{Animation, State};
use super::{SpaceItem, Target, spaced_tabs, tab_grid_position};

type Bounds = (f64, f64, f64, f64);

/// Auto-fit nearby groups. Fitting every distant pane would make text
/// illegible and allocate a huge grid on HiDPI outputs. Users can still
/// zoom out further deliberately.
fn overview_bounds(world: Bounds, group: Bounds, focus: Bounds, size: (u16, u16)) -> Bounds {
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let fits = |b: Bounds| b.2 - b.0 <= 2.5 * w && b.3 - b.1 <= 2.5 * h;
    if fits(world) {
        return world;
    }
    let b = if fits(group) { group } else { focus };
    let axis = |min: f64, max: f64, start: f64, end: f64, span: f64| {
        let span = span.min(max - min);
        let x = ((start + end - span) * 0.5).max(min).min(max - span);
        (x, x + span)
    };
    let (x, right) = axis(world.0, world.2, b.0, b.2, 2. * w + 16.);
    let (y, bottom) = axis(world.1, world.3, b.1, b.3, 2. * h + 8.);
    (x, y, right, bottom)
}

fn intersects(
    (left, top): (f64, f64),
    (cols, rows): (u16, u16),
    (x, y, w, h): (f64, f64, u16, u16),
) -> bool {
    x < left + f64::from(cols)
        && y < top + f64::from(rows)
        && x + f64::from(w) > left
        && y + f64::from(h) > top
}

impl State {
    pub(in crate::compositor::state) fn ensure_overview(&mut self) -> bool {
        if self.idle() || self.space.transition.is_some_and(|(_, exiting)| exiting) {
            return false;
        }
        if !self.space.visible
            && let Err(e) = self.toggle_space(false)
        {
            self.stop_with_error(e);
            return false;
        }
        if self.space.transition.is_some()
            && let Err(e) = self.finish_space_animations()
        {
            self.stop_with_error(e);
            return false;
        }
        self.space.visible
    }

    pub(in crate::compositor::state) fn toggle_space(&mut self, fit_tab: bool) -> Result<()> {
        self.change_projection(fit_tab, false)
    }

    pub(super) fn change_projection(&mut self, fit_tab: bool, step: bool) -> Result<()> {
        self.space.motion = Default::default();
        if self.space.transition.is_some() {
            return Ok(());
        }
        self.stop_tour(false);
        self.exit_fullscreen()?;
        self.split_stroke = None;
        self.resize_drag = None;
        self.floating_exit = None;
        self.tab_transition = None;
        self.fullscreen_zoom = None;
        self.space.drag = None;
        self.space.magnet = None;
        self.space.marquee = Default::default();
        self.space.handle = None;
        self.space.widget_press = None;
        self.space.wire = None;
        self.space.guides = Default::default();
        self.space.last_header_click = None;
        self.space.snapshots = None;
        self.space.bookmark_menu = None;
        self.space.exits.clear();
        self.space.terminal_entrances.clear();
        self.space.last_entrance_frame = None;
        let entering = !self.space.visible;
        if entering {
            self.space.resize_anchor = None;
            let (screen_cols, screen_rows) = self.terminal_size();
            let area = self.work_area();
            let (mux_cols, mux_rows) = (area.width, area.height);
            self.space.layout_size = (mux_cols, mux_rows);
            let mux = self
                .multiplexer
                .as_ref()
                .context("multiplexer unavailable")?;
            let tabs = spaced_tabs(mux, ratatui::layout::Rect::new(0, 0, mux_cols, mux_rows));
            // Saved space geometry is valid only while its tab layout is unchanged.
            for (tab, panes) in &tabs {
                if !self
                    .space
                    .saved_layout
                    .iter()
                    .any(|(old_tab, old_panes)| old_tab == tab && old_panes == panes)
                {
                    for (id, _) in panes {
                        self.space.saved.remove(id);
                    }
                }
            }
            let group_width = tabs
                .iter()
                .flat_map(|(_, panes)| panes.iter())
                .map(|(_, rect)| rect.x.saturating_add(rect.width))
                .max()
                .unwrap_or(mux_cols)
                .max(mux_cols);
            let group_height = tabs
                .iter()
                .flat_map(|(_, panes)| panes.iter())
                .map(|(_, rect)| rect.y.saturating_add(rect.height))
                .max()
                .unwrap_or(mux_rows)
                .max(mux_rows);
            let tab_count = tabs.len().max(1);
            let grid_columns = (tab_count as f64).sqrt().ceil() as usize;
            let stride_x = f64::from(group_width) + 16.0;
            let stride_y = f64::from(group_height) + 8.0;
            let visible = mux
                .active_tab_pane_ids()
                .into_iter()
                .collect::<rustc_hash::FxHashSet<_>>();
            let active_pane = mux.active_pane_id();
            let empty = mux.active_tab_empty();
            let mut active_bounds = None;
            let mut overview: Option<(f64, f64, f64, f64)> = None;
            let mut tab_bounds: Option<(f64, f64, f64, f64)> = None;
            for (tab, panes) in &tabs {
                let (base, base_y) =
                    tab_grid_position(*tab, tab_count, grid_columns, stride_x, stride_y);
                for (id, rect) in panes {
                    let (x, y, width, height) = self.space.saved.get(id).copied().unwrap_or((
                        base + f64::from(rect.x),
                        base_y + f64::from(rect.y),
                        rect.width.max(1),
                        rect.height.max(1),
                    ));
                    let bounds = (x, y, x + f64::from(width), y + f64::from(height));
                    overview = Some(overview.map_or(bounds, |o| {
                        (
                            o.0.min(bounds.0),
                            o.1.min(bounds.1),
                            o.2.max(bounds.2),
                            o.3.max(bounds.3),
                        )
                    }));
                    if !visible.contains(id) {
                        continue;
                    }
                    tab_bounds = Some(tab_bounds.map_or(bounds, |old| {
                        (
                            old.0.min(bounds.0),
                            old.1.min(bounds.1),
                            old.2.max(bounds.2),
                            old.3.max(bounds.3),
                        )
                    }));
                    if *id == active_pane {
                        active_bounds = Some((x, y, x + f64::from(width), y + f64::from(height)));
                    }
                }
            }
            let bounds = tab_bounds.unwrap_or((0.0, 0.0, f64::from(mux_cols), f64::from(mux_rows)));
            let initial = self.pane_arrangement();
            let font = self
                .terminal_renderer
                .as_ref()
                .context("renderer unavailable")?
                .font_size();
            self.space.mux_font_size = font;
            self.space.entry_font_size = font;
            let view_bounds = active_bounds.unwrap_or(bounds);
            let (mut center, size) = if step {
                (
                    ((bounds.0 + bounds.2) * 0.5, (bounds.1 + bounds.3) * 0.5),
                    (font - 1.5).max(3.),
                )
            } else if fit_tab {
                (
                    ((bounds.0 + bounds.2) / 2., (bounds.1 + bounds.3) / 2.),
                    self.fit_space_bounds(bounds, font)?,
                )
            } else if let Some(saved) = self.space.saved_camera {
                saved
            } else {
                let all = overview_bounds(
                    overview.unwrap_or(bounds),
                    bounds,
                    view_bounds,
                    (mux_cols, mux_rows),
                );
                (
                    ((all.0 + all.2) * 0.5, (all.1 + all.3) * 0.5),
                    self.fit_space_bounds(all, font * 0.9)?,
                )
            };
            self.terminal_renderer
                .as_mut()
                .unwrap()
                .set_space_font_size(size)?;
            let (space_cols, space_rows) = self.terminal_size();
            // A saved camera can now point at an empty patch after a split,
            // closed tab, output resize or a long pan away from all panes.
            if !step && !fit_tab && self.space.saved_camera.is_some() {
                let (x, y, r, b) = view_bounds;
                let visible_w = (r.min(center.0 + f64::from(space_cols) / 2.)
                    - x.max(center.0 - f64::from(space_cols) / 2.))
                .max(0.);
                let visible_h = (b.min(center.1 + f64::from(space_rows) / 2.)
                    - y.max(center.1 - f64::from(space_rows) / 2.))
                .max(0.);
                if visible_w < (r - x).min(8.) || visible_h < (b - y).min(4.) {
                    center = ((x + r) * 0.5, (y + b) * 0.5);
                }
            }
            let sx = f64::from(space_cols) / f64::from(screen_cols.max(1));
            let sy = f64::from(space_rows) / f64::from(screen_rows.max(1));
            self.space.items.clear();
            self.space.x = center.0 - f64::from(space_cols) / 2.0;
            self.space.y = center.1 - f64::from(space_rows) / 2.0;
            for (tab, panes) in tabs {
                let (base, base_y) =
                    tab_grid_position(tab, tab_count, grid_columns, stride_x, stride_y);
                for (id, rect) in panes {
                    let target = Target::Terminal(id);
                    let from = if visible.contains(&id) {
                        initial.iter().find(|(p, _)| *p == id).map(|(_, r)| {
                            (
                                self.space.x + f64::from(r.x) * sx,
                                self.space.y + f64::from(r.y) * sy,
                                (f64::from(r.width) * sx) as u16,
                                (f64::from(r.height) * sy) as u16,
                            )
                        })
                    } else {
                        None
                    }
                    // Start off-tab windows inside the center cell. Starting on
                    // its boundary rounds up or down as the first frame moves.
                    .unwrap_or((
                        self.space.x.floor() + f64::from(space_cols / 2) + 0.5,
                        self.space.y.floor() + f64::from(space_rows / 2) + 0.5,
                        1,
                        1,
                    ));
                    let (x, y, width, height) = self.space.saved.get(&id).copied().unwrap_or((
                        base + f64::from(rect.x),
                        base_y + f64::from(rect.y),
                        rect.width.max(1),
                        rect.height.max(1),
                    ));
                    // Offscreen groups stay offscreen for the entire animation.
                    let from = if !visible.contains(&id)
                        && !intersects(
                            (self.space.x, self.space.y),
                            (space_cols, space_rows),
                            (x, y, width, height),
                        ) {
                        (x, y, width, height)
                    } else {
                        from
                    };
                    let item = SpaceItem {
                        target: target.clone(),
                        x,
                        y,
                        width,
                        height,
                        from,
                        moved: self.space.saved.contains_key(&id),
                    };
                    for (surface, pane) in &self.window_panes {
                        if *pane == id {
                            let target = Target::App(surface.clone());
                            let (x, y, width, height) = (item.x, item.y, item.width, item.height);
                            let moved = item.moved;
                            self.space.items.push(SpaceItem {
                                target,
                                x,
                                y,
                                width,
                                height,
                                from,
                                moved,
                            });
                        }
                    }
                    self.space.items.push(item);
                }
            }
            for item in &self.space.items {
                if let Target::Terminal(id) = item.target
                    && let Some(pin) = self.space.pins.get_mut(&id)
                {
                    pin.last = (item.x, item.y);
                }
            }
            self.raise_pins();
            self.space.visible = true;
            let target = self
                .app_focus
                .as_ref()
                .map(|surface| self.app_root_surface(surface))
                .filter(|surface| {
                    self.window_pane_id(surface) == Some(active_pane)
                        && self.space.item(&Target::App(surface.clone())).is_some()
                })
                .or_else(|| self.focused_window_for_active_pane())
                .map(Target::App)
                .unwrap_or(Target::Terminal(active_pane));
            let target = (!empty).then_some(target);
            self.space.selected = target.clone();
            self.space_focus(target);
            if empty {
                (self.space.x, self.space.y) = self.empty_tab_origin();
            }
            self.space.transition =
                Some((Animation::new(Instant::now(), self.animations.space), false));
        } else {
            let (cols, rows) = self.terminal_size();
            let font = self
                .terminal_renderer
                .as_ref()
                .context("renderer unavailable")?
                .font_size();
            self.space.saved_camera = Some((
                (
                    self.space.x + f64::from(cols) / 2.0,
                    self.space.y + f64::from(rows) / 2.0,
                ),
                font,
            ));
            self.space.camera_animation = None;
            self.space.saved = self
                .space
                .items
                .iter()
                .filter_map(|item| {
                    let Target::Terminal(id) = item.target else {
                        return None;
                    };
                    item.moved
                        .then_some((id, (item.x, item.y, item.width, item.height)))
                })
                .collect();
            let (layout_cols, layout_rows) = self.space.layout_size;
            self.space.saved_layout = spaced_tabs(
                self.multiplexer.as_ref().unwrap(),
                ratatui::layout::Rect::new(0, 0, layout_cols, layout_rows),
            );
            self.space.pending_zoom = 0.0;
            self.space.wheel_zoom_remainder = 0.0;
            self.space.exit_focus = self.space.focus.clone();
            let (cols, rows) = self.terminal_size();
            let target = self.multiplexer.as_ref().unwrap().arrange(self.work_area());
            for item in &mut self.space.items {
                item.from = (item.x, item.y, item.width, item.height);
                let pane = match &item.target {
                    Target::Terminal(id) => Some(*id),
                    Target::App(surface) => self
                        .window_panes
                        .iter()
                        .find_map(|(s, id)| (s == surface).then_some(*id)),
                };
                if let Some((_, rect)) = target.iter().find(|(id, _)| Some(*id) == pane) {
                    item.x = self.space.x + f64::from(rect.x);
                    item.y = self.space.y + f64::from(rect.y);
                    item.width = rect.width.max(1);
                    item.height = rect.height.max(1);
                } else if intersects(
                    (self.space.x, self.space.y),
                    (cols, rows),
                    (item.x, item.y, item.width, item.height),
                ) {
                    item.x = self.space.x + f64::from(cols) / 2.0;
                    item.y = self.space.y + f64::from(rows) / 2.0;
                    item.width = 1;
                    item.height = 1;
                }
            }
            self.space.transition =
                Some((Animation::new(Instant::now(), self.animations.space), true));
            self.space_focus(None);
        }
        if self.detached() {
            return self.animate_space();
        }
        if self.animations.space.is_zero() {
            return self.animate_space();
        }
        self.redraw_terminal()?;
        self.request_redraw();
        Ok(())
    }

    /// Finish an in-flight mode change through its normal focus and layout path.
    pub(in crate::compositor::state) fn finish_space_animations(&mut self) -> Result<()> {
        self.space.terminal_entrances.clear();
        self.space.exits.clear();
        let instant = Animation::new(Instant::now(), std::time::Duration::ZERO);
        if let Some((clock, _)) = &mut self.space.transition {
            *clock = instant;
        }
        if let Some(camera) = &mut self.space.camera_animation {
            camera.clock = instant;
        }
        self.animate_space()
    }

    pub(in crate::compositor::state) fn animate_space(&mut self) -> Result<()> {
        if self.space.transition.is_none()
            && (!self.space.terminal_entrances.is_empty() || !self.space.exits.is_empty())
        {
            let now = Instant::now();
            if self
                .space
                .last_entrance_frame
                .is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_millis(16))
            {
                self.space.last_entrance_frame = Some(now);
                self.space.exits.retain(|exit| exit.scale(now) > 0.0);
                self.space
                    .terminal_entrances
                    .retain(|_, clock| !clock.finished(now));
                self.update_space_placements(false)?;
                self.request_redraw();
            }
        } else if self.space.terminal_entrances.is_empty() {
            self.space.last_entrance_frame = None;
        }
        if let Some(animation) = self.space.camera_animation.take() {
            let old_position = (self.space.x.floor(), self.space.y.floor());
            let progress = if self.detached() {
                1.0
            } else {
                animation.clock.progress(Instant::now())
            };
            let t = progress * progress * (3.0 - 2.0 * progress);
            let lerp = |a: f64, b: f64| a + (b - a) * t;
            let size = animation.font_at(t);
            let font_changed = self
                .terminal_renderer
                .as_mut()
                .context("renderer unavailable")?
                .set_space_font_size(size)?;
            let (cols, rows) = self.terminal_size();
            self.space.x =
                lerp(animation.from_center.0, animation.to_center.0) - f64::from(cols) / 2.0;
            self.space.y =
                lerp(animation.from_center.1, animation.to_center.1) - f64::from(rows) / 2.0;
            let finished = progress >= 1.0;
            if !finished {
                self.space.camera_animation = Some(animation);
            }
            // A simultaneous pane transition updates all placements below.
            if self.space.transition.is_none()
                && (finished
                    || font_changed
                    || old_position != (self.space.x.floor(), self.space.y.floor()))
            {
                self.update_space_placements(false)?;
                self.request_redraw();
            }
        }
        if let Some((clock, exiting)) = self.space.transition {
            let finished = self.detached() || clock.finished(Instant::now());
            if finished {
                self.space.transition = None;
                if exiting {
                    self.space.layout_dirty = false;
                    self.space.visible = false;
                    self.terminal_renderer
                        .as_mut()
                        .unwrap()
                        .set_font_size(self.space.mux_font_size)?;
                    // A click on empty space clears selection. Restore the active
                    // pane's current window, respecting any shell reveal since entry.
                    let focus = match self.space.exit_focus.take() {
                        Some(Target::App(surface))
                            if self.window_pane_id(&surface).is_some_and(|id| {
                                !self.terminal_visible_panes.contains(&id)
                                    && self
                                        .multiplexer
                                        .as_ref()
                                        .is_some_and(|mux| mux.active_pane_id() == id)
                            }) =>
                        {
                            Some(surface)
                        }
                        _ => self.focused_window_for_active_pane(),
                    };
                    self.set_app_focus(focus);
                    self.resize_terminal()?;
                    self.request_redraw();
                    return Ok(());
                }
                if self.space.layout_dirty {
                    self.sync_space_layout();
                }
            }
            self.update_space_placements(finished)?;
            self.request_redraw();
        }
        Ok(())
    }
}

#[test]
fn first_zoom_keeps_nearby_groups_readable_even_with_a_distant_pane() {
    let world = (0., 0., 30000., 30000.);
    let group = (0., 0., 120., 40.);
    let bounds = overview_bounds(world, group, group, (120, 40));
    assert_eq!(bounds, (0., 0., 256., 88.));
    let last = (29880., 29960., 30000., 30000.);
    assert_eq!(
        overview_bounds(world, world, last, (120, 40)),
        (29744., 29912., 30000., 30000.)
    );
    assert_eq!(overview_bounds(group, group, group, (120, 40)), group);
}
