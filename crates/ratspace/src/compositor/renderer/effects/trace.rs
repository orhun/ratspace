//! Two half-second samples per Braille cell. Keep counts only, never pane text.
use std::time::{Duration, Instant};

const SAMPLE: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct Trace {
    start: Option<Instant>,
    counts: [u8; 8],
}

impl Trace {
    fn advance(&mut self, now: Instant) {
        let start = self.start.get_or_insert(now);
        let elapsed = now.saturating_duration_since(*start);
        if elapsed < SAMPLE {
            return;
        }
        let steps = elapsed.as_millis() / SAMPLE.as_millis();
        if steps >= 8 {
            self.counts.fill(0);
            *start = now;
        } else {
            let n = steps as usize;
            self.counts.copy_within(n.., 0);
            self.counts[8 - n..].fill(0);
            *start += SAMPLE * n as u32;
        }
    }

    pub(super) fn record(&mut self, now: Instant, count: u8) {
        self.advance(now);
        self.counts[7] = self.counts[7].saturating_add(count);
    }

    pub(super) fn sample(&mut self, now: Instant) -> Option<([char; 4], Instant)> {
        self.advance(now);
        // Ignore an isolated update such as a cursor move or prompt redraw.
        if self.counts.iter().map(|&n| u16::from(n)).sum::<u16>() < 2 {
            return None;
        }
        let height = |n| match n {
            0 => 0,
            1 => 1,
            2..=3 => 2,
            4..=7 => 3,
            _ => 4,
        };
        let dots = std::array::from_fn(|i| {
            let left = [0, 0x40, 0x44, 0x46, 0x47][height(self.counts[i * 2])];
            let right = [0, 0x80, 0xa0, 0xb0, 0xb8][height(self.counts[i * 2 + 1])];
            char::from_u32(0x2800 + left + right).unwrap()
        });
        Some((dots, self.start? + SAMPLE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_tracks_bursts_and_expires_without_a_timer_per_pane() {
        let mut trace = Trace::default();
        let now = Instant::now();
        trace.record(now, 1);
        assert!(trace.sample(now).is_none());
        trace.record(now, u8::MAX);
        let (dots, next) = trace.sample(now).unwrap();
        assert_eq!(dots[3], '⢸');
        assert_eq!(next, now + SAMPLE);
        trace.record(next, 2);
        assert_eq!(trace.sample(next).unwrap().0[3], '⣧');
        assert!(trace.sample(now + SAMPLE * 9).is_none());
    }
}
