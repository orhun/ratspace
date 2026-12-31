//! Only web targets travel with the live grid. History is requested explicitly
//! and reviewed on the viewer, without scrolling another user's terminal.
use super::{Terminal, links::is_web_link, selection::append_row};
use anyhow::Result;
pub(crate) use ratspace_protocol::terminal::{HistoryRequest, Link, TerminalUpdate};

impl Terminal {
    pub(crate) fn visible_links(&self) -> Vec<Link> {
        let screen = self.screen();
        let top = screen.history_len() - self.scroll_offset();
        let height = screen.window().rows();
        let mut links = Vec::new();
        let mut remaining = 128 * 1024usize;
        let mut add = |start, end, uri: &str| {
            if let Some(left) = remaining.checked_sub(uri.len() + 64) {
                remaining = left;
                links.push(Link {
                    start,
                    end,
                    uri: uri.into(),
                });
            }
        };
        for url in self.urls().iter() {
            if url.end.0 < top || url.start.0 >= top + usize::from(height) {
                continue;
            }
            let start = if url.start.0 < top {
                (0, 0)
            } else {
                ((url.start.0 - top) as u16, url.start.1)
            };
            add(start, ((url.end.0 - top) as u16, url.end.1), &url.uri);
        }
        for (y, row) in screen.rows().skip(top).take(height.into()).enumerate() {
            if !row.has_links() {
                continue;
            }
            let mut x = 0;
            while x < row.len() {
                let start = x;
                x += 1;
                let Some(link) = row.link(start).filter(|l| is_web_link(l)) else {
                    continue;
                };
                if row.cell(start).is_none_or(|c| c.attributes().hidden()) {
                    continue;
                }
                while x < row.len()
                    && row.link(x).is_some_and(|l| l.key() == link.key())
                    && row.cell(x).is_some_and(|c| !c.attributes().hidden())
                {
                    x += 1;
                }
                add(
                    (y as u16, start as u16),
                    (y as u16, (x - 1) as u16),
                    link.uri(),
                );
            }
        }
        links.sort_unstable_by_key(|l| l.start);
        links
    }

    pub(crate) fn history(&self, request: HistoryRequest) -> TerminalUpdate {
        let screen = self.screen();
        // A full-screen application owns the alternate buffer. The primary
        // buffer would only show the command that launched it.
        let rows = screen.rows();
        // Work backwards to keep recent output when the byte budget is reached.
        let mut text = Vec::new();
        let mut row_text = String::new();
        for (index, row) in rows.rev().enumerate() {
            row_text.clear();
            let width = if row.continues() {
                row.len()
            } else {
                row.stored_len()
            };
            append_row(&mut row_text, row, width, |_, _| true);
            if !row.continues() {
                if index > 0 && (!request.editor || !text.is_empty()) {
                    text.push(b'\n');
                }
                row_text.truncate(row_text.trim_end_matches(' ').len());
            }
            if text.len() + row_text.len() > 2 * 1024 * 1024 {
                break;
            }
            text.extend(row_text.as_bytes().iter().rev());
        }
        text.reverse();
        let text = String::from_utf8(text).expect("whole UTF-8 rows");
        TerminalUpdate::History {
            token: request.token,
            text,
            cursor: screen.cursor_position(),
            offset: self.scroll_offset(),
        }
    }

    pub(crate) fn review(
        cols: u16,
        rows: u16,
        text: &str,
        cursor: (u16, u16),
        offset: usize,
    ) -> Result<Self> {
        let mut t = Self::new(cols, rows)?;
        // Never interpret terminal control sequences supplied by a peer.
        let mut bytes = String::with_capacity(text.len());
        for c in text.chars() {
            if c == '\n' {
                bytes.push_str("\r\n");
            } else if !c.is_control() {
                bytes.push(c);
            }
        }
        t.process_output(bytes.as_bytes())?;
        let (y, x) = cursor;
        t.process_output(
            format!("\x1b[{};{}H", y.saturating_add(1), x.saturating_add(1)).as_bytes(),
        )?;
        t.scroll_offset = offset.min(t.screen().history_len());
        t.toggle_vi();
        Ok(t)
    }
}

// Older servers send the underline, but no OSC 8 target. Only recognize
// literal HTTP(S) addresses in those cells, never guess a label's destination.
pub(crate) fn legacy_links(grid: &ratatui::buffer::Buffer) -> Vec<Link> {
    use ratatui::style::Modifier;
    let mut links = vec![];
    let mut text = String::new();
    let mut positions = vec![];
    let width = usize::from(grid.area.width.max(1));
    let mut cells = grid.content.iter().enumerate().peekable();
    while let Some(&(i, cell)) = cells.peek() {
        if !cell.modifier.contains(Modifier::UNDERLINED) {
            cells.next();
            continue;
        }
        text.clear();
        positions.clear();
        while let Some(&(j, c)) = cells.peek() {
            if !c.modifier.contains(Modifier::UNDERLINED) {
                break;
            }
            positions.push((text.len(), j));
            text.push_str(c.symbol());
            cells.next();
        }
        let pos = |index: usize| ((index / width) as u16, (index % width) as u16);
        for (start, uri) in super::links::web_urls(&text) {
            let last = positions.partition_point(|(byte, _)| *byte < start + uri.len());
            if start == 0 && last > 0 {
                links.push(Link {
                    start: pos(i),
                    end: pos(positions[last - 1].1),
                    uri: uri.into(),
                });
            }
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{buffer::Buffer, layout::Rect};

    #[test]
    fn targets_match_wrapped_and_explicit_links_without_exporting_hidden_text() {
        let mut t = Terminal::new(12, 5).unwrap();
        t.process_output(b"https://example.net\r\n\x1b]8;;https://ratspace.io\x07here\x1b]8;;\x07\r\n\x1b[8mhttps://secret").unwrap();
        let links = t.visible_links();
        assert_eq!(links.len(), 2);
        assert_eq!((links[0].start, links[0].end), ((0, 0), (1, 6)));
        assert_eq!(links[0].uri, "https://example.net");
        assert_eq!((links[1].start, links[1].end), ((2, 0), (2, 3)));
        assert_eq!(links[1].uri, "https://ratspace.io");
        let mut grid = Buffer::empty(Rect::new(0, 0, 12, 5));
        crate::terminal::buffer::render_clipped(&t, (0, 0), (12, 5), &mut grid);
        assert_eq!(legacy_links(&grid), links[..1]);
    }

    #[test]
    fn review_joins_wraps_preserves_blank_rows_and_ignores_escape_sequences() {
        let mut t = Terminal::new(8, 4).unwrap();
        t.process_output(b"abcdefghi\r\n\r\nline\r\n").unwrap();
        let TerminalUpdate::History {
            text,
            cursor,
            offset,
            ..
        } = t.history(HistoryRequest {
            token: 1,
            editor: false,
        })
        else {
            panic!()
        };
        assert_eq!(text, "abcdefghi\n\nline\n");
        let review = Terminal::review(8, 4, &text, cursor, offset).unwrap();
        assert_eq!(review.screen().history_len(), t.screen().history_len());
        assert_eq!(review.screen().cursor_position(), cursor);
        let safe =
            Terminal::review(40, 2, "hello\x1b[2J\x1b]52;c;dGVzdA==\x07", (0, 0), 0).unwrap();
        assert_eq!(
            safe.screen()
                .rows()
                .next()
                .unwrap()
                .cell(0)
                .unwrap()
                .shown(),
            "h"
        );
        assert!(safe.copied.is_none());
    }
}
