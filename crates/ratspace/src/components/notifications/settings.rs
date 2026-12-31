//! Draft changes locally until the user saves them.
use crate::compositor::NotificationPreview;
use crate::{
    components::monitor::{BLUE, GREEN, MUTED, SELECTED},
    config::{Corner, NotificationConfig as Config, Sound},
    notifications::{Notification, audio},
};
use ratspace_component::EventSender;
use ratspace_component::prelude::*;
use serde_json::json;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

pub(in crate::components) struct Settings {
    draft: Config,
    preview: Option<NotificationPreview>,
    events: EventSender<()>,
    timer: Option<(Instant, mpsc::Sender<()>)>,
    controls: Rect,
    selected: usize,
    offset: usize,
    size: Rect,
    error: Option<String>,
    editing: Option<String>,
    player: Option<crate::voice::Task>,
    playback_error: Option<mpsc::Receiver<String>>,
}

const SOUND: usize = 7;
const LABELS: [&str; 8] = [
    "Banners",
    "Position",
    "Timeout",
    "Font size",
    "Width",
    "Margin",
    "Max visible",
    "Sound",
];

impl Settings {
    fn current() -> anyhow::Result<Config> {
        Ok(serde_json::from_value(workspace::call(
            "notification.settings",
            &json!({}),
        )?)?)
    }

    pub fn toggle_mute() -> anyhow::Result<()> {
        let mut settings = Self::current()?;
        settings.muted = !settings.silent();
        if settings.sound == Sound::Off {
            settings.sound = Sound::Space;
        }
        workspace::call("notification.configure", &json!(settings))?;
        Ok(())
    }

    pub fn open(events: EventSender<()>) -> anyhow::Result<Self> {
        let draft = Self::current()?;
        Ok(Self {
            draft,
            preview: NotificationPreview::new().ok(),
            events,
            timer: None,
            controls: Rect::default(),
            selected: 0,
            offset: 0,
            size: Rect::default(),
            error: None,
            editing: None,
            player: None,
            playback_error: None,
        })
    }

    fn change(&mut self, step: i16) {
        use Corner::*;
        let s = &mut self.draft;
        let (number, range) = match self.selected {
            0 => {
                s.enabled = !s.enabled;
                return;
            }
            1 => {
                let corners = [TopLeft, TopRight, BottomRight, BottomLeft];
                let idx = corners.iter().position(|&c| c == s.position).unwrap();
                s.position = corners[(idx as i16 + step).rem_euclid(4) as usize];
                return;
            }
            2 => (&mut s.timeout, Config::TIMEOUT),
            3 => (&mut s.font_size, Config::FONT_SIZE),
            4 => (&mut s.width, Config::WIDTH),
            5 => (&mut s.margin, Config::MARGIN),
            6 => (&mut s.max_visible, Config::COUNT),
            _ => {
                let modes = [Sound::Space, Sound::Voice, Sound::File, Sound::Off];
                let idx = modes.iter().position(|&mode| mode == s.sound).unwrap();
                s.muted = false;
                s.sound = modes[(idx as i16 + step).rem_euclid(4) as usize];
                self.player = None;
                self.playback_error = None;
                return;
            }
        };
        *number = number
            .saturating_add_signed(step)
            .clamp(*range.start(), *range.end());
    }

    fn replay(&mut self) {
        let duration = Duration::from_secs(self.draft.timeout.into());
        let events = self.events.clone();
        let (cancel, wait) = mpsc::channel();
        // Replacing or dropping the timer wakes the old waiter immediately.
        self.timer = Some((Instant::now() + duration, cancel));
        std::thread::spawn(move || {
            if matches!(
                wait.recv_timeout(duration),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                events.send(());
            }
        });
    }

    fn test_sound(&mut self) -> anyhow::Result<()> {
        self.player = None;
        let reader = if self.draft.sound == Sound::Voice {
            crate::config::Config::load()?.voice.reader
        } else {
            Vec::new()
        };
        let notice = Notification {
            summary: "Build complete".into(),
            body: "All 28 tests passed.".into(),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let events = self.events.clone();
        let mode = self.draft.sound;
        self.playback_error = Some(rx);
        self.player = audio::play(&self.draft, &reader, &notice, move |result| {
            if result.is_err() {
                let message = match mode {
                    Sound::File => "Check sound file and pw-play",
                    Sound::Voice => "Check voice.reader and PATH",
                    _ => "Check pw-play and PipeWire",
                };
                let _ = tx.send(message.into());
                events.send(());
            }
        })?;
        Ok(())
    }

    fn edit_file(&mut self, event: Event) {
        let path = self.editing.as_mut().unwrap();
        match event {
            Event::Key(k) if k.kind != crossterm::event::KeyEventKind::Release => match k.code {
                KeyCode::Esc => self.editing = None,
                KeyCode::Enter => self.draft.sound_file = self.editing.take().unwrap(),
                KeyCode::Backspace => {
                    path.pop();
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => path.clear(),
                KeyCode::Char(c) if !c.is_control() && path.len() + c.len_utf8() <= 4096 => {
                    path.push(c)
                }
                _ => {}
            },
            Event::Paste(text) if path.len() + text.len() <= 4096 => path.push_str(text.trim()),
            _ => {}
        }
    }

    /// Return true to close the panel.
    pub fn event(&mut self, event: Event) -> bool {
        if self.editing.is_some() {
            self.edit_file(event);
            return false;
        }
        let previous = self.selected;
        let key = match event {
            Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release => key.code,
            Event::Mouse(mouse) if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                if mouse.row == self.size.height.saturating_sub(1) {
                    if self.error.is_some() {
                        return false;
                    }
                    if self.selected == SOUND && self.draft.sound == Sound::File {
                        match mouse.column {
                            1..=11 => KeyCode::Char('e'),
                            15..=20 => KeyCode::Char('r'),
                            24..=29 => KeyCode::Enter,
                            _ => return false,
                        }
                    } else {
                        match mouse.column {
                            1..=6 => KeyCode::Enter,
                            10..=19 => KeyCode::Esc,
                            23 => KeyCode::Left,
                            25 => KeyCode::Right,
                            _ => return false,
                        }
                    }
                } else if self.controls.contains((mouse.column, mouse.row).into()) {
                    self.selected = self.offset + usize::from(mouse.row - self.controls.y);
                    self.timer = None;
                    if mouse.column < self.size.width.saturating_sub(17) {
                        return false;
                    }
                    if mouse.column < self.size.width.saturating_sub(9) {
                        KeyCode::Left
                    } else {
                        KeyCode::Right
                    }
                } else {
                    return false;
                }
            }
            _ => return false,
        };
        self.error = None;
        let before = self.draft.clone();
        match key {
            KeyCode::Esc => return true,
            KeyCode::Char('r') if self.draft.enabled => {
                self.replay();
                if let Err(error) = self.test_sound() {
                    self.error = Some(error.to_string());
                }
            }
            KeyCode::Char('e') if self.selected == SOUND && self.draft.sound == Sound::File => {
                self.editing = Some(self.draft.sound_file.clone());
            }
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.selected = (self.selected + 1) % LABELS.len()
            }
            KeyCode::Left | KeyCode::Char('h') => self.change(-1),
            KeyCode::Right | KeyCode::Char('l' | ' ') => self.change(1),
            KeyCode::Enter
                if self.draft.sound == Sound::File && self.draft.sound_file.is_empty() =>
            {
                self.selected = SOUND;
                self.editing = Some(String::new());
            }
            KeyCode::Enter => match workspace::call("notification.configure", &json!(self.draft)) {
                Ok(_) => return true,
                Err(e) => self.error = Some(e.to_string()),
            },
            _ => {}
        }
        if !self.draft.enabled {
            self.player = None;
            self.playback_error = None;
        }
        if self.draft != before || previous != self.selected {
            self.timer = None;
            if self.draft.enabled && self.selected == 2 {
                self.replay();
            }
        }
        false
    }

    pub fn render(&mut self, buf: &mut Buffer) {
        self.size = buf.area;
        let [title, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(buf.area);
        Line::from(" Notification settings")
            .bold()
            .fg(BLUE)
            .render(title, buf);
        let s = &self.draft;
        // Scroll settings on shorter panes to leave room for the sample.
        let rows = if body.height >= 6 {
            body.height.saturating_sub(5).clamp(2, LABELS.len() as u16)
        } else {
            body.height
        };
        let [body, sample] =
            Layout::vertical([Constraint::Length(rows), Constraint::Fill(1)]).areas(body);
        self.controls = body;
        if !sample.is_empty() {
            let [label, canvas] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(sample);
            let expired = self
                .timer
                .as_ref()
                .is_some_and(|(end, _)| Instant::now() >= *end);
            let caption = if !s.enabled {
                " Preview · Banners off"
            } else if expired {
                " Preview · Expired · r replay"
            } else {
                " Preview · r replay"
            };
            Line::from(caption).fg(MUTED).render(label, buf);
            buf.set_style(canvas, Style::default().bg(Color::Rgb(17, 24, 39)));
            if s.enabled && !expired && !canvas.is_empty() {
                let mut sample = s.clone();
                if self.selected != 6 {
                    sample.max_visible = 1;
                }
                let shown = self
                    .preview
                    .as_mut()
                    .is_some_and(|p| p.draw(sample, canvas).is_ok());
                if !shown {
                    Line::from(" Ratspace · Build complete")
                        .fg(GREEN)
                        .render(canvas, buf);
                }
            }
        }
        let values = [
            if s.enabled { "On" } else { "Off" }.to_owned(),
            s.position.label().to_owned(),
            format!("{} s", s.timeout),
            format!("{} px", s.font_size),
            format!("{} cols", s.width),
            format!("{} px", s.margin),
            s.max_visible.to_string(),
            if s.muted {
                format!("{} · mute", s.sound.label())
            } else {
                s.sound.label().to_owned()
            },
        ];
        self.offset = self
            .offset
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(body.height.into()));
        for (area, (index, label)) in body.rows().zip(LABELS.iter().enumerate().skip(self.offset)) {
            let selected = index == self.selected;
            if selected {
                buf.set_style(area, Style::default().bg(SELECTED));
            }
            if index == SOUND
                && let Some(path) = self.editing.as_ref()
            {
                use unicode_width::UnicodeWidthChar;
                let mut left = area.width.saturating_sub(2) as usize;
                let mut start = path.len();
                for (i, c) in path.char_indices().rev() {
                    let Some(rest) = left.checked_sub(c.width().unwrap_or_default()) else {
                        break;
                    };
                    start = i;
                    left = rest;
                }
                Line::from(format!(" {}▏", &path[start..]))
                    .fg(GREEN)
                    .render(area, buf);
                continue;
            }
            let [name, control] =
                Layout::horizontal([Constraint::Fill(1), Constraint::Length(17)]).areas(area);
            let title = if index == SOUND && s.sound == Sound::File {
                format!(
                    " Sound · {}",
                    if s.sound_file.is_empty() {
                        "e edit path"
                    } else {
                        &s.sound_file
                    }
                )
            } else {
                format!(" {label}")
            };
            Line::from(title).render(name, buf);
            let value = if selected {
                format!("‹ {:^12} ›", values[index])
            } else {
                values[index].clone()
            };
            Line::from(value)
                .centered()
                .fg(if selected { GREEN } else { BLUE })
                .render(control, buf);
        }
        if let Some(error) = self
            .playback_error
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.error = Some(error);
        }
        if let Some(error) = &self.error {
            Line::from(error.as_str())
                .fg(Color::LightRed)
                .render(footer, buf);
        } else {
            let hint = if self.editing.is_some() {
                " ↵ set path   esc cancel   ^u clear"
            } else if self.selected == SOUND && s.sound == Sound::File {
                " e edit path   r test   ↵ save"
            } else {
                " ↵ save   esc cancel   ← → adjust"
            };
            Line::from(hint).fg(MUTED).render(footer, buf);
        }
    }
}
