//! A temporary pane replaced in place by the selected component.
use super::monitor::{BLUE, MUTED, PANEL, SELECTED, TEXT};
use ratspace_component::prelude::*;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Entry {
    name: String,
    description: String,
}

#[derive(Default)]
struct Picker {
    entries: Vec<Entry>,
    query: Option<String>,
    selected: usize,
    offset: usize,
    rows: Vec<Rect>,
    pressed: Option<(usize, bool)>,
    error: Option<String>,
    link: Option<bool>,
    link_button: Rect,
    widget: Option<String>,
}

pub(super) fn run() -> anyhow::Result<()> {
    let mut entries: Vec<Entry> =
        serde_json::from_value(workspace::call("component.list", &json!({}))?)?;
    // Ports remains a direct launch shortcut into the Processes pane.
    entries.retain(|entry| !matches!(entry.name.as_str(), "picker" | "ports"));
    let inputs = workspace::inputs().unwrap_or_default();
    let widget = inputs.first().and_then(|i| i.id.strip_prefix("spacebar:"));
    if let Some(name) = widget {
        // Only offer tools with a widget input. Avoid feeding an inbox its own summary.
        entries.retain(|entry| match entry.name.as_str() {
            "notifications" => name.split('.').next() != Some("notifications"),
            "runner" | "prompt-builder" | "voice" | "explorer" | "diff" | "worktrees"
            | "processes" | "window-capture" => true,
            _ => false,
        });
    }
    let suggested = inputs.first().map(suggestions).unwrap_or_default();
    let mut has_recent = false;
    entries.sort_by_cached_key(|e| {
        let used = recent(&e.name).and_then(|path| path.metadata().ok()?.modified().ok());
        has_recent |= used.is_some();
        std::cmp::Reverse(used)
    });
    rank(&mut entries, has_recent, suggested);
    ratspace_component::run(Picker {
        entries,
        link: (widget.is_none() && !inputs.is_empty()).then_some(true),
        widget: widget.map(str::to_owned),
        ..Default::default()
    })?;
    Ok(())
}

fn suggestions(input: &workspace::Input) -> &'static [&'static str] {
    if input.id.starts_with("spacebar:") {
        return &["runner", "notifications", "prompt-builder"];
    }
    if input.app.is_some() || input.remote.as_ref().is_some_and(|r| r.graphical) {
        return &["window-capture", "notifications", "processes"];
    }
    match input.component.as_deref() {
        Some("voice") => &["prompt-builder"],
        Some("prompt-builder") => &["voice"],
        Some("notifications") => &["runner"],
        Some("watcher") => &["runner", "notifications"],
        Some("runner") => &["prompt-builder", "notifications", "diff"],
        Some("window-capture" | "diff") => &["prompt-builder", "notifications"],
        Some("explorer" | "worktrees") => &["diff", "watcher", "prompt-builder"],
        Some("remotes") => &["sessions"],
        Some(_) => &[],
        None => {
            let title = input.title.to_ascii_lowercase();
            if ["claude", "codex", "gemini", "opencode"]
                .iter()
                .any(|name| title.contains(name))
            {
                &["costs", "notifications", "diff", "prompt-builder"]
            } else {
                &["explorer", "processes", "watcher", "runner"]
            }
        }
    }
}

// Stable sort preserves recency within each group. Never reorder under the cursor.
fn rank(entries: &mut [Entry], has_recent: bool, suggested: &[&str]) {
    let keep = usize::from(has_recent && !entries.is_empty());
    entries[keep..].sort_by_key(|e| {
        suggested
            .iter()
            .position(|name| *name == e.name)
            .unwrap_or(usize::MAX)
    });
}

#[test]
fn most_recent_precedes_suggestions() {
    let mut entries = ["costs", "diff", "runner", "explorer"].map(|s| Entry {
        name: s.into(),
        description: String::new(),
    });
    rank(&mut entries, true, &["runner", "costs"]);
    assert_eq!(
        entries.map(|e| e.name),
        ["costs", "runner", "diff", "explorer"]
    );
}

fn recent(name: &str) -> Option<std::path::PathBuf> {
    // Component names can include paths. Never use them as a relative path.
    Some(
        dirs::state_dir()?
            .join("ratspace/recent")
            .join(format!("component-{}", name.replace('/', "%2F"))),
    )
}

pub(crate) fn remember(name: &str) {
    if name == "picker"
        || (!super::Builtin::recognizes(name) && crate::config::registered_id(name).is_none())
    {
        return;
    }
    if let Some(path) = recent(name)
        && let Some(dir) = path.parent()
        && std::fs::create_dir_all(dir).is_ok()
        && let Ok(file) = tempfile::NamedTempFile::new_in(dir)
    {
        let _ = file.persist(path);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MouseOutcome {
    Ignore,
    Redraw,
    Choose(bool),
}

impl Picker {
    fn handle_mouse(&mut self, mouse: MouseEvent, last: usize) -> MouseOutcome {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.error = None;
                let point = (mouse.column, mouse.row).into();
                if self.link_button.contains(point)
                    && let Some(link) = &mut self.link
                {
                    self.pressed = None;
                    *link = !*link;
                    return MouseOutcome::Redraw;
                }
                let Some(index) = self.choice_at(point) else {
                    self.pressed = None;
                    return MouseOutcome::Ignore;
                };
                let popup = mouse.modifiers.contains(KeyModifiers::SHIFT);
                if self.selected == index || popup {
                    self.selected = index;
                    // Launch on release so the compositor clears its button grab first.
                    self.pressed = Some((index, popup));
                } else {
                    self.selected = index;
                    self.pressed = None;
                }
                MouseOutcome::Redraw
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let Some((index, popup)) = self.pressed.take() else {
                    return MouseOutcome::Ignore;
                };
                if self.choice_at((mouse.column, mouse.row).into()) == Some(index)
                    && self.selected == index
                {
                    self.error = None;
                    MouseOutcome::Choose(popup)
                } else {
                    MouseOutcome::Ignore
                }
            }
            MouseEventKind::ScrollUp => {
                self.error = None;
                self.pressed = None;
                self.selected = self.selected.saturating_sub(1);
                MouseOutcome::Redraw
            }
            MouseEventKind::ScrollDown => {
                self.error = None;
                self.pressed = None;
                self.selected = (self.selected + 1).min(last);
                MouseOutcome::Redraw
            }
            _ => MouseOutcome::Ignore,
        }
    }

    fn choices(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| {
            self.query.as_ref().is_none_or(|query| {
                e.name.contains(query) || e.description.to_lowercase().contains(query)
            })
        })
    }

    fn choice_at(&self, point: Position) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| row.contains(point))
            .map(|index| self.offset + index)
    }

    fn cancel_search(&mut self) {
        // Keep the highlighted result selected in the unfiltered list.
        let selected = self
            .choices()
            .nth(self.selected)
            .and_then(|entry| self.entries.iter().position(|e| e.name == entry.name));
        self.query = None;
        self.selected = selected.unwrap_or(0);
    }

    fn choose(&mut self, popup: bool) {
        let Some(entry) = self.choices().nth(self.selected) else {
            return;
        };
        let scope = if matches!(entry.name.as_str(), "notifications" | "snapshots") {
            Scope::Workspace
        } else {
            Scope::current()
        };
        self.error = workspace::call(
            "component.open",
            &json!({
                "id": std::env::var("RATSPACE_PANE").ok(),
                "component": entry.name, "scope": scope, "popup": popup,
                "standalone": self.link == Some(false),
            }),
        )
        .err()
        .map(|e| e.to_string());
    }
}

impl Component for Picker {
    fn render(&mut self, buf: &mut Buffer) {
        self.rows.clear();
        self.link_button = Rect::default();
        let area = buf.area;
        if area.is_empty() {
            return;
        }
        buf.set_style(area, Style::default().bg(PANEL).fg(TEXT));
        let search = match &self.query {
            Some(query) => format!("/{query}▏").fg(BLUE),
            None => "/ Search".fg(MUTED),
        };
        let mut header = area.rows().next().unwrap();
        let source = if let Some(link) = self.link {
            let key = if self.query.is_none() && area.width >= 30 {
                "Space "
            } else {
                ""
            };
            format!("{key}[{}] Link pane", if link { "x" } else { " " })
        } else if let Some(widget) = &self.widget {
            format!("Spacebar · {widget}")
        } else {
            String::new()
        };
        let source = Line::from(source).fg(BLUE);
        if source.width() > 0 && header.width >= 20 {
            let width = source.width().min(usize::from(header.width - 9)) as u16;
            let button = Rect::new(header.right() - width, header.y, width, 1);
            if self.link.is_some() {
                self.link_button = button;
            }
            source.render(button, buf);
            header.width -= width + 1;
        }
        let mut search = Line::from(search);
        if search.width() > usize::from(header.width) {
            search = search.right_aligned();
        }
        search.render(header, buf);

        let footer = u16::from(area.height >= 5);
        let height = area.height - 1 - footer;
        if height == 0 {
            return;
        }
        if footer != 0 {
            let help = match (self.query.is_some(), area.width) {
                (true, 43..) => "Tab Next   ↵ Open   Shift+↵ Popup   Esc Back",
                (false, 41..) => "↑↓ j/k   ↵ Open   Shift+↵ Popup   Esc",
                (_, 24..) => "↵ Open   Shift+↵ Popup",
                (true, 17..) => "Tab Next   ↵ Open",
                (false, 17..) => "↑↓   Enter Open",
                _ => "↵ Open",
            };
            Line::from(self.error.as_deref().unwrap_or(help))
                .fg(MUTED)
                .render(area.rows().next_back().unwrap(), buf);
        }
        let body = Rect::new(area.x, area.y + 1, area.width, height);
        let label_width = self
            .entries
            .iter()
            .map(|e| e.name.len() as u16)
            .max()
            .unwrap_or(0);
        let column = label_width + 2;
        let mut rows = std::mem::take(&mut self.rows);
        let count = self.choices().count();
        if count == 0 {
            Line::from("No matches").fg(MUTED).render(body, buf);
            return;
        }
        let visible = usize::from(height);
        let offset = self
            .offset
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(visible))
            .min(count.saturating_sub(visible));
        for (i, (entry, row)) in self.choices().skip(offset).zip(body.rows()).enumerate() {
            let selected = i + offset == self.selected;
            if selected {
                buf.set_style(row, Style::default().bg(SELECTED));
            }
            Line::from(entry.name.as_str())
                .bold()
                .fg(if selected { BLUE } else { TEXT })
                .render(row, buf);
            if row.width > column + 4 {
                let width = usize::from(row.width - column - 1);
                let mut description = entry.description.replace(char::is_control, " ");
                if description.chars().count() > width {
                    description = description.chars().take(width - 1).collect();
                    description.push('…');
                }
                buf.set_stringn(
                    row.x + column,
                    row.y,
                    description,
                    width,
                    Style::default().fg(MUTED),
                );
            }
            rows.push(row);
        }
        super::scrollbar(buf, body, count, visible, offset);
        self.rows = rows;
        self.offset = offset;
    }

    fn event(&mut self, event: Event) -> bool {
        let last = self.choices().count().saturating_sub(1);
        match event {
            Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release => {
                self.error = None;
                self.pressed = None;
                match (key.code, &mut self.query) {
                    (KeyCode::Char(' '), None) if self.link.is_some() => {
                        if key.kind == crossterm::event::KeyEventKind::Press {
                            self.link = self.link.map(|link| !link);
                        }
                    }
                    (KeyCode::Char('c'), None) => super::collapse(),
                    (KeyCode::Char('/'), None) => self.query = Some(String::new()),
                    (KeyCode::Esc, Some(_)) => self.cancel_search(),
                    (KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left, None) => {
                        std::process::exit(0)
                    }
                    (KeyCode::Char('k'), None) | (KeyCode::BackTab | KeyCode::Up, _) => {
                        self.selected = self.selected.saturating_sub(1);
                    }
                    (KeyCode::Tab, Some(_)) if self.selected == last => self.selected = 0,
                    (KeyCode::Char('j'), None) | (KeyCode::Tab | KeyCode::Down, _) => {
                        self.selected = (self.selected + 1).min(last);
                    }
                    (KeyCode::Char('l') | KeyCode::Right, None) | (KeyCode::Enter, _) => {
                        self.choose(key.modifiers.contains(KeyModifiers::SHIFT))
                    }
                    (KeyCode::Backspace, Some(query)) => {
                        query.pop();
                        self.selected = 0;
                    }
                    (KeyCode::Char(c), Some(query)) if query.len() < 96 => {
                        query.extend(c.to_lowercase());
                        self.selected = 0;
                    }
                    _ => return false,
                }
            }
            Event::Mouse(mouse) => match self.handle_mouse(mouse, last) {
                MouseOutcome::Ignore => return false,
                MouseOutcome::Redraw => {}
                MouseOutcome::Choose(popup) => self.choose(popup),
            },
            Event::FocusLost | Event::Resize(..) => {
                self.pressed = None;
                return false;
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> Picker {
        Picker {
            entries: ["explorer", "activity", "worktrees"]
                .map(|name| Entry {
                    name: name.into(),
                    description: String::new(),
                })
                .into(),
            ..Default::default()
        }
    }

    #[test]
    fn link_checkbox_works_with_mouse_and_keyboard_without_consuming_search_spaces() {
        let mut picker = picker();
        picker.link = Some(true);
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 6));
        picker.render(&mut buf);
        let space = || Event::Key(KeyCode::Char(' ').into());
        picker.event(space());
        assert_eq!(picker.link, Some(false));
        picker.event(Event::Key(KeyCode::Char('/').into()));
        picker.event(space());
        assert_eq!(picker.query.as_deref(), Some(" "));
        assert_eq!(picker.link, Some(false));
        picker.render(&mut buf);
        picker.event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 34,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }));
        assert_eq!(picker.link, Some(true));
        assert_eq!(picker.pressed, None);
    }

    #[test]
    fn choices_stay_on_one_clickable_line() {
        let mut picker = picker();
        picker.entries[1].description = "Review approvals, attention requests and progress".into();
        picker.selected = 1;
        for width in [24, 56, 80] {
            let mut buf = Buffer::empty(Rect::new(0, 0, width, 6));
            picker.render(&mut buf);
            let area = picker.rows[picker.selected - picker.offset];
            let text = area
                .rows()
                .map(|row| {
                    assert_eq!(buf[(row.x, row.y)].bg, SELECTED);
                    (row.x..row.right())
                        .map(|x| buf[(x, row.y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join(" ");
            assert!(text.starts_with("activity"));
            assert_eq!(area.height, 1);
            if width == 80 {
                assert!(text.ends_with("progress") || text.trim_end().ends_with("progress"));
            }
            assert_eq!(buf[(0, 0)].symbol(), "/");
            assert_eq!(picker.choice_at((0, area.bottom() - 1).into()), Some(1));
            assert_eq!(picker.choice_at((0, 0).into()), None);
            assert_eq!(picker.choice_at((0, 5).into()), None);
            if width == 80 {
                assert_eq!(picker.offset, 0);
                assert_eq!(area.height, 1);
            }
        }
    }

    #[test]
    fn navigation_keys_only_type_after_slash() {
        let mut picker = picker();
        let key = |c| Event::Key(KeyCode::Char(c).into());
        assert!(!picker.event(key('a')));
        picker.event(Event::Key(KeyCode::Down.into()));
        assert_eq!(picker.selected, 1);
        picker.event(Event::Key(KeyCode::Up.into()));
        assert_eq!(picker.selected, 0);
        assert!(picker.query.is_none());
        for c in "/hjkl".chars() {
            picker.event(key(c));
        }
        assert_eq!(picker.query.as_deref(), Some("hjkl"));
        assert_eq!(picker.choices().count(), 0);
        picker.event(Event::Key(KeyCode::Esc.into()));
        assert!(picker.query.is_none());
        assert_eq!(picker.choices().count(), 3);
    }

    #[test]
    fn leaving_search_keeps_the_highlighted_component() {
        let mut picker = picker();
        for c in "/OR".chars() {
            picker.event(Event::Key(KeyCode::Char(c).into()));
        }
        assert_eq!(picker.choices().count(), 2);
        picker.event(Event::Key(KeyCode::Tab.into()));
        picker.event(Event::Key(KeyCode::Esc.into()));
        assert_eq!(picker.entries[picker.selected].name, "worktrees");
    }

    #[test]
    fn mouse_selects_unselected_item_and_launches_selected_on_release() {
        let mut picker = picker();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 6));
        picker.render(&mut buf);
        let mouse = |kind, row| MouseEvent {
            kind,
            column: 2,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let last = picker.choices().count().saturating_sub(1);
        let row1 = picker.rows[1].y;
        let row2 = picker.rows[2].y;
        // Clicking an unselected row selects it without launching.
        assert_eq!(
            picker.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), row1), last),
            MouseOutcome::Redraw
        );
        assert_eq!(picker.selected, 1);
        assert_eq!(picker.pressed, None);
        assert_eq!(
            picker.handle_mouse(mouse(MouseEventKind::Up(MouseButton::Left), row1), last),
            MouseOutcome::Ignore
        );

        // Pressing on a selected row and dragging off cancels the launch.
        assert_eq!(
            picker.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), row1), last),
            MouseOutcome::Redraw
        );
        assert_eq!(picker.pressed, Some((1, false)));
        assert_eq!(
            picker.handle_mouse(mouse(MouseEventKind::Up(MouseButton::Left), row2), last),
            MouseOutcome::Ignore
        );
        assert_eq!(picker.pressed, None);

        // Pressing and releasing on the selected row launches it.
        assert_eq!(
            picker.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), row1), last),
            MouseOutcome::Redraw
        );
        assert_eq!(picker.pressed, Some((1, false)));
        assert_eq!(
            picker.handle_mouse(mouse(MouseEventKind::Up(MouseButton::Left), row1), last),
            MouseOutcome::Choose(false)
        );
        assert_eq!(picker.pressed, None);
    }
}
