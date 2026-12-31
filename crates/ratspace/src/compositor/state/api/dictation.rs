//! Quick dictation never moves focus to a temporary pane. Pin both the pane
//! and the specific window or remote session before opening the microphone.
use super::{Kind, PaneId, State};
use crate::voice::{Task, Update, Wave};
use anyhow::{Context, Result, ensure};
use crossterm::event::Event;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
};
use ratatui_smithay::RatatuiSmithay;
use smithay::{
    backend::renderer::element::memory::MemoryRenderBuffer,
    utils::{Physical, Rectangle},
};
use std::{sync::mpsc::Receiver, time::Instant};
use unicode_width::UnicodeWidthChar;

#[derive(PartialEq)]
enum Target {
    App(u64),
    Remote {
        generation: String,
        id: u64,
        graphical: bool,
    },
    Local(u32),
}

pub(in crate::compositor::state) struct Dictation {
    pane: PaneId,
    target: Target,
    task: Task,
    updates: Receiver<Update>,
    start: Instant,
    wave: Wave,
    partial: String,
    stopping: bool,
    size: (i32, i32),
    renderer: RatatuiSmithay,
}

impl Dictation {
    pub(in crate::compositor::state) fn label(&self) -> &'static str {
        if self.stopping {
            "Transcribing"
        } else {
            "● Recording"
        }
    }

    fn draw(&mut self, width: i32) -> Result<()> {
        let (cw, ch) = self.renderer.cell_pixel_size();
        let cols = (width.max(1) as usize / cw).clamp(1, 44);
        let rows = if self.partial.is_empty() { 1 } else { 2 };
        let size = ((cw * cols) as i32, (ch * rows) as i32);
        if self.size != size {
            self.size = size;
            self.renderer.resize(size.0, size.1);
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, cols as u16, rows as u16));
        buf.set_style(buf.area, Style::default().bg(Color::Rgb(30, 42, 60)));
        let elapsed = self.start.elapsed().as_secs();
        let label = format!(" {} {:02}:{:02} ", self.label(), elapsed / 60, elapsed % 60);
        let x = label.chars().count();
        let gold = Color::Rgb(246, 196, 83);
        buf.set_stringn(0, 0, &label, cols, gold);
        if x < cols {
            buf.set_string(x as u16, 0, self.wave.line(cols - x - 1), gold);
        }
        if rows > 1 && cols > 2 {
            let mut remaining = cols - 2;
            let mut start = self.partial.len();
            for (index, c) in self.partial.char_indices().rev() {
                let Some(left) = remaining.checked_sub(c.width().unwrap_or(0)) else {
                    break;
                };
                remaining = left;
                start = index;
            }
            let tail = &self.partial[start..];
            let tail = if start > 0
                && let Some((_, words)) = tail.split_once(' ')
            {
                words
            } else {
                tail
            };
            buf.set_stringn(
                1,
                1,
                tail,
                cols.saturating_sub(2),
                Color::Rgb(214, 222, 235),
            );
        }
        self.renderer.draw(&buf, &([0, 1][..rows]), None)
    }
}

impl State {
    fn voice_target(&self, id: PaneId) -> Option<Target> {
        let pane = self.multiplexer.as_ref()?.pane(id)?;
        if !pane.is_open() || pane.editing_scrollback() || self.closing_panes.contains(&id) {
            return None;
        }
        if let Some(app) = self.visible_app(id) {
            return Some(Target::App(self.api.app_number(app)));
        }
        if let Some(r) = pane.remote() {
            if r.dimmed() || r.reviewing() || r.pending.is_some() {
                return None;
            }
            return Some(Target::Remote {
                generation: r.generation.clone(),
                id: r.id,
                graphical: r.graphical,
            });
        }
        Some(Target::Local(pane.process_id()?))
    }

    pub(in crate::compositor::state) fn silence_voice(&mut self) {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        self.alerts.stop();
        self.cancel_dictation();
        if let Some(mux) = &self.multiplexer {
            for (_, pane) in mux.panes() {
                if pane.remote().is_none() && pane.component_name() == Some("voice") {
                    pane.component_event(Event::Key(KeyEvent::new(
                        KeyCode::Char('g'),
                        KeyModifiers::CONTROL,
                    )));
                }
            }
        }
    }

    pub(in crate::compositor::state) fn cancel_dictation(&mut self) -> bool {
        if self.dictation.take().is_none() {
            return false;
        }
        self.request_redraw();
        true
    }

    pub(in crate::compositor::state) fn toggle_dictation(&mut self) -> Result<()> {
        if let Some(dictation) = &mut self.dictation {
            if !dictation.stopping {
                dictation.stopping = true;
                dictation.task.stop();
                dictation.draw(self.output_size.0)?;
                self.request_redraw();
            }
            return Ok(());
        }
        let pane = self
            .app_focus
            .as_ref()
            .and_then(|app| self.window_pane_id(app))
            .or_else(|| self.focused_pane_id())
            .context("Focus a pane first")?;
        let target = self
            .voice_target(pane)
            .context("This pane is unavailable")?;
        let renderer = self
            .terminal_renderer
            .as_ref()
            .context("No local display")?
            .overlay_renderer()?;
        let (tx, updates) = self.host.output_channel(8);
        let config = self.voice.clone();
        let language = config.languages[0].clone();
        self.alerts.stop();
        let task = Task::record(config, language, move |event| {
            let _ = tx.send(event);
        })?;
        let mut dictation = Dictation {
            pane,
            target,
            task,
            updates,
            start: Instant::now(),
            wave: Wave::default(),
            partial: String::new(),
            stopping: false,
            size: (0, 0),
            renderer,
        };
        dictation.draw(self.output_size.0)?;
        self.dictation = Some(Box::new(dictation));
        self.request_redraw();
        Ok(())
    }

    pub(in crate::compositor::state) fn poll_dictation(&mut self) {
        let Some(mut d) = self.dictation.take() else {
            return;
        };
        let mut changed = false;
        while let Ok(update) = d.updates.try_recv() {
            match update {
                Update::Progress(_) => continue,
                Update::Partial(text) => d.partial = text,
                Update::Level(value) => d.wave.push(value),
                Update::Transcribing => d.stopping = true,
                Update::Finished(result) => {
                    self.request_redraw();
                    if let Err(error) = result.and_then(|text| self.deliver_dictation(&d, text)) {
                        self.notify(Kind::Warning, "Voice", error.to_string(), None);
                    }
                    return;
                }
            }
            changed = true;
        }
        if self.voice_target(d.pane).as_ref() != Some(&d.target) {
            self.notify(
                Kind::Warning,
                "Dictation cancelled",
                "The original pane changed",
                None,
            );
            self.request_redraw();
            return;
        }
        if changed {
            if let Err(e) = d.draw(self.output_size.0) {
                self.notify(Kind::Warning, "Voice", e.to_string(), None);
                return;
            }
            self.request_redraw();
        }
        self.dictation = Some(d);
    }

    fn deliver_dictation(&mut self, d: &Dictation, text: String) -> Result<()> {
        let id = d.pane;
        ensure!(
            self.voice_target(id).as_ref() == Some(&d.target),
            "The original pane changed"
        );
        if let Target::App(app) = d.target {
            let surface = self.visible_app(id).unwrap().clone();
            self.stage_paste(
                app,
                crate::api::server::Paste {
                    mime: "text/plain;charset=utf-8",
                    bytes: text.into_bytes().into(),
                },
            )?;
            if !self.try_paste_app(id, surface, true) {
                self.notify(
                    Kind::Message,
                    "Voice",
                    "Press Ctrl+V in the original app",
                    Some(id),
                );
            }
        } else {
            let pane = self.multiplexer.as_ref().and_then(|m| m.pane(id)).unwrap();
            if pane.remote().is_some() || pane.component_name().is_some() {
                ensure!(
                    pane.component_event(Event::Paste(text)),
                    "Pane could not accept dictation"
                );
            } else {
                ensure!(pane.has_input_capacity(text.len() + 12), "Terminal is busy");
                self.stream_input(id, Event::Paste(text));
            }
        }
        Ok(())
    }

    pub(crate) fn dictation_panel(
        &self,
    ) -> Option<(&MemoryRenderBuffer, Rectangle<i32, Physical>)> {
        let d = self.dictation.as_ref()?;
        let (width, height) = d.size;
        let (w, h) = self.output_size;
        Some((
            d.renderer.pixels(),
            Rectangle::new(
                ((w - width) / 2, (h - height - 64).max(0)).into(),
                d.size.into(),
            ),
        ))
    }
}
