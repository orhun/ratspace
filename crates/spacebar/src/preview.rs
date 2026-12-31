//! Small, read-only views. The system sampler supplies measurements, never
//! formatted bar strings, so compact formats and clipping do not affect them.
use super::Tone;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style, Stylize},
    symbols::Marker,
    text::Line,
    widgets::{
        Axis, Chart, Dataset, GraphType, LineGauge, List, Paragraph, Widget, Wrap,
        calendar::{CalendarEventStore, Monthly},
    },
};
use std::{collections::VecDeque, time::Instant};
use time::Date;

#[derive(Debug, PartialEq)]
pub(super) struct Meter {
    pub name: String,
    pub percent: u16,
    pub caption: String,
    pub tone: Tone,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Latency {
    pub name: String,
    pub ms: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Preview {
    Calendar(Date),
    Meters(Vec<Meter>),
    Trend {
        name: &'static str,
        value: String,
        points: Vec<(f64, f64)>,
        tone: Tone,
    },
    Network {
        interface: String,
        traffic: Vec<String>,
        sessions: Vec<Latency>,
    },
    List(String, Vec<String>),
    Detail(String, String),
}

#[derive(Default)]
pub(super) struct History(VecDeque<(Instant, f64)>);

impl History {
    pub fn record(
        &mut self,
        name: &'static str,
        value: String,
        sample: f64,
        tone: Tone,
    ) -> Preview {
        let now = Instant::now();
        // Keep real time on the horizontal axis, including slower sensors.
        while self.0.len() >= 31
            || self
                .0
                .front()
                .is_some_and(|(t, _)| now.duration_since(*t).as_secs_f64() > 60.)
        {
            self.0.pop_front();
        }
        self.0.push_back((now, sample));
        let points = self
            .0
            .iter()
            .map(|(at, y)| (-now.duration_since(*at).as_secs_f64(), *y))
            .collect();
        Preview::Trend {
            name,
            value,
            points,
            tone: tone.highlight(),
        }
    }
}

fn heading(buf: &mut Buffer, row: u16, title: Line<'_>, value: &str, color: Color) {
    let area = Rect::new(1, row, buf.area.width.saturating_sub(2), 1);
    let value = Line::from(value).fg(color).bold().right_aligned();
    let value_width = area.width.min(value.width() as u16);
    let space = area.width.saturating_sub(value_width + 1);
    title.render(
        Rect {
            width: space,
            ..area
        },
        buf,
    );
    value.render(
        Rect::new(area.right() - value_width, row, value_width, 1),
        buf,
    );
}

fn wrapped(text: &str) -> Paragraph<'_> {
    Paragraph::new(text).wrap(Wrap { trim: true })
}

fn meter_height(row: &Meter) -> u16 {
    2 + wrapped(&row.caption).line_count(29).clamp(1, 2) as u16
}

impl Preview {
    pub fn size(&self) -> (u16, u16) {
        match self {
            Self::Calendar(date) => (
                24,
                calendar(*date, Color::Reset, Color::Reset, Color::Reset).height(),
            ),
            Self::Meters(rows) => (
                31,
                rows.iter()
                    .map(|r| meter_height(r) + 1)
                    .sum::<u16>()
                    .saturating_sub(1),
            ),
            Self::Detail(_, text) => (32, 1 + wrapped(text).line_count(30).clamp(1, 6) as u16),
            Self::Trend { .. } => (32, 7),
            Self::Network {
                traffic, sessions, ..
            } => {
                let extra = if sessions.is_empty() {
                    0
                } else {
                    2 + sessions.len() as u16
                };
                (32, 1 + traffic.len() as u16 + extra)
            }
            Self::List(_, rows) => (32, rows.len() as u16 + 1),
        }
    }

    pub fn paint(&self, buf: &mut Buffer, color: impl Fn(Tone) -> Color, background: Color) {
        let accent = color(Tone::Accent);
        let muted = color(Tone::Muted);
        let width = buf.area.width;
        match self {
            Self::Calendar(date) => {
                let month = calendar(*date, accent, muted, background);
                let x = width.saturating_sub(month.width()) / 2;
                (&month).render(
                    Rect::new(x, 0, month.width().min(width), buf.area.height),
                    buf,
                );
            }
            Self::Meters(rows) => {
                let mut y = 0;
                for row in rows {
                    let highlight = color(row.tone);
                    heading(
                        buf,
                        y,
                        Line::from(row.name.as_str()).bold(),
                        &format!("{}%", row.percent),
                        highlight,
                    );
                    LineGauge::default()
                        .label("")
                        .ratio(f64::from(row.percent.min(100)) / 100.)
                        .filled_symbol("━")
                        .unfilled_symbol("─")
                        .filled_style(Style::new().fg(highlight))
                        .unfilled_style(Style::new().fg(muted))
                        .render(Rect::new(0, y + 1, width - 1, 1), buf);
                    let height = meter_height(row);
                    wrapped(&row.caption)
                        .fg(muted)
                        .render(Rect::new(1, y + 2, width - 2, height - 2), buf);
                    y += height + 1;
                }
            }
            Self::Trend {
                name,
                value,
                points,
                tone,
            } => {
                let accent = color(*tone);
                heading(buf, 0, Line::from(*name).bold(), value, accent);
                let (min, max) = points
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &(_, v)| {
                        (lo.min(v), hi.max(v))
                    });
                let step = if *name == "Memory" { 0.1 } else { 1.0 };
                let low = ((min / step).floor() - 1.) * step;
                let low = if min >= 0. { low.max(0.) } else { low };
                let seconds = (-points[0].0 / 5.).ceil().clamp(1., 12.) * 5.;
                let high = ((max / step).ceil() + 1.) * step;
                let label = |n: f64| {
                    if step < 1. {
                        format!("{n:.1}")
                    } else {
                        format!("{n:.0}")
                    }
                };
                let trend = Dataset::default()
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(Style::new().fg(accent))
                    .data(points);
                let end = Dataset::default()
                    .marker(Marker::Dot)
                    .style(Style::new().fg(accent))
                    .data(&points[points.len() - 1..]);
                Chart::new(vec![trend, end])
                    .x_axis(
                        Axis::default()
                            .bounds([-seconds, 0.])
                            .labels([format!("−{seconds:.0}s"), "now".to_owned()])
                            .style(Style::new().fg(muted)),
                    )
                    .y_axis(
                        Axis::default()
                            .bounds([low, high])
                            .labels([label(low), label(high)])
                            .style(Style::new().fg(muted)),
                    )
                    .render(Rect::new(1, 1, width - 2, 6), buf);
            }
            Self::Detail(title, text) => {
                Line::from(title.as_str())
                    .bold()
                    .fg(accent)
                    .render(Rect::new(1, 0, width - 2, 1), buf);
                wrapped(text).render(Rect::new(1, 1, width - 2, buf.area.height - 1), buf);
            }
            Self::Network {
                interface,
                traffic,
                sessions,
            } => {
                let row = |y| Rect::new(1, y, width - 2, 1);
                Line::from(format!("Network · {interface}"))
                    .bold()
                    .fg(accent)
                    .render(row(0), buf);
                for (i, label) in traffic.iter().enumerate() {
                    Line::from(label.as_str()).render(row(i as u16 + 1), buf);
                }
                if !sessions.is_empty() {
                    let top = traffic.len() as u16 + 2;
                    Line::from("Session latency")
                        .bold()
                        .fg(accent)
                        .render(row(top), buf);
                    for (i, session) in sessions.iter().enumerate() {
                        let time = session
                            .ms
                            .map_or_else(|| "…".into(), |ms| format!("{ms} ms"));
                        let label = Line::from(session.name.as_str()).fg(color(Tone::Normal));
                        heading(buf, top + i as u16 + 1, label, &time, accent);
                    }
                }
            }
            Self::List(title, rows) => {
                Line::from(title.as_str())
                    .bold()
                    .fg(accent)
                    .render(Rect::new(1, 0, width - 2, 1), buf);
                List::new(rows.iter().map(String::as_str))
                    .render(Rect::new(1, 1, width - 2, rows.len() as u16), buf);
            }
        }
    }
}

fn calendar(
    date: Date,
    accent: Color,
    muted: Color,
    background: Color,
) -> Monthly<'static, CalendarEventStore> {
    let mut events = CalendarEventStore::default();
    events.add(date, Style::default().fg(background).bg(accent).bold());
    Monthly::new(date, events)
        .show_month_header(Style::new().fg(accent).bold())
        .show_weekdays_header(Style::new().fg(muted))
        .show_surrounding(Style::new().fg(muted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn render(preview: &Preview) -> Buffer {
        let (width, height) = preview.size();
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        preview.paint(&mut buf, |_| Color::Yellow, Color::Black);
        buf
    }

    #[test]
    fn network_card_keeps_latency_visible_after_long_session_names() {
        let mut network = Preview::Network {
            interface: "eth0".into(),
            traffic: vec!["Received   2 GiB".into(), "Sent       4 MiB".into()],
            sessions: vec![],
        };
        assert_eq!(network.size(), (32, 3));
        if let Preview::Network { sessions, .. } = &mut network {
            sessions.push(Latency {
                name: "workstation:very-long-session-name".into(),
                ms: Some(126),
            });
            sessions.push(Latency {
                name: "home:build".into(),
                ms: None,
            });
        }
        let buf = render(&network);
        let line = |y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        };
        assert_eq!(line(4).trim(), "Session latency");
        assert!(line(5).trim_end().ends_with("126 ms"));
        assert!(line(6).contains("home:build"));
        assert!(line(6).trim_end().ends_with('…'));
    }

    #[test]
    fn chart_starts_with_one_point_and_bounds_its_history() {
        let mut history = History::default();
        history
            .0
            .push_back((Instant::now() - Duration::from_secs(65), 99.));
        let first = history.record("CPU", "0%".into(), 0., Tone::Normal);
        assert_eq!(history.0.len(), 1);
        assert!(
            render(&first)
                .content
                .iter()
                .any(|cell| cell.symbol() == "•")
        );
        for _ in 0..50 {
            history.record("CPU", "0%".into(), 0., Tone::Normal);
        }
        assert_eq!(history.0.len(), 31);
    }

    #[test]
    fn trend_uses_the_warning_color_for_the_value_and_chart() {
        let tone = Tone::Color([42, 24, 42]);
        let preview = History::default().record("CPU", "95%".into(), 95., tone);
        let (width, height) = preview.size();
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        preview.paint(
            &mut buf,
            |t| if t == tone { Color::Red } else { Color::Yellow },
            Color::Black,
        );
        for symbol in ["%", "•"] {
            assert!(
                buf.content
                    .iter()
                    .any(|cell| cell.symbol() == symbol && cell.fg == Color::Red)
            );
        }
    }

    #[test]
    fn amplified_audio_caps_the_gauge_but_keeps_its_label() {
        let buf = render(&Preview::Meters(vec![Meter {
            name: "Volume".into(),
            percent: 143,
            caption: "Headphones".into(),
            tone: Tone::Warning,
        }]));
        let text = buf
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("143%"));
        assert!(text.contains("Headphones"));
        assert!(text.contains("━━━━━"));
    }

    #[test]
    fn calendar_highlights_today_even_in_the_sixth_week() {
        let date = Date::from_calendar_date(2026, time::Month::May, 31).unwrap();
        let buf = render(&Preview::Calendar(date));
        let day = buf
            .content
            .iter()
            .filter(|cell| cell.bg == Color::Yellow)
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert_eq!(day.trim(), "31");
    }
}
