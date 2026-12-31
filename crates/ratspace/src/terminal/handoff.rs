//! Rebuild terminal cells and negotiated input modes in the replacement host.
//! This stream is generated from cells, never replayed shell output (OSC, bells,
//! clipboard writes and terminal queries must not run a second time).
use super::Terminal;
use anyhow::{Result, ensure};
use fux_vt::{Attributes, Color, Mode, Rows, UnderlineStyle};
use std::fmt::Write;

impl Terminal {
    pub(crate) fn handoff(&self) -> Result<String> {
        let screen = self.screen();
        let mut out = String::new();
        render(&mut out, screen.main_rows())?;
        if screen.mode(Mode::AlternateScreen) {
            // Entering an alternate screen saves the shell's cursor. Ask a
            // private copy where the shell would resume without changing the app.
            let mut primary = self.emulator.clone();
            primary.process_all(b"\x18\x1b[?1049l", &mut ());
            let (row, col) = primary.screen().cursor_position();
            write!(out, "\x1b[{};{}H\x1b[?1049h\x1b[H", row + 1, col + 1)?;
            render(&mut out, screen.alternate_rows())?;
        }
        for mode in Mode::ALL {
            if matches!(
                mode,
                Mode::AlternateScreen
                    | Mode::AlternateScreenCleared
                    | Mode::AlternateScreenSaveCursor
                    | Mode::SaveCursor
                    | Mode::SynchronizedOutput
            ) {
                continue;
            }
            let (private, n) = mode.number();
            // The mouse modes share a single value: don't reset a previously set one.
            if screen.mode(mode) || matches!(mode, Mode::Autowrap | Mode::ShowCursor) {
                write!(
                    out,
                    "\x1b[{}{}{}",
                    if private { "?" } else { "" },
                    n,
                    if screen.mode(mode) { 'h' } else { 'l' }
                )?;
            }
        }
        let (row, col) = screen.cursor_position();
        write!(
            out,
            "\x1b[{} q\x1b[={}u",
            screen.cursor_shape().number(),
            screen.kitty_keyboard_flags()
        )?;
        if !screen.pending_wrap()
            || screen.cursor_position() != (screen.size().rows() - 1, screen.size().cols() - 1)
        {
            write!(out, "\x1b[{};{}H", row + 1, col + 1)?;
        }
        Ok(out)
    }
}

fn render(out: &mut String, rows: Rows<'_>) -> Result<()> {
    let mut wrapped = false;
    let mut last = None;
    for (index, row) in rows.enumerate() {
        if index != 0 && !wrapped {
            out.push_str("\r\n");
        }
        wrapped = row.continues();
        let width = if wrapped { row.len() } else { row.stored_len() };
        for cell in row.cells().take(width) {
            if cell.is_wide_continuation() {
                continue;
            }
            let a = cell.attributes();
            if last != Some(a) {
                attributes(out, a)?;
                last = Some(a);
            }
            out.push_str(cell.shown());
        }
        ensure!(
            out.len() <= 32 * 1024 * 1024,
            "terminal history too large to hand off safely"
        );
    }
    out.push_str("\x1b[0m");
    Ok(())
}

fn attributes(out: &mut String, a: Attributes) -> std::fmt::Result {
    out.push_str("\x1b[0");
    for (enabled, code) in [
        (a.bold(), 1),
        (a.dim(), 2),
        (a.italic(), 3),
        (a.underline_style() != UnderlineStyle::None, 4),
        (a.inverse(), 7),
        (a.hidden(), 8),
        (a.strikeout(), 9),
    ] {
        if enabled {
            write!(out, ";{code}")?;
        }
    }
    for (color, base) in [(a.foreground(), 38), (a.background(), 48)] {
        match color {
            Color::Default => (),
            Color::Idx(i) => write!(out, ";{base};5;{i}")?,
            Color::Rgb(c) => write!(out, ";{base};2;{};{};{}", c.r, c.g, c.b)?,
        }
    }
    out.push('m');
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_keeps_both_grids_when_a_tui_is_running() {
        let mut original = Terminal::new(18, 5).unwrap();
        original
            .process_output(b"shell prompt\r\neditor file\r\n\x1b[?1049h\x1b[Heditor text\x1b[?25l")
            .unwrap();
        let mut copy = Terminal::new(18, 5).unwrap();
        copy.process_output(original.handoff().unwrap().as_bytes())
            .unwrap();
        assert_eq!(copy.handoff().unwrap(), original.handoff().unwrap());
        copy.process_output(b"\x1b[?1049l").unwrap();
        original.process_output(b"\x1b[?1049l").unwrap();
        assert_eq!(
            copy.screen().cursor_position(),
            original.screen().cursor_position()
        );
        assert!(copy.handoff().unwrap().contains("shell prompt"));
        assert!(!copy.handoff().unwrap().contains("editor text"));
    }

    #[test]
    fn handoff_keeps_scrollback_cursor_styles_and_input_modes() {
        let mut original = Terminal::new(14, 3).unwrap();
        original.process_output("first\r\nsecond\r\nthird\r\n\x1b[1;31m界 abc\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[>3u".as_bytes()).unwrap();
        let mut copy = Terminal::new(14, 3).unwrap();
        assert!(
            copy.process_output(original.handoff().unwrap().as_bytes())
                .unwrap()
                .is_empty()
        );
        assert_eq!(original.handoff().unwrap(), copy.handoff().unwrap());
        assert_eq!(original.screen().history_len(), copy.screen().history_len());
        assert_eq!(
            original.screen().kitty_keyboard_flags(),
            copy.screen().kitty_keyboard_flags()
        );
    }
}
