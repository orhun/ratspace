//! Numeric controls share their scale between the mouse, arrow keys and preview.
use super::Editor;
use crate::config::NotificationConfig;
use toml_edit::Value;

#[derive(Clone, Copy)]
pub(super) struct Slider {
    min: f64,
    max: f64,
    step: f64,
    float: bool,
}

impl Editor {
    pub(super) fn slider(&self, key: &str) -> Option<Slider> {
        let section = self.section();
        let range = |min, max, step, float| {
            Some(Slider {
                min,
                max,
                step,
                float,
            })
        };
        let integer = |min, max| range(min, max, 1., false);
        match (section, key) {
            ("theme", "pane_opacity") => range(0., 1., 0.01, true),
            ("pointer", "mouse_acceleration" | "touchpad_acceleration") => {
                range(-1., 1., 0.05, true)
            }
            ("pointer", "touchpad_scroll_speed") => range(0.1, 10., 0.1, true),
            ("pointer", "cursor_size") => integer(8., 256.),
            ("pointer", "hover_focus_delay_ms") => integer(0., 5000.),
            ("compositor.animations", name) if name.ends_with("_ms") => {
                let current = self.doc.get(section, key)?.as_integer()?;
                integer(0., current.max(1000) as f64)
            }
            ("output", "scale") => range(1., 4., 0.05, true),
            ("output", "max_fps") => integer(10., 1000.),
            ("theme.space", "twinkle_strength") => integer(0., 255.),
            ("font", "size") | ("bar", "font_size") => range(1., 256., 1., true),
            ("notifications", key) => {
                let bounds = match key {
                    "timeout" => NotificationConfig::TIMEOUT,
                    "font_size" => NotificationConfig::FONT_SIZE,
                    "width" => NotificationConfig::WIDTH,
                    "margin" => NotificationConfig::MARGIN,
                    "max_visible" => NotificationConfig::COUNT,
                    _ => return None,
                };
                integer(f64::from(*bounds.start()), f64::from(*bounds.end()))
            }
            ("spacebar.theme", "spacing") => integer(0., 256.),
            ("spacebar.theme", "height") => integer(
                self.numeric(section, "font_size")
                    .unwrap_or(6.)
                    .ceil()
                    .clamp(12., 256.),
                256.,
            ),
            ("spacebar.theme", "font_size") => range(
                6.,
                self.numeric(section, "height")
                    .unwrap_or(36.)
                    .clamp(6., 256.),
                1.,
                true,
            ),
            (
                "spacebar.memory" | "spacebar.cpu" | "spacebar.disk" | "spacebar.battery",
                "warning",
            ) => integer(0., 100.),
            _ => None,
        }
    }

    pub(super) fn numeric(&self, section: &str, key: &str) -> Option<f64> {
        if self.section() == section
            && self.name() == key
            && let Some(edit) = &self.edit
            && let Ok(n) = edit.text.parse::<f64>()
            && n.is_finite()
        {
            return Some(n);
        }
        let value = self.doc.get(section, key)?;
        value
            .as_float()
            .or_else(|| value.as_integer().map(|n| n as f64))
    }
}

impl Slider {
    fn value(self, n: f64) -> Value {
        let n = (n.clamp(self.min, self.max) * 100.).round() / 100.;
        if self.float {
            Value::from(n)
        } else {
            Value::from(n.round() as i64)
        }
    }

    pub fn adjust(self, n: f64, forward: bool) -> Value {
        self.value(n + if forward { self.step } else { -self.step })
    }

    pub fn at(self, fraction: f64) -> Value {
        let steps = ((self.max - self.min) * fraction / self.step).round();
        self.value(self.min + steps * self.step)
    }

    pub fn fraction(self, n: f64) -> f64 {
        if self.min == self.max {
            1.
        } else {
            ((n - self.min) / (self.max - self.min)).clamp(0., 1.)
        }
    }
}
