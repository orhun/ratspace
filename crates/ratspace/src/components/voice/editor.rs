//! An editor gets a separate PTY so its escape sequences never reach the
//! component transport. Only the saved draft comes back to Voice.
use super::{Local, Voice, clean};
use crate::terminal::{Terminal, buffer, input, pty::editor_command};
use anyhow::{Context, Result, ensure};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratspace_component::prelude::*;
use std::{
    fs::{self, File, Permissions},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    sync::mpsc::{self, SyncSender},
    thread,
};

const FILE: &str = "transcript.txt";
const MAX_BYTES: usize = 16 * 1024;

pub(super) struct Editor {
    terminal: Terminal,
    master: Box<dyn MasterPty + Send>,
    input: SyncSender<Vec<u8>>,
    directory: tempfile::TempDir,
}

fn size((cols, rows): (u16, u16)) -> PtySize {
    PtySize {
        cols,
        rows,
        ..Default::default()
    }
}

impl Editor {
    pub fn open(voice: &Voice) -> Result<Self> {
        let argv = editor_command(|_| None)?;
        let directory = tempfile::Builder::new()
            .prefix("ratspace-voice-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let path = directory.path().join(FILE);
        fs::write(&path, &voice.draft.text)?;
        let mut command = CommandBuilder::new(&argv[0]);
        command.args(&argv[1..]);
        command.arg(path);
        command.env_remove("RATSPACE_COMPONENT_PROTOCOL");
        command.env_remove("RATSPACE_COMPONENT_SCOPE");
        command.env("TERM", "xterm-256color");
        let terminal = Terminal::new(voice.size.0, voice.size.1)?;
        let pair = native_pty_system().openpty(size(voice.size))?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        // Never block the component event loop on a busy editor during paste.
        let (input, rx) = mpsc::sync_channel::<Vec<u8>>(64);
        thread::Builder::new()
            .name("voice-editor-input".into())
            .spawn(move || {
                for bytes in rx {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                }
            })?;
        let mut child = pair
            .slave
            .spawn_command(command)
            .with_context(|| format!("Cannot start {}. Check your EDITOR setting.", argv[0]))?;
        drop(pair.slave);
        let events = voice.events.clone();
        thread::Builder::new()
            .name("voice-editor-output".into())
            .spawn(move || {
                let mut chunk = [0; 8192];
                loop {
                    match reader.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            if !events.send(Local::EditorOutput(chunk[..n].to_vec())) {
                                let _ = child.kill();
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                let success = child.wait().is_ok_and(|s| s.success());
                events.send(Local::EditorClosed(success));
            })?;
        Ok(Self {
            terminal,
            master: pair.master,
            input,
            directory,
        })
    }

    fn send(&self, bytes: Vec<u8>) -> Result<()> {
        if !bytes.is_empty() {
            self.input
                .try_send(bytes)
                .context("Editor is busy or closed")?;
        }
        Ok(())
    }

    pub fn output(&mut self, bytes: &[u8]) -> Result<()> {
        let reply = self.terminal.process_output(bytes)?;
        self.send(reply)
    }

    pub fn resize(&mut self, dimensions: (u16, u16)) -> Result<()> {
        self.master.resize(size(dimensions))?;
        if let Some(reply) = self.terminal.resize(dimensions.0, dimensions.1)? {
            self.send(reply)?;
        }
        Ok(())
    }

    pub fn input(&self, event: Event) -> Result<bool> {
        match event {
            Event::Key(key) => {
                if let Some(bytes) = input::encode_key(key, &self.terminal) {
                    self.send(bytes)?;
                }
            }
            Event::Paste(text) => {
                ensure!(text.len() <= MAX_BYTES, "Paste exceeds 16 KiB");
                let text = clean(&text);
                if self.terminal.screen().mode(fux_vt::Mode::BracketedPaste) {
                    self.send(format!("\x1b[200~{text}\x1b[201~").into_bytes())?;
                } else {
                    self.send(text.into_bytes())?;
                }
            }
            _ => {}
        }
        // The editor's output triggers the next frame.
        Ok(false)
    }

    pub fn render(&self, buf: &mut Buffer) {
        let area = buf.area;
        buffer::render_clipped(&self.terminal, (0, 0), (area.width, area.height), buf);
        let screen = self.terminal.screen();
        let (row, col) = screen.cursor_position();
        if screen.mode(fux_vt::Mode::ShowCursor) && col < area.width && row < area.height {
            buf[(col, row)].set_style(Style::new().add_modifier(Modifier::REVERSED));
        }
    }
}

impl Voice {
    pub(super) fn finish_edit(&mut self, success: bool) -> Result<()> {
        let Some(editor) = self.editor.take() else {
            return Ok(());
        };
        self.note.clear();
        ensure!(
            success,
            "Editor exited unsuccessfully. Your draft is unchanged."
        );
        let mut text = String::new();
        File::open(editor.directory.path().join(FILE))
            .context("Cannot reopen the transcript. Your draft is unchanged.")?
            .take((MAX_BYTES + 1) as u64)
            .read_to_string(&mut text)?;
        ensure!(
            text.len() <= MAX_BYTES,
            "Edited draft exceeds 16 KiB. Kept the original."
        );
        let text = clean(&text);
        if text != self.draft.text {
            self.draft.replace(text, self.settings.history);
        }
        self.page = 0;
        self.note = "Review before sending".into();
        Ok(())
    }
}
