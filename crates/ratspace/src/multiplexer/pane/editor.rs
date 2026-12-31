//! A temporary foreground PTY. The pane keeps its original shell, identity and streams.
use super::{Pane, PaneHost, PaneId, PtySession, Terminal};
use crate::terminal::pty::{CommandSpec, OutputPoll};
use anyhow::{Context, Result};
use std::{
    env,
    fs::{File, Permissions},
    io::BufWriter,
    os::unix::fs::PermissionsExt,
    thread::JoinHandle,
};

pub(super) struct Editor {
    pub terminal: Terminal,
    pub pty: PtySession,
    _directory: tempfile::TempDir,
}

impl Pane {
    pub(crate) fn editing_scrollback(&self) -> bool {
        self.editor.is_some()
    }

    pub(crate) fn edit_scrollback(
        &mut self,
        host: &PaneHost,
        id: PaneId,
        history: Option<&str>,
    ) -> Result<()> {
        if self.editor.is_some() {
            return Ok(());
        }
        let mut argv =
            crate::terminal::pty::editor_command(|name| host.environment.get(name).cloned())?;
        // Keep editor backups and swap files private too.
        let directory = tempfile::Builder::new()
            .prefix("ratspace-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let path = directory.path().join("scrollback.txt");
        let lines = if let Some(history) = history {
            let history = history.trim_end_matches('\n');
            std::fs::write(&path, history)?;
            history.lines().count()
        } else {
            self.terminal()
                .context("select a terminal first")?
                .write_scrollback(BufWriter::new(File::create(&path)?))?
        };
        let path = path.to_str().context("non-UTF-8 scrollback path")?;
        open_at_end(&mut argv, path, lines);
        let spec = CommandSpec {
            argv,
            cwd: self
                .working_directory()
                .map(Ok)
                .unwrap_or_else(env::current_dir)?,
            label: None,
            resume: false,
            confirm: false,
        };
        let (cols, rows) = self.size();
        self.editor = Some(Box::new(Editor {
            terminal: Terminal::new(cols, rows)?,
            pty: PtySession::new(cols, rows, host, id, Some(&spec))?,
            _directory: directory,
        }));
        Ok(())
    }

    pub(crate) fn close_editor(&mut self) -> Option<JoinHandle<()>> {
        Some(self.editor.take()?.pty.close())
    }

    /// Drain at most one chunk alongside each shell read. Editor output must
    /// never be published as output from the underlying command.
    pub(crate) fn poll_editor(&mut self) -> Result<bool> {
        let Some(editor) = self.editor.as_mut() else {
            return Ok(false);
        };
        match editor.pty.poll_output() {
            OutputPoll::Data(bytes) => {
                let replies = editor.terminal.process_output(&bytes)?;
                if !replies.is_empty() {
                    editor.pty.write(&replies)?;
                }
            }
            OutputPoll::Closed => {
                let mut editor = self.editor.take().unwrap();
                editor.pty.wait()?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

// Only pass positioning flags to editors that understand them. Wrappers
// and custom commands must continue to receive the path as their last arg.
fn open_at_end(argv: &mut Vec<String>, path: &str, lines: usize) {
    let line = lines.max(1);
    let name = std::path::Path::new(&argv[0])
        .file_name()
        .and_then(|n| n.to_str());
    match name {
        Some("vi" | "vim" | "nvim" | "nvi" | "nano" | "emacs" | "emacsclient" | "micro") => {
            argv.push(format!("+{line}"));
        }
        Some("hx" | "helix") => {
            argv.push(format!("{path}:{line}"));
            return;
        }
        _ => {}
    }
    argv.push(path.to_owned());
}

#[test]
fn editor_position_preserves_user_options_and_custom_commands() {
    for (editor, lines, expected) in [
        ("/bin/nvim -R", 42, "/bin/nvim -R +42 file"),
        ("nano", 0, "nano +1 file"),
        ("hx", 42, "hx file:42"),
        ("custom --view", 42, "custom --view file"),
    ] {
        let mut argv = shell_words::split(editor).unwrap();
        open_at_end(&mut argv, "file", lines);
        assert_eq!(argv.join(" "), expected);
    }
}
