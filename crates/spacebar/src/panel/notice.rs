//! Keep the outgoing label until its last frame, even after the host clears it.
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(140);

pub(super) struct Fade {
    start: Instant,
    from: u8,
    to: u8,
}

impl Fade {
    pub(super) fn change(
        fade: &mut Option<Self>,
        old: &Option<String>,
        new: &mut Option<String>,
        now: Instant,
    ) {
        let hiding = fade.as_ref().is_some_and(|f| f.to == 0);
        if new.is_none() {
            if old.is_none() {
                return;
            }
            new.clone_from(old);
            if hiding {
                return;
            }
            let from = fade.as_ref().map_or(255, |f| f.opacity(now));
            *fade = Some(Self {
                start: now,
                from,
                to: 0,
            });
        } else if new != old || hiding {
            let from = if new == old {
                fade.as_ref().map_or(0, |f| f.opacity(now))
            } else {
                0
            };
            *fade = Some(Self {
                start: now,
                from,
                to: 255,
            });
        }
    }

    fn opacity(&self, now: Instant) -> u8 {
        let t = (now.duration_since(self.start).as_secs_f32() / DURATION.as_secs_f32()).min(1.);
        let t = t * t * (3. - 2. * t);
        (f32::from(self.from) * (1. - t) + f32::from(self.to) * t).round() as u8
    }

    pub(super) fn frame(fade: &mut Option<Self>, now: Instant) -> Option<u8> {
        let animation = fade.as_ref()?;
        let alpha = animation.opacity(now);
        if now.duration_since(animation.start) >= DURATION {
            *fade = None;
        }
        Some(alpha)
    }
}

#[test]
fn repeated_updates_do_not_restart_or_interrupt_the_fade() {
    let now = Instant::now();
    let mut fade = None;
    let mut label = Some("Move".into());
    Fade::change(&mut fade, &None, &mut label, now);
    let half = now + DURATION / 2;
    let mid = Fade::frame(&mut fade, half).unwrap();
    assert!((120..=135).contains(&mid));
    let mut next = None;
    Fade::change(&mut fade, &label, &mut next, half);
    assert_eq!(next, label);
    assert_eq!(Fade::frame(&mut fade, half), Some(mid));
    Fade::change(&mut fade, &label, &mut None, now + DURATION);
    assert_eq!(Fade::frame(&mut fade, half + DURATION), Some(0));
    assert!(fade.is_none());
}
