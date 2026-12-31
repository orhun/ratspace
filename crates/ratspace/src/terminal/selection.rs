//! Mouse selections use viewport rows. Vi selections span retained history as well.
use super::Terminal;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(super) start: (usize, u16),
    pub(super) end: (usize, u16),
    pub(super) block: bool,
}

impl Selection {
    pub fn new(anchor: (u16, u16), head: (u16, u16)) -> Self {
        let anchor = (usize::from(anchor.0), anchor.1);
        let head = (usize::from(head.0), head.1);
        Self {
            block: false,
            start: anchor.min(head),
            end: anchor.max(head),
        }
    }

    pub fn contains(self, row: usize, col: u16, wide: bool) -> bool {
        if self.block {
            return (self.start.0..=self.end.0).contains(&row)
                && col <= self.end.1
                && col.saturating_add(u16::from(wide)) >= self.start.1;
        }
        (row, col) <= self.end && (row, col.saturating_add(u16::from(wide))) >= self.start
    }
}

pub(super) fn append_row(
    text: &mut String,
    row: fux_vt::Row<'_>,
    cols: usize,
    include: impl Fn(usize, bool) -> bool,
) {
    let width = row
        .len()
        .saturating_sub(usize::from(row.ends_in_spacer()))
        .min(cols);
    for x in 0..width {
        let Some(cell) = row.cell(x) else { continue };
        if !cell.is_wide_continuation() && include(x, cell.is_wide()) {
            text.push_str(if cell.attributes().hidden() {
                " "
            } else {
                cell.shown()
            });
        }
    }
}

impl Terminal {
    /// Export the active buffer, including history when available.
    pub(crate) fn write_scrollback(&self, mut out: impl std::io::Write) -> std::io::Result<usize> {
        let mut line = String::new();
        let mut blanks = 0;
        let mut lines = 0;
        for row in self.screen().rows() {
            append_row(&mut line, row, row.len(), |_, _| true);
            if row.continues() {
                continue;
            }
            let trimmed = line.trim_end_matches(' ');
            if trimmed.is_empty() {
                blanks += 1;
            } else {
                lines += blanks + 1;
                for _ in 0..blanks {
                    writeln!(out)?;
                }
                blanks = 0;
                writeln!(out, "{trimmed}")?;
            }
            line.clear();
        }
        if !line.is_empty() {
            lines += 1;
            writeln!(out, "{}", line.trim_end_matches(' '))?;
        }
        out.flush()?;
        Ok(lines)
    }

    pub(crate) fn selected_text(&self) -> Option<String> {
        let screen = self.screen();
        let (selection, start) = match self.vi.as_ref().and_then(|vi| vi.selection) {
            Some(selection) => (selection, 0),
            None => (
                self.selection?,
                screen.history_len().saturating_sub(self.scroll_offset()),
            ),
        };
        let mut text = String::new();
        for (i, row) in screen
            .rows()
            .skip(start + selection.start.0)
            .take(selection.end.0 - selection.start.0 + 1)
            .enumerate()
        {
            let y = selection.start.0 + i;
            let line_start = text.len();
            append_row(
                &mut text,
                row,
                usize::from(screen.window().cols()),
                |x, wide| selection.contains(y, x as u16, wide),
            );
            if selection.block || !row.continues() || y == selection.end.0 {
                text.truncate(line_start + text[line_start..].trim_end_matches(' ').len());
                if y < selection.end.0 {
                    text.push('\n');
                }
            }
        }
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollback_includes_history_and_joins_wraps_without_exporting_hidden_text() {
        let mut term = Terminal::new(6, 3).unwrap();
        term.process_output("first\r\n\r\n界abcdef\r\n\x1b[8mhide\x1b[28m!\r\n".as_bytes())
            .unwrap();
        term.scroll(1);
        let mut output = Vec::new();
        assert_eq!(term.write_scrollback(&mut output).unwrap(), 4);
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "first\n\n界abcdef\n    !\n"
        );
    }

    #[test]
    fn scrollback_in_a_fullscreen_program_uses_the_active_screen() {
        let mut term = Terminal::new(32, 5).unwrap();
        term.process_output(b"codex resume --all\r\n\x1b[?1049h\x1b[HCurrent task\r\n\r\nResult")
            .unwrap();
        let mut output = Vec::new();
        assert_eq!(term.write_scrollback(&mut output).unwrap(), 3);
        assert_eq!(output, b"Current task\n\nResult\n");
    }

    #[test]
    fn reversed_selection_joins_soft_wraps_and_preserves_line_breaks() {
        let mut term = Terminal::new(5, 4).unwrap();
        term.process_output(b"abcdef\r\nghi").unwrap();
        term.selection = Some(Selection::new((2, 1), (0, 1)));
        assert_eq!(term.selected_text().as_deref(), Some("bcdef\ngh"));
    }

    #[test]
    fn copy_wide_characters_once_and_omit_concealed_text() {
        let mut term = Terminal::new(15, 2).unwrap();
        term.process_output("界a\x1b[8msecret\x1b[28m!".as_bytes())
            .unwrap();
        term.selection = Some(Selection::new((0, 1), (0, 12)));
        assert_eq!(term.selected_text().as_deref(), Some("界a      !"));
    }

    #[test]
    fn switching_screens_clears_the_selection() {
        let mut term = Terminal::new(8, 2).unwrap();
        term.process_output(b"visible").unwrap();
        term.selection = Some(Selection::new((0, 0), (0, 7)));
        term.process_output(b"\x1b[?1049hother").unwrap();
        assert!(term.selected_text().is_none());
    }

    #[test]
    fn resizing_preserves_text_across_soft_wraps() {
        let mut term = Terminal::new(12, 4).unwrap();
        term.process_output(b"abcdefghi").unwrap();
        term.resize(5, 4).unwrap();
        term.selection = Some(Selection::new((0, 0), (1, 3)));
        assert_eq!(term.selected_text().as_deref(), Some("abcdefghi"));
        term.resize(12, 4).unwrap();
        term.selection = Some(Selection::new((0, 0), (0, 8)));
        assert_eq!(term.selected_text().as_deref(), Some("abcdefghi"));
    }

    #[test]
    fn copy_matches_the_scrolled_viewport() {
        let mut term = Terminal::new(8, 2).unwrap();
        term.process_output(b"past\r\nnow\r\nlater").unwrap();
        term.scroll(1);
        term.selection = Some(Selection::new((0, 0), (0, 7)));
        assert_eq!(term.selected_text().as_deref(), Some("past"));
        term.scroll_to_bottom();
        assert!(term.selected_text().is_none());
    }
}
