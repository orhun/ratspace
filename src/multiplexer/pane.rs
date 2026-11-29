use std::ffi::OsStr;

use anyhow::Result;

use crate::terminal::{
    Terminal,
    pty::{OutputPoll, PtySession},
};

/// Owns one shell PTY and the VT state used to render its pane.
pub(crate) struct Pane {
    /// VT emulator for this pane's shell output.
    terminal: Terminal,
    /// Shell process and PTY connected to the emulator.
    pty: PtySession,
}

impl Pane {
    /// Starts a shell and creates its terminal state at the requested size.
    pub(crate) fn new(cols: u16, rows: u16, wayland_display: &OsStr) -> Result<Self> {
        Ok(Self {
            terminal: Terminal::new(cols, rows)?,
            pty: PtySession::new(cols, rows, wayland_display)?,
        })
    }

    /// Returns this pane's VT emulator.
    pub(crate) fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    /// Parses shell output and sends any terminal replies back through its PTY.
    pub(crate) fn process_output(&mut self, bytes: &[u8]) -> Result<()> {
        let replies = self.terminal.process_output(bytes)?;
        if !replies.is_empty() {
            self.pty.write(&replies)?;
        }
        Ok(())
    }

    /// Reads one queued shell output chunk without blocking.
    pub(crate) fn poll_output(&self) -> OutputPoll {
        self.pty.poll_output()
    }

    /// Writes keyboard input or terminal replies to the shell PTY.
    pub(crate) fn write_to_shell(&mut self, bytes: &[u8]) -> Result<()> {
        self.pty.write(bytes)
    }

    /// Resizes the VT emulator and the shell PTY together.
    pub(crate) fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        if let Some(report) = self.terminal.resize(cols, rows)? {
            self.pty.write(&report)?;
        }
        self.pty.resize(cols, rows)
    }

    /// Waits for the shell process and reaps its PTY reader thread.
    pub(crate) fn wait(&mut self) -> Result<()> {
        self.pty.wait()
    }
}
