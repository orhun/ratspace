use super::{Backend, Mode, Voice};
use crate::components::monitor::{BLUE, GREEN, MUTED, PANEL, TEXT};
use ratspace_component::prelude::*;

const ALERT: Color = Color::Rgb(245, 155, 141);
const GOLD: Color = Color::Rgb(246, 196, 83);

impl Voice {
    pub(super) fn draw(&mut self, buf: &mut Buffer) {
        if let Some(editor) = &self.editor {
            editor.render(buf);
            return;
        }
        let area = buf.area;
        buf.set_style(area, Style::default().bg(PANEL).fg(TEXT));
        let area = area.inner(Margin::new(u16::from(area.width > 8), 0));
        if area.is_empty() {
            return;
        }
        if matches!(
            self.mode,
            Mode::Setup | Mode::Downloading | Mode::Devices | Mode::Help
        ) {
            self.panel(area, buf);
            return;
        }
        let editing = self.draft.editing();
        let recording = self.mode == Mode::Recording;
        let waiting = recording || self.mode == Mode::Transcribing;
        let label = match self.mode {
            Mode::Setup | Mode::Downloading | Mode::Devices | Mode::Help => unreachable!(),
            Mode::Recording => "● Recording",
            Mode::Transcribing => "Transcribing",
            Mode::Reading => "Reading aloud",
            Mode::Ready if editing => "Edit draft",
            Mode::Ready if self.draft.text.is_empty() => "Ready",
            Mode::Ready => "Review",
        };
        let needs_setup = self.needs_setup();
        let keys = match self.mode {
            Mode::Ready if editing => "Enter keep   Esc undo",
            Mode::Ready if needs_setup => "d setup   m mic   ? help",
            Mode::Ready if self.draft.text.is_empty() => "Space record   m mic   ? help",
            Mode::Ready if area.width < 26 => "Enter send  ? help",
            Mode::Ready if area.width < 45 => "Space rec   Enter send   ?",
            Mode::Ready => "Space record   e edit   Enter publish   ? help",
            Mode::Recording => "Space stop   Esc discard",
            Mode::Transcribing | Mode::Reading => "Esc cancel",
            _ => unreachable!(),
        };
        let wrap = widgets::Wrap { trim: true };
        let hint = Paragraph::new(keys).fg(BLUE).wrap(wrap);
        let note = Paragraph::new(self.note.as_str()).fg(MUTED).wrap(wrap);
        let rows = |p: &Paragraph| {
            (p.line_count(area.width) as u16).min(area.height.saturating_sub(3) / 2)
        };
        let [title, options, meter, body, feedback, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(u16::from(
                !editing && area.height >= 5 && self.mode != Mode::Reading,
            )),
            Constraint::Length(u16::from(waiting && area.height > 3)),
            Constraint::Fill(1),
            Constraint::Length(if self.note.is_empty() { 0 } else { rows(&note) }),
            Constraint::Length(rows(&hint).max(1)),
        ])
        .areas(area);
        let label = if self.error.is_some() {
            "Voice error"
        } else if needs_setup {
            "Setup needed"
        } else {
            label
        };
        let mut heading = vec![
            label
                .fg(if self.error.is_some() || needs_setup {
                    ALERT
                } else if waiting {
                    GOLD
                } else {
                    GREEN
                })
                .bold(),
        ];
        if waiting {
            let time = self.started.elapsed().as_secs();
            heading.push(format!("  {:02}:{:02}", time / 60, time % 60).fg(TEXT));
        }
        heading.push(format!("  {}", self.settings.label()).fg(BLUE));
        if self.settings.backend == Backend::Whisper {
            heading.push(format!("  {}", self.settings.languages[self.language]).fg(MUTED));
        }
        Line::from(heading).render(title, buf);
        if !options.is_empty() {
            let mut toggles = Vec::new();
            if self.signals {
                let linked = if options.width < 31 {
                    "Linked  "
                } else {
                    "Linked recording on  "
                };
                toggles.push(linked.fg(GOLD).bold());
            }
            let compact = options.width < if self.signals { 40 } else { 18 };
            toggles.push(match (self.auto_publish, compact) {
                (true, true) => "Auto on".fg(GOLD).bold(),
                (true, false) => "Auto-publish on".fg(GOLD).bold(),
                (false, true) => "a Auto off".fg(MUTED),
                (false, false) => "a Auto-publish off".fg(MUTED),
            });
            if !self.signals && self.settings.uses_pipewire() {
                toggles.push(format!("   {}", self.check.label(&self.settings.device)).fg(MUTED));
            }
            Line::from(toggles).render(options, buf);
        }
        hint.render(footer, buf);
        note.render(feedback, buf);
        if let Some(error) = &self.error {
            self.details(error.clone(), body, buf);
            return;
        }
        if needs_setup {
            let mut lines = self.check.problems.clone();
            if self.check.model.as_ref().is_some_and(|m| m.download) {
                lines.push(format!(
                    "{} model missing. Press d to download it.",
                    self.settings.label()
                ));
            }
            self.details(lines.join("\n\n"), body, buf);
            return;
        }
        if waiting {
            Line::from(self.wave.line(meter.width as usize))
                .fg(GOLD)
                .render(meter, buf);
        }

        let text = if waiting {
            &self.partial
        } else {
            &self.draft.text
        };
        let line = if editing {
            let (before, after) = text.split_at(self.draft.cursor);
            let end = after.ceil_char_boundary(1);
            let cursor = if after.is_empty() { " " } else { &after[..end] };
            Line::from(vec![
                before.into(),
                cursor.bg(GOLD).fg(PANEL),
                after[end..].into(),
            ])
        } else if text.is_empty() {
            if waiting {
                "Listening…".fg(MUTED).into()
            } else {
                "Press Space to start dictating.".fg(MUTED).into()
            }
        } else {
            Line::from(text.as_str())
        };
        let p = Paragraph::new(line).wrap(wrap);
        let count = if editing {
            Paragraph::new(format!("{}_", &text[..self.draft.cursor]))
                .wrap(wrap)
                .line_count(body.width)
        } else {
            p.line_count(body.width)
        };
        let last = count.saturating_sub(body.height as usize) as u16;
        let top = if waiting || editing {
            last
        } else {
            let step = body.height.saturating_sub(1).max(1);
            self.page = self.page.min(last.div_ceil(step));
            if last > 0 && title.width >= 40 {
                Line::from("PgUp/PgDn")
                    .right_aligned()
                    .fg(MUTED)
                    .render(title, buf);
            }
            self.page.saturating_mul(step).min(last)
        };
        p.scroll((top, 0)).render(body, buf);
    }
}

impl Voice {
    fn details(&mut self, text: String, area: Rect, buf: &mut Buffer) {
        self.scroll_text(Paragraph::new(text), area, buf);
    }

    fn scroll_text(&mut self, p: Paragraph, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let p = p.fg(TEXT).wrap(widgets::Wrap { trim: true });
        let max = p
            .line_count(area.width)
            .saturating_sub(area.height as usize) as u16;
        self.scroll = self.scroll.min(max);
        p.scroll((self.scroll, 0)).render(area, buf);
        if max > 0 {
            let arrow = if self.scroll < max { "↓" } else { "↑" };
            buf[(area.right() - 1, area.bottom() - 1)]
                .set_symbol(arrow)
                .set_fg(GOLD);
        }
    }

    fn panel(&mut self, area: Rect, buf: &mut Buffer) {
        let (title, keys) = match self.mode {
            Mode::Help => ("Voice shortcuts", "↑↓ scroll   ? or Esc back"),
            Mode::Devices => ("Microphone", "↑↓ select   Enter use   m refresh   Esc back"),
            Mode::Downloading => ("Model setup", "Esc cancel"),
            _ if self.check.model.as_ref().is_some_and(|s| s.download) => {
                ("Model setup", "Enter download   b engine   Esc back")
            }
            _ => ("Model setup", "b engine   m mic   Esc back"),
        };
        let footer = Paragraph::new(keys)
            .wrap(widgets::Wrap { trim: true })
            .fg(BLUE);
        let [title_bar, body, hint] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length((footer.line_count(area.width) as u16).min(2)),
        ])
        .areas(area);
        footer.render(hint, buf);
        Line::from(vec![
            title.bold().fg(GOLD),
            format!("  {}", self.settings.label()).fg(MUTED),
        ])
        .render(title_bar, buf);
        if let Some(error) = &self.error
            && self.mode != Mode::Help
        {
            Line::from("Setup failed".bold().fg(ALERT)).render(title_bar, buf);
            self.details(error.clone(), body, buf);
            return;
        }
        match self.mode {
            Mode::Help => {
                let key = |k: &str, action: &'static str| {
                    Line::from(vec![format!("{k:<8}").fg(BLUE).bold(), action.into()])
                };
                let mut lines = vec![
                    key("Space", "Start or stop recording"),
                    key("Enter", "Publish the reviewed draft"),
                    key("a", "Auto-publish finished recordings"),
                    key("e", "Edit the draft here"),
                    key("v", "Open the draft in $EDITOR"),
                    key("m", "Choose a microphone"),
                    key("d", "Check setup or download a model"),
                    key("b", "Switch Whisper / Vosk"),
                ];
                if self.settings.backend == Backend::Whisper {
                    lines.push(key("l", "Cycle languages"));
                }
                if self.settings.history > 0 {
                    lines.push(key("↑↓", "Browse draft history"));
                }
                lines.extend([
                    key("PgUp/Dn", "Scroll the draft"),
                    key("Tab", "Choose a pane to read"),
                    key("s", "Read its text aloud"),
                    key("r", "Allow linked panes to control recording"),
                    key("Esc", "Cancel and turn off automation"),
                    Line::default(),
                    Line::from("Auto-publish sends only the final text. It never presses Enter in a terminal.".fg(MUTED)),
                ]);
                self.scroll_text(Paragraph::new(lines), body, buf);
            }
            Mode::Devices if self.check.busy => {
                self.details("Looking for microphones…".into(), body, buf)
            }
            Mode::Devices => {
                let mut items = vec![Line::from("Default input")];
                items.extend(
                    self.check
                        .devices
                        .iter()
                        .map(|d| Line::from(d.label.as_str())),
                );
                let mut state =
                    widgets::ListState::default().with_selected(Some(self.check.selected));
                let [list, note] = Layout::vertical([
                    Constraint::Fill(1),
                    Constraint::Length(if items.len() == 1 {
                        body.height.saturating_sub(1)
                    } else {
                        1
                    }),
                ])
                .areas(body);
                StatefulWidget::render(
                    widgets::List::new(items)
                        .highlight_symbol("› ")
                        .highlight_style(
                            Style::new()
                                .fg(GOLD)
                                .bg(crate::components::monitor::SELECTED)
                                .bold(),
                        ),
                    list,
                    buf,
                    &mut state,
                );
                let label = if self.check.devices.is_empty() {
                    self.check
                        .problems
                        .last()
                        .map(String::as_str)
                        .unwrap_or("No inputs found")
                } else if self.check.selected == 0 {
                    "Use the configured or system input"
                } else {
                    &self.check.devices[self.check.selected - 1].name
                };
                Paragraph::new(label)
                    .wrap(widgets::Wrap { trim: true })
                    .fg(MUTED)
                    .render(note, buf);
            }
            Mode::Downloading => self.details(self.note.clone(), body, buf),
            _ if self.check.busy => self.details("Checking setup…".into(), body, buf),
            _ => {
                let mut lines = self.check.problems.clone();
                if let Some(model) = &self.check.model {
                    lines.push(model.description.clone());
                }
                self.details(lines.join("\n\n"), body, buf);
            }
        }
    }
}
