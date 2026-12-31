//! Git-aware project browser. This runs as an ordinary SDK component.
mod chooser;
pub(super) mod diff;
pub(super) mod project;
mod view;
use super::{PANEL, automation};
use project::{Entry, Project};
use ratspace_component::prelude::*;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

// Keep the pressed row stable while the pointer crosses the tree. A drop
// must never copy the last row the pointer happened to pass over.
const DRAG_FILE: Port<serde_json::Value> = Port::state("drag-file");

// Remote viewers ask the host to open this selection, never a path supplied by the viewer.
pub(crate) const DIRECTORY: Port<String> = Port::state("directory");

pub(crate) fn terminal_key(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('t')
        && key.modifiers.is_empty()
        && key.kind == crossterm::event::KeyEventKind::Press
}

const MUTED: Color = Color::Rgb(142, 158, 181);
const TEXT: Color = Color::Rgb(213, 223, 236);
const BLUE: Color = Color::Rgb(147, 193, 240);
const GOLD: Color = Color::Rgb(229, 190, 114);
const GREEN: Color = Color::Rgb(154, 204, 164);
const RED: Color = Color::Rgb(234, 148, 151);
const SELECTED: Color = Color::Rgb(41, 58, 79);

struct Tree {
    entries: Vec<Entry>,
    labels: Arc<[ratcn::ListItem<usize>]>,
    cursor: usize,
    offset: usize,
}

enum Message {
    Move(usize, usize),
    Open(usize),
    Scroll(usize),
}

struct Preview {
    diff: bool,
    lines: Vec<String>,
    offset: usize,
    horizontal: usize,
}

struct Explorer {
    project: Project,
    tree: Tree,
    preview: Option<Preview>,
    document: Option<super::document::Preview>,
    chooser: Option<chooser::Chooser>,
    list: Ratcn<Tree, Message>,
    theme: Theme,
    rows: usize,
    published: Option<Option<PathBuf>>,
    published_directory: Option<PathBuf>,
    embedded: bool,
}

pub(crate) fn run() -> anyhow::Result<()> {
    if let (Some(req_path), Some(res_path)) = (
        std::env::var_os("RATSPACE_FILE_CHOOSER_REQUEST"),
        std::env::var_os("RATSPACE_FILE_CHOOSER_RESULT"),
    ) {
        let data = std::fs::read_to_string(&req_path)?;
        let request: crate::portals::FileChooserRequest = serde_json::from_str(&data)?;
        let explorer = Explorer::new_chooser(request, Some(res_path.into()));
        ratspace_component::run(explorer)?;
        return Ok(());
    }
    let cwd = std::env::current_dir()?;
    let mut explorer = Explorer::new(Project::new(&cwd));
    if let Some(path) = std::env::var_os("RATSPACE_PREVIEW_FILE") {
        let position = std::env::var("RATSPACE_PREVIEW_POSITION")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        explorer.document = Some(super::document::Preview::at(path.into(), position));
        explorer.reveal_file(None);
    }
    ratspace_component::run(explorer)?;
    Ok(())
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|ch| if ch.is_control() { '�' } else { ch })
        .collect()
}

impl Explorer {
    fn new(project: Project) -> Self {
        let mut theme = Theme::default();
        theme.background = PANEL;
        theme.field = PANEL;
        theme.foreground = TEXT;
        theme.muted_foreground = MUTED;
        theme.primary = BLUE;
        let mut explorer = Self {
            project,
            tree: Tree {
                entries: vec![],
                labels: Arc::from([]),
                cursor: 0,
                offset: 0,
            },
            list: Ratcn::new(),
            preview: None,
            document: None,
            chooser: None,
            rows: 1,
            published: None,
            published_directory: None,
            embedded: false,
            theme,
        };
        explorer.rebuild();
        explorer
    }

    fn new_chooser(
        request: crate::portals::FileChooserRequest,
        result_path: Option<std::path::PathBuf>,
    ) -> Self {
        let cwd = request
            .current_folder
            .clone()
            .filter(|p| p.is_dir())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| std::path::PathBuf::from("/"));
        let mut explorer = Self::new(Project::browse(&cwd));
        explorer.chooser = Some(chooser::Chooser::new(request, result_path));
        explorer.tree.entries.clear();
        explorer.tree.cursor = 0;
        explorer.tree.offset = 0;
        explorer.rebuild();
        explorer
    }

    fn rebuild(&mut self) {
        let entries = self.project.entries();
        let entries = match &self.chooser {
            Some(chooser) => chooser.filter_entries(&self.project.cwd, entries),
            None => entries,
        };
        self.set_entries(entries);
    }

    fn set_entries(&mut self, entries: Vec<Entry>) {
        let old = self.tree.entries.get(self.tree.cursor);
        let cursor = old
            .and_then(|old| entries.iter().position(|entry| entry.path == old.path))
            .unwrap_or(self.tree.cursor.min(entries.len().saturating_sub(1)));
        let accept_dir = self
            .chooser
            .as_ref()
            .and_then(|c| c.accept_label.as_deref())
            .unwrap_or("Select this folder");
        let chooser_mode = self.chooser.is_some();
        let labels = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                if chooser_mode && entry.path == Path::new(".") {
                    return ratcn::ListItem::new(index, clean(accept_dir));
                }
                if chooser_mode && entry.path == Path::new("..") {
                    return ratcn::ListItem::new(index, "▴ ..".to_owned());
                }
                let name = if self.project.changed_only {
                    entry.path.as_os_str()
                } else {
                    entry.path.file_name().unwrap_or_default()
                };
                let icon = if entry.directory {
                    if self.project.expanded.contains(&entry.path) {
                        "▾ "
                    } else {
                        "▸ "
                    }
                } else {
                    ""
                };
                ratcn::ListItem::new(
                    index,
                    format!(
                        "{}{}{}",
                        "  ".repeat(entry.depth),
                        icon,
                        clean(&name.to_string_lossy())
                    ),
                )
            })
            .collect();
        self.tree = Tree {
            entries,
            labels,
            cursor,
            offset: self.tree.offset,
        };
        self.reveal();
    }

    fn reveal_file(&mut self, saved: Option<&Path>) {
        // A newly opened reference takes precedence over a previous selection.
        let selected = self
            .document
            .as_ref()
            .and_then(|doc| doc.selected())
            .and_then(|path| path.strip_prefix(&self.project.root).ok())
            .or(saved);
        if let Some(path) = selected {
            self.project
                .expanded
                .extend(path.ancestors().skip(1).take(64).map(Path::to_owned));
        }
        let entries = self.project.entries();
        let cursor = entries
            .iter()
            .position(|e| Some(e.path.as_path()) == selected);
        self.set_entries(entries);
        if let Some(index) = cursor {
            self.tree.cursor = index;
            self.reveal();
        }
    }

    fn reveal(&mut self) {
        let cursor = self.tree.cursor;
        self.tree.offset = self
            .tree
            .offset
            .min(cursor)
            .max((cursor + 1).saturating_sub(self.rows))
            .min(self.tree.entries.len().saturating_sub(self.rows));
    }

    fn open(&mut self, index: usize, diff: bool) {
        let Some(entry) = self.tree.entries.get(index) else {
            return;
        };
        self.tree.cursor = index;
        if entry.directory {
            if !self.project.expanded.remove(&entry.path) {
                self.project.expanded.insert(entry.path.clone());
            }
            self.rebuild();
        } else {
            let diff = self.project.git && (diff || entry.status == 'D');
            if !diff {
                self.preview = None;
                self.document = Some(super::document::Preview::new(
                    self.project.root.join(&entry.path),
                ));
                return;
            }
            let text = self.project.preview(entry, diff);
            self.preview = Some(Preview {
                diff,
                lines: text.lines().map(str::to_owned).collect(),
                offset: 0,
                horizontal: 0,
            });
        }
    }

    fn selected_directory(&self) -> PathBuf {
        if let Some(doc) = &self.document {
            return doc
                .selected()
                .and_then(Path::parent)
                .unwrap_or(&self.project.cwd)
                .to_owned();
        }
        let Some(entry) = self.tree.entries.get(self.tree.cursor) else {
            return self.project.cwd.clone();
        };
        let mut path = self.project.root.join(&entry.path);
        if !entry.directory {
            path.pop();
        }
        path
    }

    fn follow_source(&mut self) -> bool {
        let Ok(inputs) = workspace::inputs() else {
            return false;
        };
        inputs
            .into_iter()
            .find_map(automation::project_directory)
            .is_some_and(|cwd| self.change_directory(&cwd))
    }

    fn change_directory(&mut self, cwd: &Path) -> bool {
        if cwd == self.project.cwd || !cwd.is_dir() {
            return false;
        }
        let _ = workspace::set_title(&cwd.to_string_lossy());
        let mut project = Project::new(cwd);
        project.changed_only = self.project.changed_only && project.git;
        project.recent = self.project.recent;
        // A preview and the retained list both refer to entries in the old directory.
        *self = Self {
            embedded: self.embedded,
            ..Self::new(project)
        };
        true
    }

    fn refresh(&mut self, force: bool) -> bool {
        let count = self.project.count();
        let available = self.project.status_available;
        self.project.refresh();
        let entries = self.project.entries();
        let entries = match &self.chooser {
            Some(chooser) => chooser.filter_entries(&self.project.cwd, entries),
            None => entries,
        };
        if !force
            && available == self.project.status_available
            && count == self.project.count()
            && self.tree.entries == entries
        {
            return false;
        }
        self.set_entries(entries);
        true
    }

    fn filter(&mut self) {
        if self.project.git {
            self.project.changed_only = !self.project.changed_only;
            self.tree.offset = 0;
            self.tree.entries.clear();
            self.tree.cursor = 0;
            self.rebuild();
        }
    }

    fn preview_event(&mut self, event: Event) -> bool {
        let Some(view) = &mut self.preview else {
            return false;
        };
        let key = match event {
            Event::Key(key) => key.code,
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) if mouse.row == 0 => KeyCode::Esc,
                MouseEventKind::ScrollUp => {
                    view.offset = view.offset.saturating_sub(3);
                    return true;
                }
                MouseEventKind::ScrollDown => {
                    view.offset = (view.offset + 3).min(view.lines.len().saturating_sub(self.rows));
                    return true;
                }
                _ => return false,
            },
            _ => return false,
        };
        let end = view.lines.len().saturating_sub(self.rows);
        match key {
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q') => self.preview = None,
            KeyCode::Char('d' | 'r') => {
                let diff = if key == KeyCode::Char('d') {
                    !view.diff
                } else {
                    view.diff
                };
                self.open(self.tree.cursor, diff);
            }
            KeyCode::Down | KeyCode::Char('j') => view.offset = (view.offset + 1).min(end),
            KeyCode::Up | KeyCode::Char('k') => view.offset = view.offset.saturating_sub(1),
            KeyCode::PageDown => view.offset = (view.offset + self.rows).min(end),
            KeyCode::PageUp => view.offset = view.offset.saturating_sub(self.rows),
            KeyCode::Home => view.offset = 0,
            KeyCode::End => view.offset = end,
            KeyCode::Right | KeyCode::Char('l') => view.horizontal += 4,
            KeyCode::Left | KeyCode::Char('h') => {
                view.horizontal = view.horizontal.saturating_sub(4)
            }
            _ => return false,
        }
        true
    }
}

impl Component for Explorer {
    fn snapshot_config(&self) -> serde_json::Value {
        if self.chooser.is_some() {
            return serde_json::Value::Null;
        }
        let path = self
            .tree
            .entries
            .get(self.tree.cursor)
            .and_then(|e| e.path.to_str());
        serde_json::json!({
            "recent": self.project.recent,
            "changed_only": self.project.changed_only, "selected": path
        })
    }

    fn restore_config(&mut self, config: &serde_json::Value) {
        if self.chooser.is_some() {
            return;
        }
        self.project.recent = config["recent"] == true;
        self.project.changed_only = config["changed_only"] == true && self.project.git;
        self.reveal_file(config["selected"].as_str().map(Path::new));
    }

    fn ports(&self) -> Ports {
        if self.chooser.is_some() {
            return Ports::default();
        }
        automation::project_inputs()
            .input(super::FILE)
            .input(super::SCREENSHOT)
            .input(super::DIFF)
            .output(super::FILE)
            .output(DIRECTORY)
            .output(DRAG_FILE)
            .output(super::REFRESH)
    }

    fn render(&mut self, buffer: &mut Buffer) {
        if self.chooser.is_some() {
            if let Some(doc) = &mut self.document {
                doc.render(buffer);
            } else {
                self.draw_chooser(buffer);
            }
            return;
        }
        let selected = if let Some(doc) = &mut self.document {
            doc.render(buffer);
            doc.selected().map(Path::to_owned)
        } else {
            self.draw(buffer);
            self.tree
                .entries
                .get(self.tree.cursor)
                .filter(|e| !e.directory)
                .map(|e| self.project.root.join(&e.path))
        };
        if !self.embedded {
            let directory = self.selected_directory();
            if self.published_directory.as_ref() != Some(&directory)
                && DIRECTORY
                    .send(&directory.to_str().unwrap_or_default().to_owned())
                    .is_ok()
            {
                self.published_directory = Some(directory);
            }
        }
        if self.published.as_ref() != Some(&selected) {
            let path = selected.as_deref().and_then(Path::to_str);
            if super::FILE
                .send(&path.unwrap_or_default().to_owned())
                .is_ok()
            {
                self.published = Some(selected);
            }
        }
    }

    fn message(&mut self, msg: &PortMessage) -> bool {
        if automation::project_update(msg) {
            if msg.port.name == automation::ROOT.name() {
                return self.follow_source();
            }
            if let Some(doc) = &mut self.document {
                return doc.message(msg);
            }
            if let Some(view) = &mut self.preview {
                let Some(entry) = self.tree.entries.get(self.tree.cursor) else {
                    return false;
                };
                view.lines = self
                    .project
                    .preview(entry, view.diff)
                    .lines()
                    .map(str::to_owned)
                    .collect();
                view.offset = view.offset.min(view.lines.len().saturating_sub(self.rows));
                return true;
            }
            return self.refresh(msg.port.name == super::REFRESH.name());
        }
        self.preview = None;
        let doc = self.document.get_or_insert_with(Default::default);
        doc.message(msg);
        if doc.empty() {
            self.document = None;
        }
        true
    }

    fn disconnected(&mut self, id: &str) -> bool {
        if let Some(doc) = &mut self.document {
            doc.disconnected(id);
            if doc.empty() {
                self.document = None;
            }
            return true;
        }
        false
    }

    fn event(&mut self, mut event: Event) -> bool {
        if self.chooser.is_some() {
            if let Some(doc) = &mut self.document {
                return match event {
                    Event::Key(KeyEvent {
                        code: KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q'),
                        ..
                    })
                    | Event::Mouse(MouseEvent {
                        kind: MouseEventKind::Down(MouseButton::Left),
                        row: 0,
                        ..
                    }) => {
                        self.document = None;
                        true
                    }
                    _ => doc.event(event),
                };
            }
            return self.chooser_event(event);
        }
        if let Event::Mouse(mouse) = &event
            && mouse.kind == MouseEventKind::Down(MouseButton::Left)
        {
            let path = if self.document.is_none()
                && self.preview.is_none()
                && (1..=self.rows).contains(&usize::from(mouse.row))
            {
                let index = self.tree.offset + usize::from(mouse.row) - 1;
                self.tree
                    .entries
                    .get(index)
                    .filter(|e| !e.directory)
                    .map(|e| self.project.root.join(&e.path))
            } else {
                None
            };
            let _ = DRAG_FILE.send(&serde_json::json!({"row":mouse.row,"path":path}));
        }
        if let Event::Key(key) = &event
            && !self.embedded
            && terminal_key(key)
        {
            let directory = self.selected_directory();
            let result = directory
                .to_str()
                .ok_or_else(|| std::io::Error::other("Directory name is not valid UTF-8"))
                .and_then(|cwd| workspace::call("pane.spawn", &serde_json::json!({"cwd": cwd})));
            if let Err(error) = result {
                automation::status("Explorer", "error", &error.to_string());
            }
            return false;
        }
        if super::output::shortcut(&event, &["file"]) {
            return true;
        }
        if matches!(
            event,
            Event::FocusGained
                | Event::Key(KeyEvent {
                    code: KeyCode::Char('r'),
                    ..
                })
        ) && self.follow_source()
        {
            return true;
        }
        if let Some(doc) = &mut self.document {
            match event {
                Event::Key(KeyEvent {
                    code: KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q'),
                    ..
                })
                | Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    row: 0,
                    ..
                }) => {
                    self.document = None;
                    return true;
                }
                Event::Key(KeyEvent {
                    code: KeyCode::Char('d'),
                    ..
                }) if self.project.git => {
                    let Some(index) = self.tree.entries.iter().position(|e| {
                        doc.selected() == Some(self.project.root.join(&e.path).as_path())
                    }) else {
                        return false;
                    };
                    self.document = None;
                    self.open(index, true);
                    return true;
                }
                _ => return doc.event(event),
            }
        }
        if self.preview.is_some() {
            return self.preview_event(event);
        }
        match &mut event {
            Event::Key(key) => match key.code {
                KeyCode::Char('p') => {
                    self.open(self.tree.cursor, false);
                    return true;
                }
                KeyCode::Char('s') => {
                    self.project.recent = !self.project.recent;
                    self.rebuild();
                    return true;
                }
                KeyCode::Char('C') => {
                    self.filter();
                    return true;
                }
                KeyCode::Char('r') => {
                    let _ = super::REFRESH.send(&());
                    return self.refresh(true);
                }
                KeyCode::Char('d') => {
                    self.open(self.tree.cursor, true);
                    return true;
                }
                KeyCode::Char('j') => key.code = KeyCode::Down,
                KeyCode::Char('k') => key.code = KeyCode::Up,
                KeyCode::Right | KeyCode::Char('l') => key.code = KeyCode::Enter,
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Backspace => {
                    let Some(entry) = self.tree.entries.get(self.tree.cursor) else {
                        return false;
                    };
                    if !self.project.expanded.remove(&entry.path)
                        && let Some(parent) = entry.path.parent()
                        && let Some(i) = self.tree.entries.iter().position(|e| e.path == parent)
                    {
                        self.tree.cursor = i;
                    }
                    self.rebuild();
                    return true;
                }
                _ => {}
            },
            Event::Mouse(mouse)
                if mouse.row == 0 && mouse.kind == MouseEventKind::Down(MouseButton::Left) =>
            {
                self.filter();
                return true;
            }
            Event::Resize(..) => return true,
            _ => {}
        }
        if self.tree.entries.is_empty() {
            return false;
        }
        match self.list.handle_event(event, &self.tree) {
            EventResult::Emit(Message::Move(cursor, offset)) => {
                self.tree.cursor = cursor;
                self.tree.offset = offset;
            }
            EventResult::Emit(Message::Open(index)) => self.open(index, self.project.changed_only),
            EventResult::Emit(Message::Scroll(offset)) => self.tree.offset = offset,
            _ => return false,
        }
        true
    }

    fn tick(&mut self) -> bool {
        if self.chooser.is_some() {
            return if let Some(doc) = &mut self.document {
                doc.tick()
            } else {
                self.refresh(false)
            };
        }
        self.follow_source()
            || if let Some(doc) = &mut self.document {
                doc.tick()
            } else {
                self.preview.is_none() && self.refresh(false)
            }
    }
}

#[cfg(test)]
mod tests;
