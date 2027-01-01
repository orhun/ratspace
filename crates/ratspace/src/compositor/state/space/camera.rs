//! Space camera positioning, zoom, and overview controls.

use anyhow::{Context, Result};
use std::time::{Duration, Instant};

use super::super::{Animation, State};
use super::{CameraAnimation, Space, Target};
use crate::compositor::renderer::TerminalRenderer;

/// Keep a single reference across a resize drag. Repeatedly fitting an
/// already rounded grid would zoom out further on every event.
pub(super) struct ResizeAnchor {
    pixels: (i32, i32),
    cells: (u16, u16),
    font: f32,
}

use crate::multiplexer::PaneId;
use rustc_hash::{FxHashMap, FxHashSet};

pub(super) struct TemporaryView {
    subject: (PaneId, bool),
    center: (f64, f64),
    font: f32,
}

// Both upstream inputs and downstream consumers belong to the same workflow.
// Construct adjacency only on demand, never while rendering.
pub(super) fn connected(
    root: PaneId,
    edges: impl Iterator<Item = (PaneId, PaneId)>,
) -> FxHashSet<PaneId> {
    let mut neighbors = FxHashMap::<_, Vec<_>>::default();
    for (a, b) in edges {
        neighbors.entry(a).or_default().push(b);
        neighbors.entry(b).or_default().push(a);
    }
    let mut seen = FxHashSet::default();
    let mut stack = vec![root];
    while let Some(pane) = stack.pop() {
        if seen.insert(pane)
            && let Some(next) = neighbors.get(&pane)
        {
            stack.extend_from_slice(next);
        }
    }
    seen
}

impl Space {
    pub(in crate::compositor::state) fn resize_viewport(
        &mut self,
        renderer: &mut TerminalRenderer,
        old_size: (i32, i32),
        size: (i32, i32),
    ) -> Result<()> {
        let old_grid = renderer.cell_size();
        let anchor = self.resize_anchor.get_or_insert_with(|| ResizeAnchor {
            pixels: old_size,
            cells: old_grid,
            font: renderer.font_size(),
        });
        renderer.resize(size.0, size.1);
        let ratio =
            (size.0 as f32 / anchor.pixels.0 as f32).min(size.1 as f32 / anchor.pixels.1 as f32);
        let font = if ratio == 1.0 {
            anchor.font
        } else {
            (anchor.font * ratio * 2.).round() / 2.
        };
        fit_grid(
            renderer,
            font,
            f64::from(anchor.cells.0),
            f64::from(anchor.cells.1),
        )?;
        let grid = renderer.cell_size();
        self.x += (f64::from(old_grid.0) - f64::from(grid.0)) / 2.;
        self.y += (f64::from(old_grid.1) - f64::from(grid.1)) / 2.;
        Ok(())
    }
}

fn fit_grid(renderer: &mut TerminalRenderer, font: f32, width: f64, height: f64) -> Result<f32> {
    renderer.set_space_font_size(font)?;
    loop {
        let (cols, rows) = renderer.cell_size();
        let size = renderer.font_size();
        if (f64::from(cols) >= width && f64::from(rows) >= height) || size <= 3.0 {
            return Ok(size);
        }
        renderer.set_space_font_size(size - 0.5)?;
    }
}

impl CameraAnimation {
    /// Measure travel in screens so a distant jump on a small display gets
    /// more context. Moving within a viewport should never change the zoom.
    fn pullback(screens: f64, start: f32, end: f32) -> f32 {
        let smaller = start.min(end);
        let distance = ((screens - 0.85) / 3.).clamp(0., 1.) as f32;
        (smaller * 0.55 * distance).min((smaller - 3.).max(0.))
    }

    pub(super) fn font_at(&self, eased: f64) -> f32 {
        // Keep the rasterization budget bounded, including the return trip.
        let t = (eased * 8.).round() as f32 / 8.;
        if t == 0. || (self.pullback == 0. && self.from_font == self.to_font) {
            return self.from_font;
        }
        if t == 1. {
            return self.to_font;
        }
        let direct = self.from_font + (self.to_font - self.from_font) * t;
        let size = direct - self.pullback * 4. * t * (1. - t);
        (size * 2.).round() / 2.
    }
}

impl State {
    pub(in crate::compositor::state) fn control_space_camera(
        &mut self,
        action: crate::multiplexer::MultiplexerAction,
    ) -> Result<()> {
        use crate::multiplexer::MultiplexerAction::*;
        if !self.space.visible {
            return if action == ZoomOut && !self.idle() {
                self.change_projection(false, true)
            } else {
                Ok(())
            };
        }
        self.cancel_space_camera();
        match action {
            PanLeft => self.space.x -= 8.0,
            PanRight => self.space.x += 8.0,
            PanUp => self.space.y -= 4.0,
            PanDown => self.space.y += 4.0,
            ZoomIn | ZoomOut => {
                let size = self
                    .output
                    .as_ref()
                    .and_then(|output| self.desktop.output_geometry(output))
                    .map(|geometry| geometry.size);
                self.space.zoom_anchor = size.map_or(
                    (
                        f64::from(self.output_size.0) / 2.0,
                        f64::from(self.output_size.1) / 2.0,
                    ),
                    |size| (f64::from(size.w) / 2.0, f64::from(size.h) / 2.0),
                );
                self.space.pending_zoom += if action == ZoomIn { 1.5 } else { -1.5 };
                return Ok(());
            }
            _ => return Ok(()),
        }
        self.update_space_placements(false)?;
        self.request_redraw();
        Ok(())
    }

    /// Choose a modest zoom around the active pane and its tab.
    pub(super) fn space_default_font(
        &mut self,
        bounds: (f64, f64, f64, f64),
        pane: (f64, f64, f64, f64),
        font: f32,
    ) -> Result<f32> {
        let x = (pane.0 + pane.2) / 2.0;
        let y = (pane.1 + pane.3) / 2.0;
        let width = (x - bounds.0).max(bounds.2 - x);
        let height = (y - bounds.1).max(bounds.3 - y);
        Ok(self
            .fit_space_bounds((x - width, y - height, x + width, y + height), font * 0.85)?
            .max(font * 0.75))
    }

    pub(in crate::compositor::state) fn reset_space_camera(&mut self, fit_tab: bool) -> Result<()> {
        if self.space.transition.is_some() {
            return Ok(());
        }
        self.space.temporary_view = None;
        let Some(mux) = self.multiplexer.as_ref() else {
            return Ok(());
        };
        let Some(bounds) = self
            .space_bounds(Some(mux.active_tab_index()))
            .or_else(|| self.space_bounds(None))
        else {
            return Ok(());
        };
        let pane = self
            .space
            .item(&Target::Terminal(mux.active_pane_id()))
            .map_or(bounds, |item| {
                (
                    item.x,
                    item.y,
                    item.x + f64::from(item.width),
                    item.y + f64::from(item.height),
                )
            });
        let old_font = self
            .terminal_renderer
            .as_ref()
            .context("renderer unavailable")?
            .font_size();
        let (target, font) = if fit_tab {
            (
                bounds,
                self.fit_space_bounds(bounds, self.space.mux_font_size)?,
            )
        } else {
            (
                pane,
                self.space_default_font(bounds, pane, self.space.mux_font_size)?,
            )
        };
        self.terminal_renderer
            .as_mut()
            .unwrap()
            .set_space_font_size(old_font)?;
        self.space.pending_zoom = 0.0;
        self.animate_space_camera(target, font, self.animations.camera);
        Ok(())
    }

    pub(in crate::compositor::state) fn fit_space_selection(
        &mut self,
        pane: PaneId,
        workflow: bool,
    ) -> Result<()> {
        if self.space.transition.is_some() {
            return Ok(());
        }
        self.space.pending_zoom = 0.;
        self.space.wheel_zoom_remainder = 0.;
        let subject = (pane, workflow);
        if self
            .space
            .temporary_view
            .as_ref()
            .is_some_and(|v| v.subject == subject)
        {
            let TemporaryView {
                center: (x, y),
                font,
                ..
            } = self.space.temporary_view.take().unwrap();
            self.animate_space_camera((x, y, x, y), font, self.animations.camera);
            return Ok(());
        }
        let Some(mux) = self.multiplexer.as_ref() else {
            return Ok(());
        };
        let group = workflow.then(|| connected(pane, mux.panes().flat_map(|(id, p)| p.links(id))));
        let Some(bounds) = self
            .space
            .items
            .iter()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                (id == pane || group.as_ref().is_some_and(|g| g.contains(&id))).then_some((
                    item.x,
                    item.y,
                    item.x + f64::from(item.width),
                    item.y
                        + f64::from(if self.space.collapsed.contains(&id) {
                            1
                        } else {
                            item.height
                        }),
                ))
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
        else {
            return Ok(());
        };
        let (cols, rows) = self.terminal_size();
        let center = (
            self.space.x + f64::from(cols) / 2.,
            self.space.y + f64::from(rows) / 2.,
        );
        let current = self
            .terminal_renderer
            .as_ref()
            .context("missing renderer")?
            .font_size();
        let font = self.fit_space_bounds(bounds, self.space.mux_font_size.max(current) * 1.25)?;
        self.terminal_renderer
            .as_mut()
            .unwrap()
            .set_space_font_size(current)?;
        self.space
            .temporary_view
            .get_or_insert(TemporaryView {
                subject,
                center,
                font: current,
            })
            .subject = subject;
        self.animate_space_camera(bounds, font, self.animations.camera);
        Ok(())
    }

    /// Choose a font size that fits the bounds, allowing for rounded cell metrics.
    pub(super) fn fit_space_bounds(
        &mut self,
        bounds: (f64, f64, f64, f64),
        size: f32,
    ) -> Result<f32> {
        let renderer = self
            .terminal_renderer
            .as_mut()
            .context("renderer unavailable")?;
        renderer.set_space_font_size(size)?;
        let (cols, rows) = renderer.cell_size();
        let width = (bounds.2 - bounds.0 + 4.0).max(1.0);
        let height = (bounds.3 - bounds.1 + 4.0).max(1.0);
        let scale = (f64::from(cols) / width)
            .min(f64::from(rows) / height)
            .min(1.0);
        let target = if scale < 1.0 {
            (size * scale as f32 - 0.5).max(3.0)
        } else {
            size
        };
        fit_grid(renderer, target, width, height)
    }

    pub(in crate::compositor::state) fn cancel_space_camera(&mut self) {
        self.space.motion = Default::default();
        self.space.camera_animation = None;
    }

    fn space_bounds(&self, tab: Option<usize>) -> Option<(f64, f64, f64, f64)> {
        let mux = self.multiplexer.as_ref()?;
        self.space
            .items
            .iter()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                if tab.is_some_and(|tab| mux.tab_for_pane(id) != Some(tab)) {
                    return None;
                }
                Some((
                    item.x,
                    item.y,
                    item.x + f64::from(item.width),
                    item.y
                        + f64::from(if self.space.collapsed.contains(&id) {
                            1
                        } else {
                            item.height
                        }),
                ))
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
    }

    pub(super) fn animate_space_camera(
        &mut self,
        bounds: (f64, f64, f64, f64),
        font: f32,
        duration: Duration,
    ) {
        let (cols, rows) = self.terminal_size();
        let from_center = (
            self.space.x + f64::from(cols) / 2.0,
            self.space.y + f64::from(rows) / 2.0,
        );
        let to_center = ((bounds.0 + bounds.2) / 2.0, (bounds.1 + bounds.3) / 2.0);
        let from_font = self.terminal_renderer.as_ref().unwrap().font_size();
        let screens = ((to_center.0 - from_center.0) / f64::from(cols.max(1)))
            .hypot((to_center.1 - from_center.1) / f64::from(rows.max(1)));
        let pullback = CameraAnimation::pullback(screens, from_font, font);
        if from_font != font || pullback > 0. {
            self.space.resize_anchor = None;
        }
        self.space.camera_animation = Some(CameraAnimation {
            clock: Animation::new(Instant::now(), duration),
            pullback,
            from_center,
            to_center,
            from_font,
            to_font: font,
        });
        self.request_redraw();
    }

    /// Follow keyboard pane navigation.
    pub(in crate::compositor::state) fn follow_space_pane(&mut self) {
        if let Some(item) = self
            .space
            .selected
            .as_ref()
            .or(self.space.focus.as_ref())
            .and_then(|t| self.space.item(t))
        {
            let (cols, rows) = self.terminal_size();
            let (x, y, w, h) = (item.x, item.y, item.width, item.height);
            let visible = x >= self.space.x.floor()
                && y >= self.space.y.floor()
                && x + f64::from(w) <= self.space.x.floor() + f64::from(cols)
                && y + f64::from(h) <= self.space.y.floor() + f64::from(rows);
            if visible && !self.space_overview() {
                self.cancel_space_camera();
                return;
            }
            if !self.space_overview()
                && x < self.space.x + f64::from(cols)
                && y < self.space.y + f64::from(rows)
                && x + f64::from(w) > self.space.x
                && y + f64::from(h) > self.space.y
            {
                self.cancel_space_camera();
                self.reveal_placement(x, y, w, h);
                return;
            }
        }
        let size = self.space.camera_animation.as_ref().map_or_else(
            || self.terminal_renderer.as_ref().unwrap().font_size(),
            |animation| animation.to_font,
        );
        if self.space_overview() && self.reset_space_camera(false).is_ok() {
            return;
        }
        self.center_space_pane(size);
    }

    fn center_space_pane(&mut self, size: f32) {
        let selected = self.space.selected.as_ref().or(self.space.focus.as_ref());
        let item = selected
            .and_then(|target| self.space.item(target))
            .or_else(|| {
                self.multiplexer
                    .as_ref()
                    .and_then(|mux| self.space.item(&Target::Terminal(mux.active_pane_id())))
            });
        if let Some(item) = item {
            let bounds = (
                item.x,
                item.y,
                item.x + f64::from(item.width),
                item.y + f64::from(item.height),
            );
            self.animate_space_camera(bounds, size, self.animations.camera);
        }
    }

    /// Leave a viewport of uninterrupted sky beyond the existing workspace.
    pub(super) fn empty_tab_origin(&self) -> (f64, f64) {
        let right = self.space_bounds(None).map_or(0., |bounds| bounds.2);
        (right + 8., self.space.y)
    }

    pub(in crate::compositor::state) fn pan_space_tab(&mut self) {
        let Some(mux) = self.multiplexer.as_ref() else {
            return;
        };
        let bounds = if mux.active_tab_empty() {
            let (x, y) = self.empty_tab_origin();
            let (cols, rows) = self.terminal_size();
            Some((x, y, x + f64::from(cols), y + f64::from(rows)))
        } else {
            self.space_bounds(Some(mux.active_tab_index()))
        };
        if let Some(bounds) = bounds {
            let font = self.terminal_renderer.as_ref().unwrap().font_size();
            self.animate_space_camera(bounds, font, self.animations.tab);
        }
    }

    pub(in crate::compositor::state) fn frame_workflow(
        &mut self,
        places: &[crate::session::store::Placement],
    ) -> Result<()> {
        let bounds = places
            .iter()
            .map(|p| {
                let (x, y) = p.position;
                (x, y, x + f64::from(p.size.0), y + f64::from(p.size.1))
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
            .context("no snapshot panes")?;
        let current = self
            .terminal_renderer
            .as_ref()
            .context("missing renderer")?
            .font_size();
        // Fit the frame and its label as well as the restored panes.
        let bounds = (bounds.0 - 3., bounds.1 - 2., bounds.2 + 3., bounds.3 + 2.);
        let size = self.fit_space_bounds(bounds, self.space.mux_font_size)?;
        self.terminal_renderer
            .as_mut()
            .unwrap()
            .set_space_font_size(current)?;
        self.space.temporary_view = None;
        self.space.pending_zoom = 0.;
        self.animate_space_camera(bounds, size, self.animations.camera);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, compositor::pane_style::PaneStyle};

    #[test]
    fn long_flights_pull_back_then_land_at_the_exact_zoom() {
        let mut flight = CameraAnimation {
            clock: Animation::new(Instant::now(), Duration::ZERO),
            from_center: (0., 0.),
            to_center: (300., -200.),
            from_font: 23.7,
            to_font: 23.7,
            pullback: CameraAnimation::pullback(0.8, 23.7, 23.7),
        };
        assert_eq!(flight.font_at(0.5), 23.7);
        flight.pullback = CameraAnimation::pullback(3., 23.7, 23.7);
        assert!(flight.font_at(0.5) < flight.font_at(0.25));
        assert_eq!(flight.font_at(0.25), flight.font_at(0.75));
        assert_eq!(flight.font_at(0.), 23.7);
        assert_eq!(flight.font_at(1.), 23.7);
        assert_eq!(CameraAnimation::pullback(999., 3., 20.), 0.);
    }

    #[test]
    fn fit_follows_both_directions_without_crossing_workflows() {
        let [a, b, c, d, e] = [1, 2, 3, 4, 5].map(|i| PaneId::from_external(i).unwrap());
        let group = connected(b, [(a, b), (a, c), (c, b), (d, e)].into_iter());
        assert_eq!(group.len(), 3);
        assert!(group.contains(&a) && group.contains(&c));
    }

    #[test]
    fn resize_keeps_the_view_in_frame_and_restores_the_original_zoom() {
        let config: Config =
            toml::from_str(include_str!("../../../../config/ratspace.toml")).unwrap();
        let style = PaneStyle::new(&config.compositor.style).unwrap();
        let mut renderer = TerminalRenderer::new(1024, 768, &config, style).unwrap();
        let mut space = Space {
            x: 41.5,
            y: -7.25,
            ..Default::default()
        };
        let grid = renderer.cell_size();
        let font = renderer.font_size();
        let mut old = (1024, 768);
        for size in [
            (1003, 765),
            (700, 460),
            (480, 750),
            (1280, 960),
            (1024, 768),
        ] {
            space.resize_viewport(&mut renderer, old, size).unwrap();
            let (cols, rows) = renderer.cell_size();
            assert!(cols >= grid.0 && rows >= grid.1);
            assert_eq!(
                space.x + f64::from(cols) / 2.,
                41.5 + f64::from(grid.0) / 2.
            );
            assert_eq!(
                space.y + f64::from(rows) / 2.,
                -7.25 + f64::from(grid.1) / 2.
            );
            old = size;
        }
        assert_eq!(renderer.font_size(), font);
        assert_eq!(renderer.cell_size(), grid);
    }
}
