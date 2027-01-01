//! One feedback loop per viewer. ACKs include capture, encode, transport and display.
//! Back off quickly but require sustained recovery before increasing the bitrate.
use std::time::Duration;
#[derive(Default)]
pub(super) struct Pacing {
    level: u8,
    good: u8,
    slow: u8,
}
impl Pacing {
    pub fn feedback(&mut self, delay: Duration) {
        let ms = delay.as_millis();
        if ms > 150 {
            self.good = 0;
            self.slow += 1;
            if self.slow >= 2 || ms > 350 {
                self.level = (self.level + 1).min(2);
                self.slow = 0;
            }
        } else {
            self.slow = 0;
            if self.level > 0 && ms < 85 {
                self.good += 1;
                if self.good == 6 {
                    self.level -= 1;
                    self.good = 0;
                }
            } else {
                self.good = 0;
            }
        }
    }
    pub fn divisor(&self) -> u16 {
        1 << self.level
    }
    pub fn interval(&self, thumbnail: bool) -> Duration {
        Duration::from_millis((32 << self.level).max(if thumbnail { 65 } else { 0 }))
    }
}

#[test]
fn weak_link_reserves_interactive_capacity_and_recovers_without_oscillating() {
    let mut link = Pacing::default();
    let mut elapsed = 0;
    for ms in [180, 25, 180, 210, 600, 25, 120, 160, 40] {
        link.feedback(Duration::from_millis(ms));
        elapsed += link.interval(false).as_millis();
    }
    assert_eq!(link.divisor(), 4);
    assert!(elapsed > 600);
    for _ in 0..12 {
        link.feedback(Duration::from_millis(30));
    }
    assert_eq!(link.divisor(), 1);
    assert_eq!(link.interval(false).as_millis(), 32);
}
