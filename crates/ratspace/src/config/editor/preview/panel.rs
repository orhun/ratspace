//! Fixed sample metrics keep the preview independent of the host and custom commands.
use super::{Editor, Item, Target, line};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::Style,
    widgets::{Block, Clear, Gauge, Widget},
};
use unicode_width::UnicodeWidthStr;

impl Editor {
    fn battery(&self) -> String {
        self.text("spacebar.battery", "format")
            .replace("{icon}", "▰")
            .replace("{percent}", "82")
            .replace("{remaining}", "4h")
    }

    fn disk(&self) -> String {
        let path = self
            .doc
            .get("spacebar.disk", "paths")
            .and_then(Item::as_array)
            .and_then(|a| a.get(0))
            .and_then(toml_edit::Value::as_str)
            .unwrap_or("/");
        self.text("spacebar.disk", "format")
            .replace("{path}", path)
            .replace("{available}", "18G")
    }

    pub(super) fn widget(&self, buf: &mut Buffer, r: Rect) -> bool {
        let section = self.section();
        let (level, label, low) = match section {
            "spacebar.cpu" => (62, "CPU   62%".to_string(), false),
            "spacebar.memory" => (45, "Memory   45%".into(), false),
            "spacebar.temperature" => (70, "Temperature   70°C".into(), false),
            "spacebar.volume" => (40, "Volume   40%".into(), false),
            "spacebar.disk" => (18, self.disk(), true),
            "spacebar.battery" => (82, self.battery(), true),
            _ => return false,
        };
        let limit = self.number(section, "warning");
        let warning = limit > 0 && if low { level <= limit } else { level >= limit };
        let theme = "spacebar.theme";
        let fill = if warning {
            self.text(section, "warning_color")
                .parse()
                .unwrap_or_else(|_| self.color(theme, "warning"))
        } else {
            self.color(theme, "accent")
        };
        let width = (r.width - 4).min(42);
        let area = Rect::new(
            r.x + (r.width - width) / 2,
            r.y + (r.height - 3) / 2,
            width,
            3,
        );
        Clear.render(area, buf);
        let style = Style::new()
            .fg(self.color(theme, "foreground"))
            .bg(self.color(theme, "background"));
        Gauge::default()
            .block(Block::bordered().title(" Example "))
            .style(style)
            .gauge_style(style.fg(fill))
            .percent(level)
            .label(label)
            .render(area, buf);
        true
    }

    pub(super) fn panel(&mut self, buf: &mut Buffer, r: Rect) {
        let style = Style::new()
            .bg(self.color("spacebar.theme", "background"))
            .fg(self.color("spacebar.theme", "foreground"));
        Clear.render(r, buf);
        buf.set_style(r, style);
        self.hits.push((r, Target::Section("spacebar")));
        let gap = (self.number("spacebar.theme", "spacing") / 12).clamp(1, 5);
        let mut left_end = r.x;
        let mut right_start = r.right();
        for side in ["center", "left", "right"] {
            let items = self.doc.get("spacebar", side).and_then(Item::as_array);
            let Some(items) = items else {
                continue;
            };
            let labels = items
                .iter()
                .filter_map(toml_edit::Value::as_str)
                .map(|name| {
                    let label = match name {
                        "session" => "✦ orbit",
                        "remotes" => "mars",
                        "tabs"
                            if self.section() == "spacebar.tabs"
                                && self.flag("spacebar.tabs", "layout_preview") =>
                        {
                            " 1 ▥  2 ▤  3 ▣ "
                        }
                        "tabs" => " 1  2  3 ",
                        "cpu" => "CPU 8%",
                        "memory" => "4 GiB",
                        "battery" => return (name, self.battery()),
                        "network" => "WiFi",
                        "bluetooth" => "BT",
                        "volume" => "♪ 40%",
                        "disk" => return (name, self.disk()),
                        "live" | "activity" => "",
                        "clock" => {
                            let fmt = self.text("spacebar.clock", "format");
                            let mut output = String::new();
                            if chrono::Local::now()
                                .format(fmt)
                                .write_to(&mut output)
                                .is_err()
                            {
                                output = "Invalid format".into();
                            }
                            return (name, output);
                        }
                        other => other,
                    };
                    (name, label.to_owned())
                })
                .filter(|(_, l)| !l.is_empty())
                .collect::<Vec<_>>();
            let mut labels = labels;
            let available = match side {
                "left" => left_end.saturating_sub(r.x + 1),
                "right" => r.right() - right_start,
                _ => r.width,
            };
            let total = |items: &[(&str, String)]| {
                items
                    .iter()
                    .map(|(_, l)| l.width() + usize::from(gap))
                    .sum::<usize>()
                    .saturating_sub(usize::from(gap))
            };
            while total(&labels) > available as usize && labels.len() > 1 {
                if side == "right" {
                    labels.remove(0);
                } else {
                    labels.pop();
                }
            }
            let width = total(&labels).min(available as usize) as u16;
            let mut x = match side {
                "right" => r.right() - width,
                "center" => r.x + (r.width - width) / 2,
                _ => r.x + 1,
            };
            if side == "center" {
                left_end = x.saturating_sub(1);
                right_start = (x + width + 1).min(r.right());
            }
            let end = x + width;
            for (name, label) in labels {
                let target = match name {
                    "tabs" => "spacebar.tabs",
                    "cpu" => "spacebar.cpu",
                    "memory" => "spacebar.memory",
                    "battery" => "spacebar.battery",
                    "volume" => "spacebar.volume",
                    "disk" => "spacebar.disk",
                    "clock" => "spacebar.clock",
                    _ => "spacebar",
                };
                let width = (label.width().min(end.saturating_sub(x) as usize)) as u16;
                let area = Rect::new(x, r.y, width, 1);
                line(
                    buf,
                    area,
                    &label,
                    if name == "tabs" {
                        style.fg(self.color("spacebar.theme", "accent")).bold()
                    } else {
                        style
                    },
                );
                // Demonstrate a tab switch in the miniature without changing the layout.
                if name == "tabs"
                    && self.section() == "spacebar.theme"
                    && self.name() == "particles"
                    && self.animate()
                    && width >= 9
                {
                    let elapsed = self.started.elapsed().as_millis();
                    let selected = x + 1 + 3 * ((elapsed / 1500) % 3) as u16;
                    let accent = self.color("spacebar.theme", "accent");
                    buf[(selected, r.y)].set_style(
                        style
                            .bg(accent)
                            .fg(self.color("spacebar.theme", "background")),
                    );
                    if self.flag("spacebar.theme", "particles") && elapsed % 1500 < 330 {
                        let star = if elapsed % 1500 < 165 { "✦" } else { "·" };
                        for edge in [selected - 1, selected + 1] {
                            buf[(edge, r.y)].set_symbol(star).set_fg(accent);
                        }
                    }
                }
                self.hits.push((area, Target::Section(target)));
                x = x.saturating_add(width + gap);
            }
        }
    }
}
