//! Interactive, local configuration editor. Only Ctrl+S writes or reloads settings.
mod document;
mod draw;
mod edit;
mod effects;
mod input;
mod mouse;
mod preview;
mod sections;
mod slider;
#[cfg(test)]
mod tests;
mod themes;

use anyhow::{Result, ensure};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyEventKind,
    },
    execute,
};
use document::{Document, set};
use edit::Edit;
use ratatui::layout::Rect;
use sections::{TABS, THEMES};
use std::{
    io::{self, IsTerminal},
    time::{Duration, Instant},
};
use toml_edit::{DocumentMut, Value};

/// Remotes uses the same atomic save, validation and backup as the full editor.
pub(crate) fn save_explorer_drag(enabled: bool) -> Result<()> {
    let mut doc = Document::open()?;
    set(
        &mut doc.draft,
        "components",
        "explorer_drag",
        Some(Value::from(enabled)),
    )?;
    if doc.dirty() {
        doc.save()?;
    }
    Ok(())
}

struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste);
        ratatui::restore();
    }
}

pub(crate) fn run() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "run ratspace config in an interactive terminal"
    );
    let mut editor = Editor::new(Document::open()?);
    let mut terminal = ratatui::try_init()?;
    let _restore = Restore;
    execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
    loop {
        terminal.draw(|frame| editor.draw(frame.buffer_mut()))?;
        loop {
            let interval = if editor.section() == "spacelock" {
                80
            } else {
                150
            };
            if editor.animate() && !event::poll(Duration::from_millis(interval))? {
                break;
            }
            let result = match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => editor.key(k),
                Event::Mouse(mouse)
                    if !editor.recording
                        && matches!(
                            mouse.kind,
                            event::MouseEventKind::Down(_)
                                | event::MouseEventKind::Drag(event::MouseButton::Left)
                                | event::MouseEventKind::Up(event::MouseButton::Left)
                                | event::MouseEventKind::ScrollUp
                                | event::MouseEventKind::ScrollDown
                        ) =>
                {
                    editor.mouse(mouse)
                }
                Event::Paste(text) if editor.edit.is_some() => {
                    editor
                        .edit
                        .as_mut()
                        .unwrap()
                        .insert(&text.replace(['\n', '\r'], " "));
                    Ok(false)
                }
                Event::Resize(..) => break,
                _ => continue,
            };
            match result {
                Err(error) => editor.message = Some(format!("{error:#}")),
                Ok(true) => return Ok(()),
                Ok(false) => {}
            }
            break;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Groups,
    Fields,
    Items,
}
#[derive(Clone, Copy)]
enum Target {
    Tab(usize),
    Group(usize),
    Row(usize),
    Slider(usize, slider::Slider),
    Swatch([u8; 3]),
    Channel(usize),
    Section(&'static str),
    Effect(usize),
    ApplyEffects,
    Save,
}

struct Drag {
    area: Rect,
    target: Target,
    commit: bool,
}

struct Editor {
    doc: Document,
    history: Vec<String>,
    dirty: bool,
    tab: usize,
    group: usize,
    focus: Focus,
    field: usize,
    item: usize,
    fields: Vec<String>,
    presets: Vec<&'static str>,
    preview: Option<DocumentMut>,
    edit: Option<Edit>,
    effects: Option<effects::Effects>,
    drag: Option<Drag>,
    recording: bool,
    message: Option<String>,
    discard: bool,
    hits: Vec<(Rect, Target)>,
    started: Instant,
    sample: preview::Sample,
    page: usize,
}

impl Editor {
    fn new(doc: Document) -> Self {
        let fields = sections::fields(&doc, TABS[0].1[0].1);
        Self {
            doc,
            history: vec![],
            dirty: false,
            tab: 0,
            group: 0,
            focus: Focus::Groups,
            field: 0,
            item: 0,
            fields,
            presets: themes::names(),
            preview: None,
            edit: None,
            effects: None,
            drag: None,
            recording: false,
            message: None,
            discard: false,
            hits: vec![],
            started: Instant::now(),
            sample: Default::default(),
            page: 5,
        }
    }

    fn section(&self) -> &'static str {
        TABS[self.tab].1.get(self.group).map_or("theme", |(_, s)| s)
    }

    fn name(&self) -> &str {
        self.fields.get(self.field).map_or("", String::as_str)
    }

    fn opacity(&self) -> f64 {
        if self
            .doc
            .get("theme", "background_image")
            .and_then(toml_edit::Item::as_str)
            .is_some_and(|s| !s.is_empty())
        {
            0.8
        } else {
            1.
        }
    }

    fn value(&self) -> Value {
        self.doc
            .get(self.section(), self.name())
            .and_then(|i| i.clone().into_value().ok())
            .unwrap_or_else(|| match self.name() {
                "pane_opacity" => Value::from(self.opacity()),
                "warning_color" => self
                    .doc
                    .get("spacebar.theme", "warning")
                    .and_then(toml_edit::Item::as_str)
                    .map(Value::from)
                    .unwrap_or_else(|| sections::fallback(self.name())),
                _ => sections::fallback(self.name()),
            })
    }

    fn refresh(&mut self) {
        #[cfg(feature = "lock")]
        self.refresh_lock();
        let selected = self.name().to_owned();
        self.fields = sections::fields(&self.doc, self.section());
        if let Some(position) = self.fields.iter().position(|k| *k == selected) {
            self.field = position;
        }
        self.field = self.field.min(self.fields.len().saturating_sub(1));
        if self.focus == Focus::Items {
            if let Some(array) = self.value().as_array() {
                self.item = self.item.min(array.len());
            } else {
                self.focus = Focus::Fields;
            }
        }
    }

    fn select(&mut self, tab: usize, group: usize) -> Result<()> {
        #[cfg(feature = "lock")]
        if TABS[tab]
            .1
            .get(group)
            .is_none_or(|(_, s)| *s != "spacelock")
        {
            self.sample.clear_lock();
        }
        self.tab = tab;
        self.group = group;
        self.fields.clear();
        self.field = 0;
        self.focus = Focus::Groups;
        self.refresh();
        self.preview = if tab == THEMES {
            Some(themes::apply(&self.doc, group)?)
        } else {
            None
        };
        Ok(())
    }

    fn change(&mut self, next: DocumentMut) {
        let old = self.doc.draft.to_string();
        if old != next.to_string() {
            if self.history.len() == 40 {
                self.history.remove(0);
            }
            self.history.push(old);
            self.doc.draft = next;
            self.dirty = self.doc.dirty();
            self.refresh();
        }
    }

    fn write(&mut self, key: Option<&str>, value: Option<Value>) -> Result<()> {
        let mut next = self.doc.draft.clone();
        set(
            &mut next,
            self.section(),
            key.unwrap_or_else(|| self.name()),
            value,
        )?;
        self.change(next);
        Ok(())
    }

    fn apply(&mut self, value: Value) -> Result<()> {
        self.write(None, Some(value))
    }

    fn save(&mut self) -> Result<()> {
        self.accept_effects()?;
        if self.edit.is_some() {
            self.accept()?;
        }
        if self.preview.is_some() {
            self.message = Some(
                "Press Enter to use this palette, or leave Themes to keep your current colors."
                    .into(),
            );
            return Ok(());
        }
        if !self.dirty && self.doc.path.exists() {
            self.message = Some("No changes to save".into());
            return Ok(());
        }
        let backup = self.doc.save()?;
        self.dirty = false;
        let status = if std::env::var_os("RATSPACE_SOCKET").is_some() {
            match ratspace_component::workspace::call("config.reload", &serde_json::json!({})) {
                Ok(_) => "Saved and reloaded".to_owned(),
                Err(error) => format!("Saved. Reload failed: {error}"),
            }
        } else {
            "Saved. Run ratspace reload to apply".into()
        };
        self.message = Some(format!(
            "{status}   backups/{}",
            backup.file_name().unwrap().to_string_lossy()
        ));
        Ok(())
    }
}
