//! Capture once on connection. Later captures require opt-in.
use super::{
    automation::{CHANGED, EXIT},
    images::{self, Region},
};
use std::time::{Duration, Instant};
const CAPTURE: Port<()> = Port::signal("capture");
use super::{
    SCREENSHOT,
    monitor::{BLUE, GREEN, MUTED, PANEL, TEXT},
};
use ratspace_component::prelude::*;
use serde_json::json;

enum Trigger {
    Initial,
    Manual,
    Region,
    Signal,
}

#[derive(Default)]
struct Capture {
    windows: Vec<(String, String)>,
    index: usize,
    initial: bool,
    destination: Option<super::output::Destination>,
    path: Option<String>,
    revision: Option<u64>,
    waiting_for_frame: bool,
    image: Option<images::Image>,
    status: String,
    auto_capture: bool,
    automatic: images::Recent,
    last: Option<Instant>,
    crop: Option<(image::DynamicImage, Region)>,
}

pub(super) fn run() -> anyhow::Result<()> {
    let mut capture = Capture::default();
    capture.refresh();
    ratspace_component::run(capture)?;
    Ok(())
}

impl Capture {
    fn refresh(&mut self) -> bool {
        let scope = Scope::current();
        let own_id = std::env::var("RATSPACE_PANE").unwrap_or_default();
        let snapshot = match scope {
            Scope::Pane => scope.snapshot(),
            Scope::Workspace => workspace::call("workspace.snapshot", &json!({"revisions":true})),
        };
        let Ok(value) = snapshot else {
            let changed = !self.windows.is_empty();
            self.windows.clear();
            self.index = 0;
            self.reset();
            return changed;
        };
        let panes = value["panes"].as_array().into_iter().flatten();
        let apps = value["apps"].as_array().into_iter().flatten();
        let route = if scope == Scope::Workspace {
            panes
                .clone()
                .find(|p| p["id"] == own_id)
                .and_then(|p| p.get("destination"))
        } else {
            value.get("destination")
        };
        let destination = route.and_then(|d| serde_json::from_value(d.clone()).ok());
        let rerouted = self.destination != destination;
        self.destination = destination;
        let current = self.windows.get(self.index).map(|w| &w.0);
        // Keep apps and terminals first when a component also supplies a trigger.
        let targets = panes.clone().filter(|p| {
            p["open"] == true
                && p["id"] != own_id
                && p["dialog"] != true
                && (p["pid"].is_number() || p["remote"]["connected"] == true)
        });
        let windows: Vec<_> = apps
            .clone()
            .filter(|app| app["pane"].is_string())
            .chain(targets.clone().filter(|p| p["component"].is_null()))
            .chain(targets.filter(|p| !p["component"].is_null()))
            .filter_map(|target| {
                let id = target["id"].as_str()?;
                let label = target["title"]
                    .as_str()
                    .filter(|t| !t.is_empty())
                    .or_else(|| target["app_id"].as_str())
                    .or_else(|| target["component"].as_str())
                    .unwrap_or(id)
                    .replace(char::is_control, "");
                Some((id.to_owned(), label))
            })
            .collect();
        let index = windows
            .iter()
            .position(|a| Some(&a.0) == current)
            .unwrap_or_default();
        let selected = windows.get(index).map(|w| &w.0);
        let target = selected.and_then(|id| panes.chain(apps).find(|v| v["id"] == *id));
        if selected != current {
            self.reset();
            self.initial = scope == Scope::Pane && selected.is_some();
        }
        // Splitting the source to open Capture can temporarily invalidate its grid.
        // Keep the selection and previous revision until its resized frame arrives.
        self.waiting_for_frame =
            target.is_some_and(|v| v["component"].is_string() && v["component_ready"] != true);
        if !self.waiting_for_frame {
            self.revision = target.and_then(|v| v["revision"].as_u64());
        }
        if windows == self.windows {
            return rerouted;
        }
        self.index = index;
        self.windows = windows;
        true
    }

    fn first_frame(&mut self) -> bool {
        if self.waiting_for_frame || !std::mem::take(&mut self.initial) {
            return false;
        }
        if let Err(e) = self.grab(Trigger::Initial) {
            self.status = e.to_string();
        }
        true
    }

    fn reset(&mut self) {
        self.initial = false;
        self.revision = None;
        self.auto_capture = false;
        self.crop = None;
        self.path = None;
        self.image = None;
        self.status.clear();
    }

    fn forward(&mut self, manual: bool) {
        if let (Some(dest), Some(path)) = (&self.destination, &self.path) {
            // An auto-capture must not feed its own changes back into the source.
            if !manual
                && self
                    .windows
                    .get(self.index)
                    .is_some_and(|(id, _)| id == &dest.pane || Some(id) == dest.app.as_ref())
            {
                return;
            }
            self.status = dest
                .paste(path, true, manual)
                .unwrap_or_else(|e| e.to_string());
        }
    }

    fn publish(
        &mut self,
        path: String,
        image: image::DynamicImage,
        manual: bool,
    ) -> anyhow::Result<()> {
        SCREENSHOT.send(&path)?;
        self.status = format!("{} × {}  {}", image.width(), image.height(), path);
        self.image = Some(images::prepare(&image, None));
        self.path = Some(path);
        self.forward(manual);
        Ok(())
    }

    fn grab(&mut self, trigger: Trigger) -> anyhow::Result<()> {
        let Some((id, _)) = self.windows.get(self.index) else {
            return Ok(());
        };
        // The user may have disconnected a pane since the last tick.
        let id = id.clone();
        if self.refresh() && self.windows.get(self.index).is_none_or(|w| w.0 != id) {
            anyhow::bail!("Window changed. Select a window again");
        }
        if self.waiting_for_frame {
            if matches!(trigger, Trigger::Initial | Trigger::Signal) {
                self.initial = true;
                return Ok(());
            }
            anyhow::bail!("Waiting for the component to draw");
        }
        if let Some((image, r)) = self.crop.take() {
            let (x, y, w, h) = r.bounds(image.width(), image.height());
            let cut = image.crop_imm(x, y, w, h);
            let path = images::save(cut.to_rgba8())?;
            workspace::call("clipboard.image", &json!({"path": path}))?;
            return self.publish(path, cut, true);
        }
        let result = workspace::call(
            if id.starts_with("pane-") {
                "pane.screenshot"
            } else {
                "app.capture"
            },
            // Streaming frames and an unfinished crop must never replace a user copy.
            &json!({"id":id, "clipboard":matches!(trigger, Trigger::Initial | Trigger::Manual)}),
        )?;
        let path = serde_json::from_value::<String>(result["path"].clone())?;
        if matches!(trigger, Trigger::Initial | Trigger::Signal) {
            self.automatic.remember(&path);
        }
        let image = images::png(path.as_ref());
        if matches!(trigger, Trigger::Region) {
            std::fs::remove_file(&path)?;
            let image = image?;
            self.auto_capture = false;
            self.image = Some(images::prepare(&image, Some(Region::default())));
            self.crop = Some((image, Region::default()));
            self.status = "Choose the area to share".into();
            Ok(())
        } else {
            self.publish(path, image?, matches!(trigger, Trigger::Manual))
        }
    }
}

impl Component for Capture {
    fn compact(&self) -> Option<String> {
        let target = self
            .windows
            .get(self.index)
            .map(|(_, name)| name.as_str())
            .unwrap_or("No target");
        let state = if self.auto_capture {
            "Auto"
        } else if self.path.is_some() {
            "Captured"
        } else {
            "Waiting"
        };
        Some(format!("{state} · {target}"))
    }
    fn ports(&self) -> Ports {
        Ports::new()
            .input(CHANGED)
            .input(CAPTURE)
            .input(EXIT)
            .output(SCREENSHOT)
    }

    fn message(&mut self, msg: &PortMessage) -> bool {
        if !self.auto_capture
            || !(CAPTURE.read(msg).ok().flatten().is_some()
                || CHANGED.read(msg).ok().flatten().is_some()
                || EXIT.read(msg).ok().flatten().is_some())
            || self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return false;
        }
        self.last = Some(Instant::now());
        if let Err(e) = self.grab(Trigger::Signal) {
            self.auto_capture = false;
            self.status = e.to_string()
        }
        true
    }

    fn disconnected(&mut self, _: &str) -> bool {
        self.auto_capture = false;
        self.refresh();
        true
    }

    fn tick(&mut self) -> bool {
        let previous = self.destination.clone();
        let before = self.revision;
        let changed = self.refresh();
        if self.first_frame() {
            return true;
        }
        if previous != self.destination && self.crop.is_none() {
            if self.destination.is_some() {
                self.forward(true);
            } else {
                self.status = self.path.clone().unwrap_or_default();
            }
            return true;
        }
        if self.auto_capture && before.is_some() && self.revision != before {
            if self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
            {
                self.revision = before;
                return changed;
            }
            self.last = Some(Instant::now());
            if let Err(e) = self.grab(Trigger::Signal) {
                self.auto_capture = false;
                self.status = e.to_string();
            }
            return true;
        }
        changed
    }

    fn event(&mut self, event: Event) -> bool {
        if matches!(event, Event::Resize(..) | Event::FocusGained) {
            return self.first_frame();
        }
        let Event::Key(key) = event else { return false };
        if key.kind == crossterm::event::KeyEventKind::Release {
            return false;
        }
        if key.code == KeyCode::Esc {
            self.reset();
            return true;
        }
        if let Some((image, r)) = &mut self.crop
            && key.code != KeyCode::Enter
        {
            if !r.adjust(key.code, key.modifiers.contains(KeyModifiers::SHIFT)) {
                return false;
            }
            self.image = Some(images::prepare(image, Some(*r)));
            return true;
        }
        let n = self.windows.len().max(1);
        let before = self.index;
        match key.code {
            KeyCode::BackTab => self.index = (self.index + n - 1) % n,
            KeyCode::Tab => self.index = (self.index + 1) % n,
            KeyCode::Char('a')
                if !self.windows.is_empty()
                    && key.kind == crossterm::event::KeyEventKind::Press =>
            {
                self.auto_capture = !self.auto_capture
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'r')
                if key.kind == crossterm::event::KeyEventKind::Press =>
            {
                if let Err(e) = self.grab(if key.code == KeyCode::Char('r') {
                    Trigger::Region
                } else {
                    Trigger::Manual
                }) {
                    self.status = e.to_string()
                }
            }
            _ => return false,
        }
        if self.index != before {
            self.reset();
            self.refresh();
        }
        true
    }

    fn render(&mut self, buf: &mut Buffer) {
        let area = buf.area;
        buf.set_style(area, Style::default().bg(PANEL).fg(TEXT));
        let [title, body, status, hint] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let label = self
            .windows
            .get(self.index)
            .map_or("Connect an app, terminal or component", |w| &w.1);
        Line::from(format!(
            " {}{label}",
            if self.auto_capture {
                "Auto-capture · "
            } else {
                ""
            }
        ))
        .bold()
        .fg(BLUE)
        .render(title, buf);
        Line::from(format!(" {}", self.status))
            .fg(GREEN)
            .render(status, buf);
        Line::from(if self.crop.is_some() {
            " arrows move   shift+arrows size   ↵ share   esc cancel"
        } else {
            " ↵ snap  r crop  a auto-capture  Tab target"
        })
        .fg(MUTED)
        .render(hint, buf);
        if body.is_empty() {
            return;
        }
        let Some(image) = &self.image else {
            Paragraph::new("Capture a PNG")
                .wrap(widgets::Wrap { trim: true })
                .fg(MUTED)
                .centered()
                .render(body, buf);
            return;
        };
        images::draw(image, body);
    }
}
