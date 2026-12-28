//! Portal FileChooser state, filter matching, and input handling for Explorer.
use super::{BLUE, Explorer, GOLD, GREEN, MUTED, Message, PANEL, SELECTED, TEXT, clean, project};
use crate::portals::{ChooserKind, FileChooserRequest, FileChooserResponse, FileFilter};
use globset::GlobBuilder;
use ratspace_component::prelude::*;
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Selected(FileChooserResponse),
    Cancelled,
}

pub(super) struct Chooser {
    pub kind: ChooserKind,
    pub title: String,
    pub accept_label: Option<String>,
    pub multiple: bool,
    pub filters: Vec<FileFilter>,
    pub active_filter: Option<usize>,
    pub show_hidden: bool,
    pub marked: Vec<PathBuf>,
    pub input: String,
    pub input_cursor: usize,
    pub input_focused: bool,
    pub result_path: Option<PathBuf>,
    pub outcome: Option<Outcome>,
}

impl Chooser {
    pub(super) fn new(request: FileChooserRequest, result_path: Option<PathBuf>) -> Self {
        let input = request.current_name.unwrap_or_default();
        let show_hidden = input.starts_with('.');
        let input_cursor = input.chars().count();
        let input_focused = request.kind == ChooserKind::Save;
        let active_filter = request
            .current_filter
            .filter(|&i| i < request.filters.len());
        Self {
            kind: request.kind,
            title: request.title,
            accept_label: request.accept_label,
            multiple: request.multiple,
            filters: request.filters,
            active_filter,
            show_hidden,
            marked: Vec::new(),
            input,
            input_cursor,
            input_focused,
            result_path,
            outcome: None,
        }
    }

    pub(super) fn is_directory_mode(&self) -> bool {
        matches!(
            self.kind,
            ChooserKind::OpenDirectory | ChooserKind::SaveFiles
        )
    }

    pub(super) fn active_filter(&self) -> Option<&FileFilter> {
        self.active_filter.and_then(|i| self.filters.get(i))
    }

    pub(super) fn cycle_filter(&mut self) {
        if self.filters.is_empty() {
            return;
        }
        self.active_filter = match self.active_filter {
            Some(i) if i + 1 < self.filters.len() => Some(i + 1),
            Some(_) => None,
            None => Some(0),
        };
    }

    pub(super) fn filter_entries(
        &self,
        cwd: &Path,
        raw: Vec<project::Entry>,
    ) -> Vec<project::Entry> {
        let mut out = Vec::with_capacity(raw.len() + 2);
        if self.is_directory_mode() {
            out.push(project::Entry {
                path: PathBuf::from("."),
                directory: true,
                depth: 0,
                status: '✓',
                modified: None,
            });
        }
        if cwd.parent().is_some() {
            out.push(project::Entry {
                path: PathBuf::from(".."),
                directory: true,
                depth: 0,
                status: ' ',
                modified: None,
            });
        }
        let filter = self.active_filter();
        for mut entry in raw {
            let name = entry
                .path
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            if !self.show_hidden && name.starts_with('.') {
                continue;
            }
            if self.is_directory_mode() && !entry.directory {
                continue;
            }
            if !entry.directory
                && let Some(filter) = filter
                && !matches_filter(&name, filter)
            {
                continue;
            }
            let abs = cwd.join(&entry.path);
            entry.status = if self.marked.contains(&abs) {
                '✓'
            } else {
                ' '
            };
            out.push(entry);
        }
        out
    }

    fn finish(&mut self, outcome: Outcome) {
        if let Some(path) = &self.result_path {
            if let Outcome::Selected(response) = &outcome
                && let Ok(mut file) = File::create(path)
            {
                let _ = serde_json::to_writer(&mut file, response);
                let _ = file.flush();
            }
            std::process::exit(0);
        }
        self.outcome = Some(outcome);
    }

    fn confirm(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let filter = self.active_filter;
        self.finish(Outcome::Selected(FileChooserResponse { paths, filter }));
    }

    fn cancel(&mut self) {
        self.finish(Outcome::Cancelled);
    }

    fn toggle_mark(&mut self, path: PathBuf) {
        if let Some(idx) = self.marked.iter().position(|p| p == &path) {
            self.marked.remove(idx);
        } else {
            self.marked.push(path);
        }
    }

    fn insert_char(&mut self, ch: char) {
        let byte = char_byte_idx(&self.input, self.input_cursor);
        self.input.insert(byte, ch);
        self.input_cursor += 1;
    }

    fn backspace(&mut self) {
        if self.input_cursor == 0 {
            return;
        }
        let end = char_byte_idx(&self.input, self.input_cursor);
        self.input_cursor -= 1;
        let start = char_byte_idx(&self.input, self.input_cursor);
        self.input.replace_range(start..end, "");
    }

    fn delete(&mut self) {
        let len = self.input.chars().count();
        if self.input_cursor >= len {
            return;
        }
        let start = char_byte_idx(&self.input, self.input_cursor);
        let end = char_byte_idx(&self.input, self.input_cursor + 1);
        self.input.replace_range(start..end, "");
    }
}

fn char_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte, _)| byte)
}

fn resolve_save_path(cwd: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.ends_with('/') {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = dirs::home_dir()?;
        return Some(home.join(rest));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        Some(path.to_owned())
    } else {
        Some(cwd.join(path))
    }
}

pub(super) fn matches_filter(name: &str, filter: &FileFilter) -> bool {
    if filter.rules.is_empty() {
        return true;
    }
    filter.rules.iter().any(|(kind, pattern)| match *kind {
        0 => GlobBuilder::new(pattern)
            .literal_separator(false)
            .build()
            .is_ok_and(|g| g.compile_matcher().is_match(name)),
        1 => mime_matches(name, pattern),
        _ => true,
    })
}

fn mime_matches(name: &str, mime: &str) -> bool {
    if mime == "*/*" || mime == "application/octet-stream" {
        return true;
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let Some(ext) = ext.as_deref() else {
        return false;
    };
    let Some(candidates) = mime_extensions(mime) else {
        // Never hide files for unrecognized MIME types.
        return true;
    };
    candidates.contains(&ext)
}

fn mime_extensions(mime: &str) -> Option<&'static [&'static str]> {
    match mime {
        "image/*" => Some(&[
            "png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "ico", "tif", "tiff", "avif",
        ]),
        "image/png" => Some(&["png"]),
        "image/jpeg" => Some(&["jpg", "jpeg"]),
        "image/webp" => Some(&["webp"]),
        "image/gif" => Some(&["gif"]),
        "image/bmp" => Some(&["bmp"]),
        "image/svg+xml" => Some(&["svg"]),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some(&["ico"]),
        "text/*" => Some(&[
            "txt", "md", "rs", "toml", "json", "yaml", "yml", "xml", "html", "htm", "css", "js",
            "ts", "py", "sh", "c", "h", "cpp", "hpp", "go", "java", "csv", "log", "ini", "conf",
            "cfg", "nix", "lua", "sql",
        ]),
        "text/plain" => Some(&["txt", "log", "conf", "cfg", "ini"]),
        "text/markdown" => Some(&["md", "markdown"]),
        "text/html" => Some(&["html", "htm"]),
        "text/css" => Some(&["css"]),
        "text/csv" => Some(&["csv"]),
        "application/json" => Some(&["json"]),
        "application/pdf" => Some(&["pdf"]),
        "application/xml" | "text/xml" => Some(&["xml"]),
        "application/zip" => Some(&["zip"]),
        "application/gzip" => Some(&["gz", "tgz"]),
        "application/x-tar" => Some(&["tar"]),
        "audio/*" => Some(&["mp3", "wav", "flac", "ogg", "opus", "m4a", "aac"]),
        "video/*" => Some(&["mp4", "mkv", "webm", "mov", "avi"]),
        _ => None,
    }
}

fn shorten_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return if rel.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", rel.to_string_lossy())
        };
    }
    path.to_string_lossy().into_owned()
}

impl Explorer {
    pub(super) fn enter_chooser_dir(&mut self, dir: &Path) -> bool {
        if !dir.is_dir() {
            return false;
        }
        let recent = self.project.recent;
        let mut project = project::Project::browse(dir);
        project.recent = recent;
        self.project = project;
        self.tree.offset = 0;
        self.tree.cursor = 0;
        self.rebuild();
        true
    }

    pub(super) fn chooser_open(&mut self, index: usize) {
        let Some(entry) = self.tree.entries.get(index).cloned() else {
            return;
        };
        self.tree.cursor = index;
        if entry.path == Path::new(".") {
            let cwd = self.project.cwd.clone();
            if let Some(chooser) = &mut self.chooser {
                let paths = if chooser.multiple && !chooser.marked.is_empty() {
                    chooser.marked.clone()
                } else {
                    vec![cwd]
                };
                chooser.confirm(paths);
            }
            return;
        }
        if entry.path == Path::new("..") {
            if let Some(parent) = self.project.cwd.parent().map(Path::to_owned) {
                self.enter_chooser_dir(&parent);
            }
            return;
        }
        let full = self.project.cwd.join(&entry.path);
        if entry.directory {
            self.enter_chooser_dir(&full);
            return;
        }
        let Some(chooser) = &mut self.chooser else {
            return;
        };
        match chooser.kind {
            ChooserKind::Open => {
                let paths = if chooser.multiple && !chooser.marked.is_empty() {
                    chooser.marked.clone()
                } else {
                    vec![full]
                };
                chooser.confirm(paths);
            }
            ChooserKind::Save => {
                if let Some(name) = entry.path.file_name().and_then(|n| n.to_str()) {
                    chooser.input = name.to_owned();
                    chooser.input_cursor = chooser.input.chars().count();
                    chooser.input_focused = true;
                }
            }
            ChooserKind::OpenDirectory | ChooserKind::SaveFiles => {}
        }
    }

    pub(super) fn chooser_event(&mut self, mut event: Event) -> bool {
        let Some(chooser) = &mut self.chooser else {
            return false;
        };
        let is_save = chooser.kind == ChooserKind::Save;

        if let Event::Mouse(mouse) = event
            && mouse.kind == MouseEventKind::Down(MouseButton::Left)
        {
            if mouse.row == 0 {
                if let Some(parent) = self.project.cwd.parent().map(Path::to_owned) {
                    return self.enter_chooser_dir(&parent);
                }
                return false;
            }
            if is_save && usize::from(mouse.row) == self.rows + 1 {
                if let Some(chooser) = &mut self.chooser {
                    chooser.input_focused = true;
                }
                return true;
            }
            if is_save
                && mouse.row >= 1
                && usize::from(mouse.row) <= self.rows
                && let Some(chooser) = &mut self.chooser
            {
                chooser.input_focused = false;
            }
        }

        if let Event::Key(key) = event {
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                if let Some(chooser) = &mut self.chooser {
                    chooser.cancel();
                }
                return true;
            }

            if self.chooser.as_ref().is_some_and(|c| c.input_focused) {
                let cwd = self.project.cwd.clone();
                let chooser = self.chooser.as_mut().unwrap();
                match key.code {
                    KeyCode::Esc => chooser.cancel(),
                    KeyCode::Enter => {
                        if let Some(path) = resolve_save_path(&cwd, &chooser.input) {
                            chooser.confirm(vec![path]);
                        }
                    }
                    KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                        chooser.input_focused = false;
                    }
                    KeyCode::Backspace => chooser.backspace(),
                    KeyCode::Delete => chooser.delete(),
                    KeyCode::Left => {
                        chooser.input_cursor = chooser.input_cursor.saturating_sub(1);
                    }
                    KeyCode::Right => {
                        chooser.input_cursor =
                            (chooser.input_cursor + 1).min(chooser.input.chars().count());
                    }
                    KeyCode::Home => chooser.input_cursor = 0,
                    KeyCode::End => chooser.input_cursor = chooser.input.chars().count(),
                    KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        chooser.input_cursor = 0;
                    }
                    KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        chooser.input_cursor = chooser.input.chars().count();
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        chooser.input.clear();
                        chooser.input_cursor = 0;
                    }
                    KeyCode::Char(ch)
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        chooser.insert_char(ch);
                    }
                    _ => return false,
                }
                return true;
            }

            match key.code {
                KeyCode::Esc => {
                    self.chooser.as_mut().unwrap().cancel();
                    return true;
                }
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('i') if is_save => {
                    self.chooser.as_mut().unwrap().input_focused = true;
                    return true;
                }
                KeyCode::Enter if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    let cwd = self.project.cwd.clone();
                    let chooser = self.chooser.as_mut().unwrap();
                    match chooser.kind {
                        ChooserKind::Save => {
                            if let Some(path) = resolve_save_path(&cwd, &chooser.input) {
                                chooser.confirm(vec![path]);
                            }
                        }
                        ChooserKind::Open => {
                            if !chooser.marked.is_empty() {
                                let paths = chooser.marked.clone();
                                chooser.confirm(paths);
                            }
                        }
                        ChooserKind::OpenDirectory | ChooserKind::SaveFiles => {
                            let paths = if chooser.multiple && !chooser.marked.is_empty() {
                                chooser.marked.clone()
                            } else {
                                vec![cwd]
                            };
                            chooser.confirm(paths);
                        }
                    }
                    return true;
                }
                KeyCode::Char(' ') => {
                    let cwd = self.project.cwd.clone();
                    let entry = self.tree.entries.get(self.tree.cursor).cloned();
                    let chooser = self.chooser.as_mut().unwrap();
                    if chooser.kind == ChooserKind::Open && chooser.multiple {
                        if let Some(entry) = entry
                            && !entry.directory
                        {
                            chooser.toggle_mark(cwd.join(&entry.path));
                            self.rebuild();
                            return true;
                        }
                    } else if chooser.is_directory_mode() {
                        if chooser.multiple
                            && let Some(entry) = entry
                            && entry.directory
                            && entry.path != Path::new(".")
                            && entry.path != Path::new("..")
                        {
                            chooser.toggle_mark(cwd.join(&entry.path));
                            self.rebuild();
                            return true;
                        }
                        chooser.confirm(vec![cwd]);
                        return true;
                    }
                    return false;
                }
                KeyCode::Char('p') if !self.chooser.as_ref().unwrap().is_directory_mode() => {
                    if let Some(entry) = self.tree.entries.get(self.tree.cursor)
                        && !entry.directory
                    {
                        self.document = Some(super::super::document::Preview::new(
                            self.project.cwd.join(&entry.path),
                        ));
                        return true;
                    }
                    return false;
                }
                KeyCode::Char('f') => {
                    let chooser = self.chooser.as_mut().unwrap();
                    if !chooser.filters.is_empty() {
                        chooser.cycle_filter();
                        self.rebuild();
                        return true;
                    }
                    return false;
                }
                KeyCode::Char('.') | KeyCode::Char('h')
                    if key.code == KeyCode::Char('.')
                        || key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    let chooser = self.chooser.as_mut().unwrap();
                    chooser.show_hidden = !chooser.show_hidden;
                    self.rebuild();
                    return true;
                }
                KeyCode::Char('s') => {
                    self.project.recent = !self.project.recent;
                    self.rebuild();
                    return true;
                }
                KeyCode::Char('~') => {
                    if let Some(home) = dirs::home_dir() {
                        return self.enter_chooser_dir(&home);
                    }
                    return false;
                }
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Backspace => {
                    if let Some(parent) = self.project.cwd.parent().map(Path::to_owned) {
                        return self.enter_chooser_dir(&parent);
                    }
                    return false;
                }
                KeyCode::Right | KeyCode::Char('l') => {
                    if let Some(entry) = self.tree.entries.get(self.tree.cursor)
                        && entry.directory
                        && entry.path != Path::new(".")
                    {
                        self.chooser_open(self.tree.cursor);
                        return true;
                    }
                    return false;
                }
                KeyCode::Enter => {
                    self.chooser_open(self.tree.cursor);
                    return true;
                }
                KeyCode::Char('j') => {
                    event = Event::Key(KeyEvent::new(KeyCode::Down, key.modifiers))
                }
                KeyCode::Char('k') => event = Event::Key(KeyEvent::new(KeyCode::Up, key.modifiers)),
                _ => {}
            }
        }

        if matches!(event, Event::Resize(..)) {
            return true;
        }
        if self.tree.entries.is_empty() {
            return false;
        }
        match self.list.handle_event(event, &self.tree) {
            EventResult::Emit(Message::Move(cursor, offset)) => {
                self.tree.cursor = cursor;
                self.tree.offset = offset;
            }
            EventResult::Emit(Message::Open(index)) => self.chooser_open(index),
            EventResult::Emit(Message::Scroll(offset)) => self.tree.offset = offset,
            _ => return false,
        }
        true
    }

    pub(super) fn draw_chooser(&mut self, buffer: &mut Buffer) {
        let area = buffer.area;
        buffer.set_style(area, Style::new().bg(PANEL).fg(TEXT));
        let Some(chooser) = &self.chooser else {
            return;
        };
        let is_save = chooser.kind == ChooserKind::Save;
        let reserved_bottom = if is_save { 2 } else { 1 };
        let header = Rect::new(0, 0, area.width, 1);
        let content = Rect::new(
            0,
            1,
            area.width,
            area.height.saturating_sub(1 + reserved_bottom),
        );
        let input_row = is_save.then(|| Rect::new(0, area.height.saturating_sub(2), area.width, 1));
        let footer = Rect::new(0, area.height.saturating_sub(1), area.width, 1);

        if self.rows != usize::from(content.height).max(1) {
            self.rows = usize::from(content.height).max(1);
            self.reveal();
        }

        let chooser = self.chooser.as_ref().unwrap();
        let mut header_spans = vec![
            " ✦ ".fg(GOLD).bold(),
            clean(&chooser.title).fg(TEXT).bold(),
            "  ".into(),
            clean(&shorten_path(&self.project.cwd)).fg(BLUE),
        ];
        if let Some(filter) = chooser.active_filter() {
            header_spans.push(format!("  [{}]", clean(&filter.name)).fg(GREEN));
        } else if !chooser.filters.is_empty() {
            header_spans.push("  [All files]".fg(MUTED));
        }
        Line::from(header_spans).render(header, buffer);

        if content.height > 0 {
            self.draw_tree_area(buffer, content);
        }

        let chooser = self.chooser.as_ref().unwrap();
        if let Some(row) = input_row
            && area.height > 2
        {
            let bg = if chooser.input_focused {
                SELECTED
            } else {
                PANEL
            };
            buffer.set_style(row, Style::new().bg(bg).fg(TEXT));
            let label = " Name: ";
            let (x, _) = buffer.set_stringn(
                row.x,
                row.y,
                label,
                usize::from(row.width),
                Style::new()
                    .bg(bg)
                    .fg(if chooser.input_focused { GOLD } else { MUTED }),
            );
            if x < row.right() {
                let avail = usize::from(row.right() - x);
                let text = clean(&chooser.input);
                let chars: Vec<char> = text.chars().collect();
                let cursor = chooser.input_cursor.min(chars.len());
                let window_start = cursor.saturating_sub(avail.saturating_sub(2));
                let visible: String = chars[window_start..].iter().take(avail).collect();
                buffer.set_stringn(x, row.y, &visible, avail, Style::new().bg(bg).fg(TEXT));
                if chooser.input_focused {
                    let cursor_x = x + (cursor - window_start) as u16;
                    if cursor_x < row.right() {
                        buffer[(cursor_x, row.y)].set_style(Style::new().bg(GOLD).fg(PANEL));
                    }
                }
            }
        }

        if area.height > 1 {
            let accept = chooser
                .accept_label
                .as_deref()
                .unwrap_or(match chooser.kind {
                    ChooserKind::Open => "open",
                    ChooserKind::OpenDirectory => "select",
                    ChooserKind::Save => "save",
                    ChooserKind::SaveFiles => "save here",
                });
            let hint = match chooser.kind {
                ChooserKind::Save if chooser.input_focused => {
                    format!(" ↵ {accept}   tab tree   esc cancel")
                }
                ChooserKind::Save => {
                    format!(" ↵ enter/fill   tab name   ctrl+↵ {accept}   ⌫ up   esc cancel")
                }
                ChooserKind::Open if chooser.multiple => {
                    let count = chooser.marked.len();
                    if count > 0 {
                        format!(
                            " space mark   ↵ {accept} ({count})   ⌫ up   p preview   esc cancel"
                        )
                    } else {
                        format!(" space mark   ↵ {accept}   ⌫ up   p preview   esc cancel")
                    }
                }
                ChooserKind::Open => {
                    let filter_hint = if chooser.filters.is_empty() {
                        ""
                    } else {
                        "   f filter"
                    };
                    format!(" ↵ {accept}   ⌫ up   p preview{filter_hint}   . hidden   esc cancel")
                }
                ChooserKind::OpenDirectory | ChooserKind::SaveFiles => {
                    format!(" ↵ {accept}/enter   ⌫ up   . hidden   esc cancel")
                }
            };
            Line::from(hint).fg(MUTED).render(footer, buffer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn press(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn glob_and_mime_filters_match_files_cleanly() {
        let images = FileFilter {
            name: "Images".into(),
            rules: vec![(0, "*.png".into()), (1, "image/jpeg".into())],
        };
        assert!(matches_filter("photo.png", &images));
        assert!(matches_filter("photo.JPG", &images));
        assert!(!matches_filter("notes.txt", &images));

        let unknown = FileFilter {
            name: "Custom".into(),
            rules: vec![(1, "application/x-unknown-vendor".into())],
        };
        assert!(matches_filter("anything.bin", &unknown));
    }

    #[test]
    fn chooser_supports_open_multiple_filters_directory_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("a.png"), "img").unwrap();
        fs::write(root.join("b.txt"), "txt").unwrap();
        fs::write(root.join(".secret"), "hid").unwrap();
        fs::write(root.join("sub/c.png"), "subimg").unwrap();

        // OpenFile with glob filter & multiple selection.
        let req = FileChooserRequest {
            kind: ChooserKind::Open,
            title: "Open Image".into(),
            accept_label: None,
            multiple: true,
            current_folder: Some(root.to_owned()),
            current_name: None,
            save_files: vec![],
            filters: vec![FileFilter {
                name: "PNG".into(),
                rules: vec![(0, "*.png".into())],
            }],
            current_filter: Some(0),
        };
        let mut app = Explorer::new_chooser(req, None);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 14));
        app.render(&mut buf);
        // Should contain "..", "sub", "a.png" (not "b.txt" or ".secret").
        let names: Vec<_> = app
            .tree
            .entries
            .iter()
            .map(|e| e.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["..", "sub", "a.png"]);

        // Mark a.png, toggle filter off -> b.txt appears, mark b.txt, press Enter -> both returned.
        app.tree.cursor = 2;
        assert!(app.event(press(KeyCode::Char(' '))));
        assert!(app.event(press(KeyCode::Char('f'))));
        assert!(
            app.tree
                .entries
                .iter()
                .any(|e| e.path == Path::new("b.txt"))
        );
        let b_idx = app
            .tree
            .entries
            .iter()
            .position(|e| e.path == Path::new("b.txt"))
            .unwrap();
        app.tree.cursor = b_idx;
        assert!(app.event(press(KeyCode::Char(' '))));
        assert!(app.event(press(KeyCode::Enter)));
        assert_eq!(
            app.chooser.as_ref().unwrap().outcome,
            Some(Outcome::Selected(FileChooserResponse {
                paths: vec![root.join("a.png"), root.join("b.txt")],
                filter: None,
            }))
        );

        // SaveFile starts focused on filename input; typing + Enter confirms <cwd>/<name>.
        let save_req = FileChooserRequest {
            kind: ChooserKind::Save,
            title: "Save".into(),
            accept_label: None,
            multiple: false,
            current_folder: Some(root.to_owned()),
            current_name: Some("draft.txt".into()),
            save_files: vec![],
            filters: vec![],
            current_filter: None,
        };
        let mut save_app = Explorer::new_chooser(save_req, None);
        save_app.render(&mut buf);
        assert!(save_app.event(press(KeyCode::Enter)));
        assert_eq!(
            save_app.chooser.as_ref().unwrap().outcome,
            Some(Outcome::Selected(FileChooserResponse {
                paths: vec![root.join("draft.txt")],
                filter: None,
            }))
        );

        // OpenDirectory selects current dir on row 0 (".").
        let dir_req = FileChooserRequest {
            kind: ChooserKind::OpenDirectory,
            title: "Folder".into(),
            accept_label: None,
            multiple: false,
            current_folder: Some(root.to_owned()),
            current_name: None,
            save_files: vec![],
            filters: vec![],
            current_filter: None,
        };
        let mut dir_app = Explorer::new_chooser(dir_req, None);
        dir_app.render(&mut buf);
        assert_eq!(dir_app.tree.entries[0].path, Path::new("."));
        assert!(dir_app.event(press(KeyCode::Enter)));
        assert_eq!(
            dir_app.chooser.as_ref().unwrap().outcome,
            Some(Outcome::Selected(FileChooserResponse {
                paths: vec![root.to_owned()],
                filter: None,
            }))
        );
    }
}
