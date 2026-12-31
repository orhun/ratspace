//! Present one pane without changing the saved layout or Space camera.
use super::{Animation, State, space::Target, xdg_shell};
use crate::multiplexer::PaneId;
use anyhow::Result;
use smithay::{
    reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State as XdgState,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Physical, Point, Size},
    wayland::shell::xdg::ToplevelSurface,
};
use std::time::Instant;

pub(super) struct Fullscreen {
    pub pane: PaneId,
    pub app: Option<WlSurface>,
}

/// Animate the composed content. PTYs and Wayland clients see only the final size.
pub(super) struct Zoom {
    pub clock: Animation,
    anchor: Point<i32, Physical>,
    start: f64,
}

impl State {
    pub(crate) fn fullscreen_zoom(&self) -> Option<(Point<i32, Physical>, f64)> {
        let zoom = self.fullscreen_zoom.as_ref()?;
        let t = zoom.clock.progress(Instant::now());
        Some((zoom.anchor, 1.0 + (zoom.start - 1.0) * (1.0 - t).powi(3)))
    }

    fn zoom_anchor(&self, id: PaneId) -> Option<Point<i32, Physical>> {
        let (w, h) = self.output_size;
        let (x, y) = if self.space.visible {
            let item = self.space.item(&Target::Terminal(id))?;
            let (cw, ch) = self.terminal_renderer.as_ref()?.cell_pixel_size();
            (
                (item.x - self.space.x + f64::from(item.width) / 2.) * cw as f64,
                (item.y - self.space.y + f64::from(item.height) / 2.) * ch as f64,
            )
        } else {
            let ((x, y), size) = self.pane_bounds(id)?;
            let scale = self.output.as_ref()?.current_scale().fractional_scale();
            (
                f64::from(x + size.w / 2) * scale,
                f64::from(y + size.h / 2) * scale,
            )
        };
        Some(
            (
                (x.round() as i32).clamp(0, w),
                (y.round() as i32).clamp(0, h),
            )
                .into(),
        )
    }

    pub(super) fn set_pane_fullscreen(&mut self, enable: bool) -> Result<()> {
        let animate = !self.animations.window.is_zero() && !self.detached();
        let pane = self.multiplexer.as_ref().map(|mux| mux.active_pane_id());
        if !enable {
            self.exit_fullscreen()?;
        }
        let anchor = pane.filter(|_| animate).and_then(|id| self.zoom_anchor(id));
        if enable {
            self.enter_fullscreen()?;
        }
        if let Some(anchor) = anchor
            && self.fullscreen.is_some() == enable
        {
            self.fullscreen_zoom = Some(Zoom {
                clock: Animation::new(Instant::now(), self.animations.window),
                anchor,
                start: if enable { 0.86 } else { 1.12 },
            });
        }
        Ok(())
    }

    pub(super) fn output_logical_size(&self) -> Option<Size<i32, Logical>> {
        self.output_geometry_size(self.output.as_ref()?)
    }

    pub(super) fn app_fullscreen_request(&mut self, surface: ToplevelSurface, enable: bool) {
        // A client may request fullscreen before it even has a pane. Combine
        // the state and the size in its first configure after mapping.
        if self.window_pane_id(surface.wl_surface()).is_none() {
            set_flag(&surface, enable);
            return;
        }
        let requested = surface.wl_surface();
        let active = self.fullscreen.as_ref().and_then(|f| f.app.as_ref()) == Some(requested);
        let focused = self
            .app_focus
            .as_ref()
            .is_some_and(|s| self.app_root_surface(s) == *requested);
        // Acknowledge repeated requests and deny background apps without
        // disturbing the pane that owns the display.
        if active == enable || (enable && !focused) {
            set_flag(&surface, active);
            if surface.is_initial_configure_sent() {
                surface.send_configure();
            }
            return;
        }
        if let Err(error) = self.set_pane_fullscreen(enable) {
            self.stop_with_error(error.context("handle window fullscreen request"));
        }
    }

    fn enter_fullscreen(&mut self) -> Result<()> {
        self.exit_fullscreen()?;
        if let Some(mux) = &self.multiplexer
            && mux.active_pane().is_some_and(|p| p.collapsed)
        {
            self.fold_component(mux.active_pane_id(), false)?;
        }
        if self.space.visible {
            self.finish_space_animations()?;
            self.space.pending_zoom = 0.0;
        }
        let Some(mux) = self
            .multiplexer
            .as_ref()
            .filter(|mux| !mux.active_tab_empty())
        else {
            return Ok(());
        };
        let pane = mux.active_pane_id();
        let app = self.app_focus.as_ref().map(|s| self.app_root_surface(s));
        if let Some(surface) = &app {
            if self.window_pane_id(surface) != Some(pane) {
                return Ok(());
            }
        } else if self.focused_pane_id() != Some(pane) {
            return Ok(());
        }
        self.resize_drag = None;
        self.dragged_pane = None;
        self.space.drag = None;
        self.space.marquee = Default::default();
        self.floating_exit = None;
        self.tab_transition = None;
        self.window_fade = None;
        self.pane_animations.clear();
        self.pending_pane_geometry = None;
        self.fullscreen = Some(Fullscreen { pane, app });
        self.resize_terminal()?;
        self.request_redraw();
        Ok(())
    }

    pub(super) fn exit_fullscreen(&mut self) -> Result<()> {
        let Some(full) = self.fullscreen.take() else {
            return Ok(());
        };
        self.fullscreen_zoom = None;
        let toplevel = full
            .app
            .as_ref()
            .and_then(|app| xdg_shell::window_for_surface(&self.desktop, app))
            .and_then(|window| window.toplevel())
            .cloned();
        if let Some(surface) = &toplevel {
            set_flag(surface, false);
        }
        self.resize_terminal()?;
        // Switching tabs can hide the old window before the layout pass.
        if let Some(surface) = toplevel
            && surface.is_initial_configure_sent()
        {
            surface.send_pending_configure();
        }
        self.request_redraw();
        Ok(())
    }

    pub(super) fn fullscreen_lost_focus(&self) -> bool {
        self.fullscreen.as_ref().is_some_and(|full| {
            self.multiplexer
                .as_ref()
                .is_none_or(|mux| mux.active_tab_empty() || mux.active_pane_id() != full.pane)
                || self.app_focus.as_ref().map(|s| self.app_root_surface(s)) != full.app
        })
    }

    pub(super) fn fullscreen_scale(&self) -> f32 {
        if self.space.visible
            && let Some(renderer) = &self.terminal_renderer
        {
            self.space.mux_font_size / renderer.font_size()
        } else {
            1.0
        }
    }

    pub(super) fn fit_fullscreen(&mut self) -> Result<()> {
        let Some(full) = &self.fullscreen else {
            return Ok(());
        };
        if let Some(surface) = &full.app {
            if let Some(size) = self.output_logical_size()
                && let Some(window) = xdg_shell::window_for_surface(&self.desktop, surface).cloned()
            {
                self.desktop.map_element(window.clone(), (0, 0), false);
                if let Some(toplevel) = window.toplevel() {
                    set_flag(toplevel, true);
                }
                xdg_shell::resize_toplevel(&window, size, false);
                self.desktop.refresh();
            }
        } else {
            let (cols, rows) = self.terminal_size();
            let scale = self.fullscreen_scale();
            if let Some(pane) = self
                .multiplexer
                .as_mut()
                .and_then(|m| m.pane_mut(full.pane))
            {
                pane.fit(cols, rows, scale)?;
            }
        }
        self.queue_terminal_redraw();
        self.flush_clients()?;
        Ok(())
    }
}

pub(super) fn requested(surface: &ToplevelSurface) -> bool {
    surface.with_pending_state(|state| state.states.contains(XdgState::Fullscreen))
}

fn set_flag(surface: &ToplevelSurface, enable: bool) {
    surface.with_pending_state(|state| {
        if enable {
            state.states.set(XdgState::Fullscreen);
        } else {
            state.states.unset(XdgState::Fullscreen);
        }
    });
}
