//! Input in logical pixels, camera in cells. Don't replay time spent suspended.
use super::super::workflows::selection::Selection;
use super::{Drag, State};
use std::time::Instant;

#[derive(Default)]
pub(in crate::compositor::state) struct Motion {
    last: Option<Instant>,
    pub(in crate::compositor::state) edge: Option<Instant>,
    speed: (f64, f64),
    gliding: bool,
}

impl Motion {
    pub(in crate::compositor::state) fn sample(&mut self, delta: (f64, f64)) {
        let now = Instant::now();
        if let Some(t) = self.last.replace(now) {
            let dt = now.duration_since(t).as_secs_f64();
            let a = (dt / 0.04).min(1.);
            if dt > 0.08 {
                self.speed = (0., 0.);
            } else if dt > 0. {
                self.speed.0 += (delta.0 / dt - self.speed.0) * a;
                self.speed.1 += (delta.1 / dt - self.speed.1) * a;
            }
        }
    }

    pub(in crate::compositor::state) fn release(&mut self) {
        self.gliding = self.last.is_some_and(|t| t.elapsed().as_millis() < 55);
        self.last = Some(Instant::now());
    }
}

fn edge(x: f64, w: f64) -> f64 {
    let zone = (w * 0.08).clamp(1., 48.);
    let ramp = |d: f64| (1. - d / zone).clamp(0., 1.).powi(2);
    ramp(w - x) - ramp(x)
}

impl State {
    pub(in crate::compositor::state) fn tick_motion(&mut self, now: Instant) -> anyhow::Result<()> {
        let dragging = matches!(
            self.space.drag,
            Some(Drag::Item { .. } | Drag::Snapshot { .. } | Drag::Marquee { .. })
        ) || matches!(self.space.snapshots, Some(Selection::Drag(..)))
            || self.space.wire.is_some_and(|w| w.pointer_drag());
        if !dragging && !self.space.motion.gliding {
            self.space.motion.edge = None;
            return Ok(());
        }
        if self.space.camera_animation.is_some() || self.space.transition.is_some() {
            self.space.motion = Motion::default();
            return Ok(());
        }
        let Some((cw, ch)) = self.space_cell_size() else {
            return Ok(());
        };
        let m = &mut self.space.motion;
        let pointer = self.pointer_location.unwrap_or_default();
        let delta = if dragging {
            let Some(size) = self
                .output
                .as_ref()
                .and_then(|o| self.desktop.output_geometry(o))
                .map(|r| r.size)
            else {
                return Ok(());
            };
            let v = (
                edge(pointer.0, size.w.into()),
                edge(pointer.1, size.h.into()),
            );
            if v == (0., 0.) {
                m.edge = None;
                return Ok(());
            }
            let age = now
                .saturating_duration_since(*m.edge.get_or_insert(now))
                .as_secs_f64();
            let dt = now
                .saturating_duration_since(m.last.replace(now).unwrap_or(now))
                .as_secs_f64()
                .min(0.035);
            let d = dt * 850. * ((age - 0.1) / 0.28).clamp(0., 1.);
            (v.0 * d / cw, v.1 * d / ch)
        } else {
            let dt = now
                .saturating_duration_since(m.last.replace(now).unwrap_or(now))
                .as_secs_f64();
            if dt > 0.1 || (m.speed.0 * cw).hypot(m.speed.1 * ch) < 35. {
                *m = Motion::default();
                return Ok(());
            }
            let decay = (-10. * dt).exp();
            let d = (1. - decay) / 10.;
            let delta = (
                m.speed.0.clamp(-3200. / cw, 3200. / cw) * d,
                m.speed.1.clamp(-3200. / ch, 3200. / ch) * d,
            );
            m.speed.0 *= decay;
            m.speed.1 *= decay;
            delta
        };
        let before = (self.space.x.floor(), self.space.y.floor());
        self.space.x += delta.0;
        self.space.y += delta.1;
        let dx = self.space.x.floor() - before.0;
        let dy = self.space.y.floor() - before.1;
        if dx == 0. && dy == 0. {
            return Ok(());
        }
        if dragging {
            if let Some(Drag::Marquee { start, .. }) = &mut self.space.drag {
                start.0 -= dx * cw;
                start.1 -= dy * ch;
            }
            if let Some(Selection::Drag(start, _)) = &mut self.space.snapshots {
                start.0 -= dx * cw;
                start.1 -= dy * ch;
            }
            // The camera is already dirty. Recompute the world-space grab,
            // then perform exactly one placement pass for this tick.
            self.space_motion_at(pointer, 0, true);
        }
        self.update_space_placements(false)?;
        self.request_redraw();
        Ok(())
    }
}

#[test]
fn edge_pan_is_symmetric_and_zero_in_the_middle() {
    assert_eq!(edge(0., 800.), -1.);
    assert_eq!(edge(776., 800.), 0.25);
    assert_eq!(edge(120., 800.), 0.);
}
