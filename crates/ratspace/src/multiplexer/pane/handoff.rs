use super::{Content, Pane, PaneHost, PtySession, Resume, Terminal};
use crate::terminal::status::Report;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::fs::File;

#[derive(Serialize, Deserialize)]
pub(crate) struct LiveShell {
    pub pid: u32,
    explicit_tab: bool,
    size: (u16, u16),
    title: String,
    label: Option<String>,
    command: Option<String>,
    resume: Option<Resume>,
    screen: String,
    reports: Vec<Report>,
    scroll: usize,
}

impl Pane {
    pub(crate) fn pause_shell(&mut self) -> Result<Option<(LiveShell, File)>> {
        let Content::Shell {
            terminal,
            pty,
            reaped,
        } = &mut self.content
        else {
            return Ok(None);
        };
        ensure!(self.open && !*reaped, "a shell is closing, try again");
        let bytes = pty.pause()?;
        let replies = terminal.process_output(&bytes)?;
        if !replies.is_empty() {
            pty.write(&replies)?;
        }
        ensure!(
            !pty.has_pending_input(),
            "terminal input pending, try again"
        );
        let window = terminal.screen().window();
        let saved = LiveShell {
            explicit_tab: self.explicit_tab,
            pid: pty.process_id().context("missing PTY child")?,
            size: (window.cols(), window.rows()),
            title: self.title.clone(),
            label: self.label.clone(),
            command: self.command.clone(),
            resume: self.resume.clone(),
            screen: terminal.handoff()?,
            reports: terminal
                .statuses
                .records()
                .map(|(r, _)| r.clone())
                .collect(),
            scroll: terminal.scroll_offset(),
        };
        Ok(Some((saved, pty.master().try_clone()?)))
    }

    pub(crate) fn resume_reader(&mut self, host: &PaneHost) -> Result<()> {
        if let Content::Shell { pty, .. } = &mut self.content {
            pty.resume_reader(host)?;
        }
        Ok(())
    }
}

impl LiveShell {
    pub fn screen_bytes(&self) -> usize {
        self.screen.len()
    }

    pub fn adopt(self, master: File, host: &PaneHost) -> Result<Pane> {
        let mut terminal = Box::new(Terminal::new(self.size.0, self.size.1)?);
        terminal.process_output(self.screen.as_bytes())?;
        terminal.scroll(self.scroll as isize);
        for report in self.reports {
            terminal.statuses.report(report);
        }
        let pty = PtySession::inherit(master, self.pid, host)?;
        Ok(Pane {
            font_scale: 1.0,
            explicit_tab: self.explicit_tab,
            pin_all: false,
            title: self.title,
            label: self.label,
            command: self.command,
            resume: self.resume,
            destination: None,
            widget_sources: Vec::new(),
            sources: Vec::new(),
            output: serde_json::Value::Null,
            content: Content::Shell {
                terminal,
                pty,
                reaped: false,
            },
            editor: None,
            collapsed: false,
            open: true,
        })
    }
}
