//! Keep logical sizes unchanged. Only ask clients for denser backing buffers
//! after zoom settles, and never downsample the normal desktop on zoom-out.
use super::State;
use smithay::{
    delegate_fractional_scale,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::{
        compositor::with_states,
        fractional_scale::{FractionalScaleHandler, with_fractional_scale},
    },
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Density {
    due: Option<Instant>,
    boosted: bool,
}

fn preferred(base: f64, zoom: f64) -> f64 {
    let value = (base * zoom.max(1.) * 120.).round() / 120.;
    value.min(base.max(2.)).max(base)
}

fn send(surface: &WlSurface, scale: f64) {
    with_states(surface, |states| {
        with_fractional_scale(states, |s| s.set_preferred_scale(scale))
    });
}

impl FractionalScaleHandler for State {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let base = self
            .output
            .as_ref()
            .map_or(1., |o| o.current_scale().fractional_scale());
        send(&surface, base);
        self.schedule_density();
    }
}
delegate_fractional_scale!(State);

impl State {
    pub(super) fn schedule_density(&mut self) {
        if self.space.visible && !self.window_panes.is_empty() {
            self.density.due = Some(Instant::now() + Duration::from_millis(250));
        }
    }

    pub(super) fn tick_density(&mut self, now: Instant) {
        let space = self.space.visible && self.fullscreen.is_none();
        if space {
            if self.density.due.is_none_or(|t| t > now) {
                return;
            }
            if self.window_panes.is_empty() {
                self.density = Density::default();
                return;
            }
            if self.space.pending_zoom != 0.
                || self.space.camera_animation.is_some()
                || self.space.transition.is_some()
            {
                self.schedule_density();
                return;
            }
        } else if !self.density.boosted && self.density.due.is_none() {
            return;
        }
        self.density.due = None;
        self.density.boosted = false;
        let Some(output) = self.output.as_ref() else {
            return;
        };
        let base = output.current_scale().fractional_scale();
        for (surface, pane) in &self.window_panes {
            let scale = if space
                && self.space_pane_in_view(*pane)
                && let Some((_, projected)) = self.space_app_bounds(surface)
                && let Some(logical) = self.space_app_size(surface)
            {
                let zoom = (f64::from(projected.w) / f64::from(logical.w))
                    .min(f64::from(projected.h) / f64::from(logical.h));
                preferred(base, zoom)
            } else {
                base
            };
            self.density.boosted |= scale > base;
            send(surface, scale);
        }
    }

    pub(super) fn reset_density(&mut self, scale: f64) {
        for window in self.desktop.elements() {
            if let Some(top) = window.toplevel() {
                send(top.wl_surface(), scale);
            }
        }
        self.density = Density::default();
        self.schedule_density();
    }
}

#[test]
fn scale_is_bounded_and_never_blurs_the_normal_view() {
    assert_eq!(preferred(1.25, 0.3), 1.25);
    assert_eq!(preferred(1., 1.5), 1.5);
    assert_eq!(preferred(1.5, 8.), 2.);
    assert_eq!(preferred(3., 1.6), 3.);
}
