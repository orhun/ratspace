//! Scrollable fields, list entries and the active inline editor.
use super::{Editor, Focus, Palette, Target, controls, line, row, themes, window};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, BorderType, Widget},
};
use toml_edit::{Item, Value};
use unicode_width::UnicodeWidthStr;

fn short(value: &Value) -> String {
    if let Some(t) = value.as_inline_table()
        && let Some(key) = t.get("key").and_then(Value::as_str)
    {
        let mods = t
            .get("with")
            .and_then(Value::as_str)
            .map_or_else(String::new, |m| format!("{}+", m.replace('|', "+")));
        let action = t
            .get("action")
            .and_then(Value::as_str)
            .or_else(|| t.get("command")?.as_array()?.get(0)?.as_str())
            .unwrap_or_default();
        let component = t
            .get("component")
            .and_then(Value::as_str)
            .unwrap_or_default();
        format!("{:<21}  {action} {component}", format!("{mods}{key}"))
    } else if let Some(text) = value.as_str() {
        text.to_owned()
    } else if let Some(flag) = value.as_bool() {
        if flag { "on" } else { "off" }.into()
    } else if let Some(array) = value.as_array() {
        if array.iter().all(Value::is_str) && !array.is_empty() {
            array
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" · ")
        } else {
            format!("{} entries", array.len())
        }
    } else {
        let mut bare = value.clone();
        bare.decor_mut().clear();
        bare.to_string()
    }
}

impl Editor {
    pub(super) fn settings(&mut self, buf: &mut Buffer, area: Rect, p: Palette) {
        let items = self.focus == Focus::Items;
        let value = items.then(|| self.value());
        let array = value.as_ref().and_then(Value::as_array);
        let adding = self.edit.as_ref().is_some_and(|e| e.assignment);
        let count = array.map_or(self.fields.len() + usize::from(adding), |a| a.len() + 1);
        let current = if adding {
            self.fields.len()
        } else if items {
            self.item
        } else {
            self.field
        };
        let title = if items {
            format!(" {}.{} ", self.section(), self.name())
        } else {
            format!(" {} ", self.section())
        };
        let frame = Block::bordered()
            .border_type(BorderType::Rounded)
            .title(title)
            .border_style(Style::new().fg(if self.focus == Focus::Groups {
                p.muted
            } else {
                p.value
            }));
        let body = frame.inner(area);
        frame.render(area, buf);
        if body.is_empty() {
            return;
        }
        if count == 0 {
            line(buf, body, "  + Add entry", Style::new().fg(p.value));
            self.hits.push((row(body, 0), Target::Row(0)));
            return;
        }
        let extra = if self.edit.as_ref().is_some_and(|e| e.channel.is_some()) {
            4.min(body.height - 1)
        } else {
            0
        };
        let visible = (body.height - extra) as usize;
        if self.focus != Focus::Groups {
            self.page = visible;
        }
        if count > visible {
            let label = format!(" {}/{} ", current + 1, count);
            line(
                buf,
                Rect::new(
                    area.right() - label.len() as u16 - 2,
                    area.y,
                    label.len() as u16,
                    1,
                ),
                &label,
                Style::new().fg(p.value),
            );
        }
        let top =
            window(current, count, body.height as usize).max((current + 1).saturating_sub(visible));
        for (offset, i) in (top..count).take(visible).enumerate() {
            let r = row(body, offset as u16 + if i > current { extra } else { 0 });
            let selected = current == i && self.focus != Focus::Groups;
            let style = if selected {
                Style::new().bg(p.selected).fg(p.accent)
            } else {
                Style::new().fg(p.text)
            };
            buf.set_style(r, style);
            self.hits.push((r, Target::Row(i)));
            if selected
                && (items || adding)
                && let Some(edit) = &self.edit
            {
                line(buf, r, "› ", style);
                controls::input(buf, Rect::new(r.x + 2, r.y, r.width - 2, 1), edit, p);
            } else if let Some(array) = array {
                let text = array.get(i).map_or_else(|| "+ Add entry".into(), short);
                line(buf, r, &format!("  {text}"), style);
            } else {
                let key = &self.fields[i];
                let key_w = (r.width / 2).min(26);
                let name = if matches!(self.section(), "env" | "window_groups") {
                    key.clone()
                } else {
                    key.replace('_', " ")
                };
                line(
                    buf,
                    Rect::new(r.x, r.y, key_w, 1),
                    &format!(" {} {name}", if selected { "›" } else { " " }),
                    style,
                );
                let out = Rect::new(r.x + key_w, r.y, r.width - key_w, 1);
                let (mut out, track_end) = self.track(buf, out, i, p);
                let setting = self
                    .doc
                    .get(self.section(), &self.fields[i])
                    .and_then(Item::as_value);
                let text = setting.map_or_else(|| "default".into(), short);
                if !selected
                    && let Some(comment) = setting
                        .and_then(|v| v.decor().suffix())
                        .and_then(|s| s.as_str())
                        .map(str::trim)
                        .filter(|s| s.starts_with('#'))
                {
                    let swatch = if themes::rgb(&text).is_some() { 3 } else { 0 };
                    let end = track_end.max(
                        out.x
                            .saturating_add((text.width() + swatch).min(u16::MAX as usize) as u16),
                    );
                    if usize::from(r.right().saturating_sub(end)) >= comment.width() + 2 {
                        line(
                            buf,
                            Rect::new(end + 2, r.y, r.right() - end - 2, 1),
                            comment,
                            style.fg(p.comment),
                        );
                    }
                }
                let edit = self.edit.as_ref().filter(|_| selected);
                if let Some([a, b, c]) = edit
                    .and_then(|e| themes::rgb(&e.text))
                    .or_else(|| themes::rgb(&text))
                {
                    line(buf, out, "██", style.fg(Color::Rgb(a, b, c)));
                    out.x += 3;
                    out.width -= 3;
                }
                if let Some(edit) = edit {
                    controls::input(buf, out, edit, p);
                    if extra > 0 {
                        self.picker(buf, Rect::new(body.x, r.y + 1, body.width, extra), p);
                    }
                    continue;
                }
                line(
                    buf,
                    out,
                    &text,
                    if selected {
                        style.bold()
                    } else {
                        style.fg(p.value)
                    },
                );
            }
        }
    }
}
