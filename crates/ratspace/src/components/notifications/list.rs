//! Two-line inbox rows. Leave the last column free for the scrollbar.
use super::{BLUE, MUTED, Row};
use crate::components::monitor::{PANEL, SELECTED, TEXT};
use ratspace_component::prelude::*;
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn clip(text: &str, width: usize) -> Cow<'_, str> {
    if text.width() <= width {
        return text.into();
    }
    let mut end = 0;
    let mut used = 0;
    for g in text.graphemes(true) {
        used += g.width();
        if used >= width {
            break;
        }
        end += g.len();
    }
    format!("{}…", text[..end].trim_end()).into()
}

fn connection(body: &str, width: usize) -> Option<String> {
    let (from, to) = body.split_once(" → ")?;
    let compact = |s: &str| s.find(" • /").unwrap_or(s.len());
    let from = &from[..compact(from)];
    let mut to = &to[..compact(to)];
    if let Some((host, name)) = to.split_once(" · ")
        && host.contains(':')
        && from
            .split_once(" · ")
            .is_some_and(|(other, _)| host == other)
    {
        to = name;
    }
    let room = width.saturating_sub(3);
    let left = from
        .width()
        .min((room / 2).max(room.saturating_sub(to.width())));
    Some(format!("{} → {}", clip(from, left), clip(to, room - left)))
}

fn detail(row: &Row, width: usize) -> String {
    if matches!(
        row.label.as_str(),
        "Ratspace · Connected" | "Ratspace · Disconnected" | "Ratspace · Reconnected"
    ) && let Some(link) = connection(&row.detail, width)
    {
        return link;
    }
    let mut text = row.detail.as_str();
    if row.label.starts_with("Codex") {
        text = crate::agent::thread_title(text);
    }
    if text.starts_with('/')
        && text.width() > width
        && let Some((_, name)) = text.rsplit_once('/')
    {
        return format!("…/{name}");
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn status(row: &Row, selected: bool, width: usize) -> &str {
    match row.value.as_str() {
        "↵ Read" | "History" if !selected || width < 24 => "",
        "Task finished" if width < 30 => "Done",
        "Task failed" if width < 30 => "Failed",
        "Needs attention" if width < 30 => "Attention",
        "Component opened" | "Terminal opened" | "Window opened" if width < 35 => "Opened",
        "Terminal closed" | "Window closed" if width < 35 => "Closed",
        "Command started" if width < 35 => "Started",
        "Command exited" if width < 35 => "Exited",
        other => other,
    }
}

pub(in crate::components) fn draw_row(
    buf: &mut Buffer,
    top: Rect,
    bottom: Option<Rect>,
    row: &Row,
    selected: bool,
) {
    let time = row.time.as_deref().unwrap_or("");
    let gutter = if top.width < 23 {
        0
    } else {
        time.len().max(5) + 2
    };
    let width = usize::from(top.width).saturating_sub(gutter + 3);
    let bg = if selected { SELECTED } else { PANEL };
    for line in [Some(top), bottom].into_iter().flatten() {
        buf.set_style(line, Style::default().bg(bg));
        if selected {
            buf.set_string(line.x, line.y, "▎", BLUE);
        }
    }
    if gutter > 0 {
        buf.set_string(top.x + 1, top.y, time, MUTED);
    }
    if width == 0 {
        return;
    }
    let x = top.x + 1 + gutter as u16;
    let label = row.label.strip_prefix("Ratspace · ").unwrap_or(&row.label);
    let value = status(row, selected, width);
    let value = if value.width() + 5 > width { "" } else { value };
    let available = width.saturating_sub(value.width() + usize::from(!value.is_empty()));
    let title = clip(label, available);
    buf.set_string(x, top.y, title.as_ref(), Style::default().fg(TEXT).bold());
    if !value.is_empty() {
        buf.set_string(x + (width - value.width()) as u16, top.y, value, row.color);
    }
    if let Some(line) = bottom {
        let detail = detail(row, width);
        let text = clip(&detail, width);
        buf.set_string(
            x,
            line.y,
            text.as_ref(),
            if selected { TEXT } else { MUTED },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(width: u16, row: &Row, selected: bool) -> [String; 2] {
        let area = Rect::new(0, 0, width, 2);
        let mut buf = Buffer::empty(area);
        let mut lines = area.rows();
        draw_row(&mut buf, lines.next().unwrap(), lines.next(), row, selected);
        assert_eq!(buf[(width - 1, 0)].symbol(), " ");
        [0, 1].map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect())
    }

    #[test]
    fn inbox_keeps_both_endpoints_and_hides_repeated_actions() {
        let mut row = Row {
            label: "Ratspace · Disconnected".into(),
            detail:
                "host:work · Codex · Prepare for a new release → host:work · Runner • /home/demo"
                    .into(),
            value: "↵ Read".into(),
            color: BLUE,
            time: Some("19:48".into()),
            review: None,
            key: String::new(),
            target: String::new(),
        };
        let [title, body] = render(61, &row, true);
        assert!(title.contains("19:48  Disconnected"));
        assert!(title.contains("↵ Read"));
        assert!(body.contains("→ Runner"));
        assert_eq!(body.matches("host:work").count(), 1);
        assert!(!body.contains("/home"));
        assert!(!render(61, &row, false)[0].contains("Read"));
        for width in 3..=64 {
            render(width, &row, true);
        }
        row.label = "Codex · host:work".into();
        row.value = "Task finished".into();
        row.detail = "Prepare the release           │  GP".into();
        let [title, body] = render(61, &row, false);
        assert!(title.contains("Task finished"));
        assert_eq!(body.trim(), "Prepare the release");
    }
}
