//! Tiny bursts around a changed label. The panel's frame callbacks pace the
//! animation, including one last repaint to erase it.
use super::{Action, Item, Run};
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_millis(330);
const MAX_BURSTS: usize = 6;

struct Burst {
    left: i32,
    right: i32,
    start: Instant,
}

#[derive(Default)]
pub(super) struct Particles(Vec<Burst>);

// Compare content, not position. Changes in a neighbor's width, hover data,
// and live pane coordinates during a drag shouldn't keep an animation alive.
fn changed(old: &Item, new: &Item) -> bool {
    old.text != new.text
        || old.tone != new.tone
        || old.marker != new.marker
        || old.selected != new.selected
        || old.progress != new.progress
        || old.tiles.len() != new.tiles.len()
        || old.battery != new.battery
        || !old.recent_output && new.recent_output
}

impl Particles {
    pub(super) fn active(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn update(&mut self, old: &[Run], new: &[Run], cell: u32, now: Instant) {
        if old.is_empty() {
            return;
        }
        for run in new {
            let item = &run.item;
            if item.quiet || matches!(item.action, Action::Status(_)) {
                continue;
            }
            if old
                .iter()
                .any(|r| r.item.action == item.action && !changed(&r.item, item))
            {
                continue;
            }
            // A focus change lights up the destination, not both tabs.
            if !item.selected
                && old
                    .iter()
                    .any(|r| r.item.selected && r.item.action == item.action)
            {
                continue;
            }
            let left = i32::from(run.start) * cell as i32;
            let right = i32::from(run.end) * cell as i32;
            if self.0.len() == MAX_BURSTS
                || self.0.iter().any(|b| {
                    b.left < right && b.right > left && now.duration_since(b.start) < LIFETIME / 2
                })
            {
                continue;
            }
            self.0.push(Burst {
                left,
                right,
                start: now,
            });
        }
    }

    pub(super) fn paint(
        &mut self,
        canvas: &mut [u8],
        size: (u32, u32, i32),
        [red, green, blue]: [u8; 3],
        now: Instant,
    ) -> Option<(i32, i32)> {
        let (w, h, unit) = (size.0 as i32, size.1 as i32, size.2);
        let mut first = w;
        let mut last = 0;
        self.0.retain(|b| {
            first = first.min((b.left - 21 * unit).max(0));
            last = last.max((b.right + 21 * unit).min(w));
            let age = now.saturating_duration_since(b.start);
            if age >= LIFETIME {
                return false;
            }
            let t = age.as_secs_f32() / LIFETIME.as_secs_f32();
            let travel = 1.0 - (1.0 - t).powi(3);
            let alpha = (1.0 - t * t) * 0.95;
            // Fan out from both edges, keeping the brightest stars clear of the text.
            for (edge, dir) in [(b.left, -1), (b.right, 1)] {
                for (dx, dy, radius) in [
                    (18, -3, 0),
                    (12, 9, 1),
                    (8, -12, 2),
                    (4, 14, 0),
                    (-8, 15, 0),
                    (-18, -15, 0),
                ] {
                    let x = edge + dir * (dx as f32 * unit as f32 * travel).round() as i32;
                    let y = h / 2
                        + (dy as f32 * (h as f32 / 36.) * (0.42 + 0.58 * travel)).round() as i32;
                    let radius = if t < 0.72 { radius * unit } else { 0 };
                    for py in (y - radius).max(0)..(y + unit + radius).min(h) {
                        let arm = if (y..y + unit).contains(&py) {
                            radius
                        } else {
                            0
                        };
                        for px in (x - arm).max(0)..(x + unit + arm).min(w) {
                            let at = ((py * w + px) * 4) as usize;
                            for (c, ink) in canvas[at..at + 3].iter_mut().zip([blue, green, red]) {
                                *c = (f32::from(*c) * (1. - alpha) + f32::from(ink) * alpha).round()
                                    as u8;
                            }
                        }
                    }
                }
            }
            true
        });
        (last > first).then_some((first, last - first))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Model, Settings, Tone, Update};

    fn label(start: u16, text: &str) -> Run {
        Run {
            item: Item::new(text, Tone::Normal),
            start,
            end: start + 3,
        }
    }

    #[test]
    fn only_a_visible_change_creates_a_burst() {
        let now = Instant::now();
        let mut particles = Particles::default();
        let old = [label(1, "45%")];
        particles.update(&[], &old, 12, now);
        particles.update(&old, &[label(2, "45%")], 12, now);
        let mut model = Model::default();
        for name in ["memory", "cpu", "clock", "temperature", "disk"] {
            model.update(
                Update::Module(name.into(), Some(Item::new("new", Tone::Normal))),
                &Settings::default(),
            );
            let mut quiet = label(1, "");
            quiet.item = model.modules[name][0].clone();
            particles.update(&old, &[quiet], 12, now);
        }
        assert!(!particles.active());
        for _ in 0..20 {
            particles.update(&old, &[label(1, "46%")], 12, now);
        }
        assert_eq!(particles.0.len(), 1);
    }

    #[test]
    fn switching_tabs_only_lights_the_destination() {
        let mut a = label(1, "1");
        a.item.action = Action::Api("tab.focus", 1.into());
        let mut b = label(8, "2");
        b.item.action = Action::Api("tab.focus", 2.into());
        a.item.selected = true;
        let old = [a.clone(), b.clone()];
        a.item.selected = false;
        b.item.selected = true;
        let mut particles = Particles::default();
        particles.update(&old, &[a, b], 10, Instant::now());
        assert_eq!(particles.0.len(), 1);
        assert_eq!(particles.0[0].left, 80);
    }

    #[test]
    fn bursts_clip_and_damage_the_last_clear_frame_then_stop() {
        let now = Instant::now();
        for scale in 1..=4 {
            let mut p = Particles::default();
            let size = (36, 16, scale);
            p.update(&[label(0, "old")], &[label(0, "new")], 12, now);
            let mut buf = vec![0; 36 * 16 * 4];
            let color = [246, 196, 83];
            assert_eq!(
                p.paint(&mut buf, size, color, now + LIFETIME / 3),
                Some((0, 36))
            );
            assert!(buf.iter().any(|b| *b != 0));
            buf.fill(0);
            assert_eq!(
                p.paint(&mut buf, size, color, now + LIFETIME),
                Some((0, 36))
            );
            assert!(buf.iter().all(|b| *b == 0));
            assert!(!p.active());
            assert_eq!(p.paint(&mut buf, size, color, now + LIFETIME), None);
        }
    }
}
