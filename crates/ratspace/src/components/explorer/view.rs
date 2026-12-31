//! Draw the tree and read-only previews in pane-local coordinates.
use super::{BLUE, Explorer, GOLD, GREEN, MUTED, Message, PANEL, RED, SELECTED, TEXT, Tree, clean};
use ratspace_component::prelude::*;

impl Explorer {
    fn draw_tree(&mut self, buffer: &mut Buffer, area: Rect) {
        if self.tree.entries.is_empty() {
            let message = if self.project.changed_only && !self.project.status_available {
                "  Git status unavailable"
            } else if self.project.changed_only {
                "  Working tree clean"
            } else {
                "  No files"
            };
            Line::from(message).fg(MUTED).render(area, buffer);
            return;
        }
        let tree = &self.tree;
        self.list
            .render_into(buffer, area, tree, &self.theme, |ctx| {
                let list = ratcn::List::from_shared(tree.labels.clone())
                    .item_focus(|s: &Tree| Some(s.cursor), Message::Move)
                    .selection(|_: &Tree| None, Message::Open)
                    .scroll(|s: &Tree| s.offset, Message::Scroll)
                    .focus_symbol("")
                    .selected_marker("")
                    .unselected_marker("")
                    .style(|theme| {
                        let mut style = ratcn::ListStyle::from_theme(theme);
                        style.focused_background = PANEL;
                        style.focused_row_background = SELECTED;
                        style
                    })
                    .paint_item(|s, row| {
                        let entry = &s.entries[row.index];
                        let color = match entry.status {
                            'A' | '?' | '✓' => GREEN,
                            'D' | 'U' => RED,
                            'M' | '•' => GOLD,
                            _ => MUTED,
                        };
                        let selected = s.cursor == row.index;
                        let name = if entry.path == std::path::Path::new(".") {
                            GREEN
                        } else if entry.directory {
                            BLUE
                        } else {
                            TEXT
                        };
                        let mut line = Line::from(vec![
                            Span::styled(format!(" {} ", entry.status), Style::new().fg(color)),
                            Span::styled(row.label.to_owned(), Style::new().fg(name)),
                        ]);
                        if selected {
                            line = line.bg(SELECTED).bold();
                        }
                        line
                    });
                ctx.component("files", list, area);
            });
    }

    pub(super) fn draw(&mut self, buffer: &mut Buffer) {
        let area = buffer.area;
        buffer.set_style(area, Style::new().bg(PANEL).fg(TEXT));
        let header = Rect::new(0, 0, area.width, 1);
        let footer = Rect::new(0, area.height.saturating_sub(1), area.width, 1);
        let content = Rect::new(0, 1, area.width, area.height.saturating_sub(2));
        if self.rows != usize::from(content.height).max(1) {
            self.rows = usize::from(content.height).max(1);
            self.reveal();
        }
        if let Some(view) = &mut self.preview {
            let name = clean(&self.tree.entries[self.tree.cursor].path.to_string_lossy());
            Line::from(vec![
                " ‹ ".fg(BLUE),
                name.bold(),
                if view.diff {
                    "  DIFF".fg(GOLD)
                } else {
                    "".into()
                },
            ])
            .render(header, buffer);
            view.offset = view.offset.min(view.lines.len().saturating_sub(self.rows));
            for (i, line) in view
                .lines
                .iter()
                .enumerate()
                .skip(view.offset)
                .take(usize::from(content.height))
            {
                let y = 1 + (i - view.offset) as u16;
                let color = match line.as_bytes().first() {
                    Some(b'+') if view.diff => GREEN,
                    Some(b'-') if view.diff => RED,
                    Some(b'@') if view.diff => BLUE,
                    _ => TEXT,
                };
                let gutter = if view.diff {
                    " ".to_owned()
                } else {
                    format!("{:>4} ", i + 1)
                };
                // Borrow the visible suffix instead of cloning an entire long line on each draw.
                let mut visible = line.chars();
                if view.horizontal > 0 {
                    visible.nth(view.horizontal - 1);
                }
                let (x, _) = buffer.set_stringn(0, y, gutter, usize::from(area.width), MUTED);
                if x < area.width {
                    buffer.set_string(x, y, visible.as_str(), color);
                }
            }
            super::super::scrollbar(buffer, content, view.lines.len(), self.rows, view.offset);
            if area.height > 1 {
                let hint = if !self.project.git || self.tree.entries[self.tree.cursor].status == 'D'
                {
                    " esc back"
                } else if view.diff {
                    " esc back   d file"
                } else {
                    " esc back   d diff"
                };
                Line::from(hint).fg(MUTED).render(footer, buffer);
            }
        } else {
            let name = if self.project.recent {
                "Newest first"
            } else {
                "Name"
            }
            .to_owned();
            let title = if self.project.changed_only {
                "Changes".to_owned()
            } else {
                name
            };
            let count = if self.project.git && !self.project.status_available {
                "  Git unavailable".to_owned()
            } else if self.project.changed_only {
                format!("  {}", self.project.count())
            } else if self.project.git {
                format!("  {} changed", self.project.count())
            } else {
                String::new()
            };
            Line::from(vec![format!(" {title}").fg(TEXT).bold(), count.fg(GOLD)])
                .render(header, buffer);
            if content.height > 0 {
                self.draw_tree_area(buffer, content);
            }
            if area.height > 1 {
                let hint = match area.width {
                    _ if self.embedded && self.project.changed_only => " C tree   d diff   ↵ open",
                    _ if self.embedded => " ↵ open   s sort   C changes   d diff",
                    ..=18 => " t terminal",
                    19..=27 => " ↵ open  t terminal",
                    35.. if self.project.changed_only => " ↵ open  t terminal  C tree  d diff",
                    46.. if self.project.git => " ↵ open  t terminal  s sort  C changes  d diff",
                    _ => " ↵ open  t terminal  s sort",
                };
                Line::from(hint).fg(MUTED).render(footer, buffer);
            }
        }
    }

    pub(super) fn draw_tree_area(&mut self, buffer: &mut Buffer, content: Rect) {
        let mut names = content;
        if content.width > 18 {
            let compact = content.width < 28;
            let width = if compact { 6 } else { 10 };
            names.width -= width + 1;
            let now = std::time::SystemTime::now();
            for (entry, row) in self
                .tree
                .entries
                .iter()
                .skip(self.tree.offset)
                .zip(content.rows())
            {
                let Some(time) = entry.modified else { continue };
                let seconds = now.duration_since(time).unwrap_or_default().as_secs();
                let age = match seconds {
                    0..60 => format!("{seconds}s"),
                    60..3600 => format!("{}m", seconds / 60),
                    3600..86400 => format!("{}h", seconds / 3600),
                    _ => format!("{}d", seconds / 86400),
                };
                Line::from(if compact { age } else { format!("{age} ago") })
                    .fg(MUTED)
                    .right_aligned()
                    .render(Rect::new(names.right(), row.y, width, 1), buffer);
            }
        }
        self.draw_tree(buffer, names);
        super::super::scrollbar(
            buffer,
            content,
            self.tree.entries.len(),
            self.rows,
            self.tree.offset,
        );
    }
}
