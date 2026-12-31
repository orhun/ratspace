//! Searchable list inspired by latuicon. Only the picker builds a list of matches.
mod catalog;

use super::monitor::{BLUE, MUTED, PANEL, SELECTED, TEXT};
pub(crate) use catalog::valid_icon;
use catalog::{Icon, Set};
use crossterm::event::KeyEventKind;
use emojis::Group;
use ratspace_component::prelude::*;
use serde_json::json;

const CATEGORIES: &[(Option<Group>, &str)] = &[
    (None, "All"),
    (Some(Group::SmileysAndEmotion), "Smileys"),
    (Some(Group::PeopleAndBody), "People"),
    (Some(Group::AnimalsAndNature), "Nature"),
    (Some(Group::FoodAndDrink), "Food"),
    (Some(Group::TravelAndPlaces), "Travel"),
    (Some(Group::Activities), "Activities"),
    (Some(Group::Objects), "Objects"),
    (Some(Group::Symbols), "Symbols"),
    (Some(Group::Flags), "Flags"),
];

#[derive(Default)]
struct Picker {
    target: Option<workspace::Input>,
    query: String,
    set: Set,
    matches: Vec<Icon>,
    category: usize,
    selected: usize,
    tone: usize,
    list: Rect,
    offset: usize,
    pressed: Option<usize>,
    error: Option<String>,
}

pub(super) fn run() -> anyhow::Result<()> {
    let mut picker = Picker {
        target: workspace::inputs()?.into_iter().next().filter(|input| {
            input.is_terminal()
                || input.app.is_some()
                || input.remote.as_ref().is_some_and(|r| r.graphical)
        }),
        ..Default::default()
    };
    picker.filter();
    ratspace_component::run(picker)?;
    Ok(())
}

fn cycle(index: usize, len: usize, back: bool) -> usize {
    (index + if back { len - 1 } else { 1 }) % len
}

impl Picker {
    fn filter(&mut self) {
        self.selected = 0;
        self.tone = 0;
        self.offset = 0;
        self.pressed = None;
        self.set
            .search(&self.query, CATEGORIES[self.category].0, &mut self.matches);
    }

    fn choice(&self) -> Option<Icon> {
        let icon = *self.matches.get(self.selected)?;
        if let Icon::Emoji(e) = icon
            && let Some(tone) = e.skin_tones().and_then(|mut t| t.nth(self.tone))
        {
            return Some(Icon::Emoji(tone));
        }
        Some(icon)
    }

    fn header(&self, buf: &mut Buffer, tabs: Rect, search: Rect) {
        let mut line = Line::from("← ".fg(MUTED));
        for set in Set::ALL {
            if self.set == set {
                line.push_span(set.label().fg(BLUE).bold().underlined());
            } else {
                line.push_span(set.label().fg(MUTED));
            }
            line.push_span(if set == Set::NerdFont { " " } else { "  " });
        }
        line.push_span("→".fg(MUTED));
        if line.width() > usize::from(tabs.width) {
            line = Line::from(format!("← {} →", self.set.label())).fg(BLUE);
        }
        line.centered().render(tabs, buf);

        let mut line = Line::from(format!(" {}▏", self.query)).fg(BLUE);
        if self.query.is_empty() {
            line.push_span(" Search".fg(MUTED));
        }
        let count = self.matches.len();
        let info = if self.set == Set::Emoji {
            format!(
                "{} · {count}   Tab Categories ",
                CATEGORIES[self.category].1
            )
        } else {
            format!("{count} ")
        };
        let spare = usize::from(search.width).saturating_sub(line.width());
        if spare > info.len() {
            line.push_span(" ".repeat(spare - info.len()));
            line.push_span(info.fg(MUTED));
        }
        if spare == 0 {
            line = line.right_aligned();
        }
        line.render(search, buf);
    }

    fn choose(&mut self, copy: bool) {
        let Some(icon) = self.choice() else { return };
        let target = self.target.as_ref();
        let params = json!({
            "id": std::env::var("RATSPACE_PANE").ok(),
            "emoji": icon.text(), "copy": copy || target.is_none(),
            "source": target.map(|p| &p.id), "app": target.and_then(|p| p.app.as_ref()),
            "graphical": target.and_then(|p| p.remote.as_ref()).is_some_and(|r| r.graphical),
        });
        match workspace::call("component.emoji", &params) {
            Ok(_) => std::process::exit(0),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn row_at(&self, mouse: &MouseEvent) -> Option<usize> {
        let point = Position::new(mouse.column, mouse.row);
        if !self.list.contains(point) {
            return None;
        }
        let row = self.offset + usize::from(mouse.row - self.list.top());
        (row < self.matches.len()).then_some(row)
    }
}

impl Component for Picker {
    fn render(&mut self, buf: &mut Buffer) {
        buf.set_style(buf.area, Style::default().bg(PANEL).fg(TEXT));
        let [tabs, search, list, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(buf.area);
        self.list = list;
        self.header(buf, tabs, search);
        let height = usize::from(list.height);
        let count = self.matches.len();
        self.offset = self
            .offset
            .min(self.selected)
            .max((self.selected + 1).saturating_sub(height))
            .min(count.saturating_sub(height));
        if count == 0 {
            Line::from(" No matches").fg(MUTED).render(list, buf);
        }
        for (row, index) in list.rows().zip(self.offset..count) {
            let selected = index == self.selected;
            let icon = if selected {
                self.choice().unwrap()
            } else {
                self.matches[index]
            };
            let mut row = row;
            row.width = row.width.saturating_sub(u16::from(count > height));
            if selected {
                buf.set_style(row, Style::default().bg(SELECTED).fg(BLUE).bold());
            }
            let mut line = Line::from(vec![" ".into(), icon.text().into()]);
            let column: usize = if self.set == Set::Kaomoji { 20 } else { 5 };
            line.push_span(" ".repeat(column.saturating_sub(line.width()).max(2)));
            line.push_span(icon.name());
            if selected && matches!(icon, Icon::Emoji(e) if e.skin_tones().is_some()) {
                line.push_span("  Shift+←/→ tone".fg(MUTED));
            }
            if let Some(code) = icon.code()
                && line.width() + code.len() + 6 <= usize::from(row.width)
            {
                let label = format!("{code} ");
                let x = row.right() - label.len() as u16;
                buf.set_string(x, row.y, label, Style::default().fg(MUTED));
            }
            line.render(row, buf);
        }
        super::scrollbar(buf, list, count, height, self.offset);
        let hint = if self.target.is_some() && footer.width < 40 {
            " ↵ Insert  Ctrl+Y Copy  Esc"
        } else if self.target.is_some() {
            " Enter Insert   Ctrl+Y Copy   Esc Cancel"
        } else {
            " Enter Copy   Esc Cancel"
        };
        Line::from(self.error.as_deref().unwrap_or(hint))
            .fg(MUTED)
            .render(footer, buf);
    }

    fn event(&mut self, event: Event) -> bool {
        let last = self.matches.len().saturating_sub(1);
        let page = usize::from(self.list.height.max(1));
        let before = self.selected;
        self.error = None;
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                match (key.code, ctrl) {
                    (KeyCode::Esc, _) | (KeyCode::Char('c'), true) => std::process::exit(0),
                    (KeyCode::Enter, _) => self.choose(false),
                    (KeyCode::Char('y'), true) => self.choose(true),
                    (KeyCode::Up, _) | (KeyCode::Char('k'), true) => {
                        self.selected = self.selected.saturating_sub(1)
                    }
                    (KeyCode::Down, _) | (KeyCode::Char('j'), true) => {
                        self.selected = (self.selected + 1).min(last)
                    }
                    (KeyCode::PageUp, _) => self.selected = self.selected.saturating_sub(page),
                    (KeyCode::PageDown, _) => self.selected = (self.selected + page).min(last),
                    (KeyCode::Home, _) => self.selected = 0,
                    (KeyCode::End, _) => self.selected = last,
                    (KeyCode::Tab | KeyCode::BackTab, _) if self.set == Set::Emoji => {
                        let back = key.code == KeyCode::BackTab
                            || key.modifiers.contains(KeyModifiers::SHIFT);
                        self.category = cycle(self.category, CATEGORIES.len(), back);
                        self.filter();
                    }
                    (KeyCode::Left | KeyCode::Right, _) => {
                        let back = key.code == KeyCode::Left;
                        if key.modifiers.contains(KeyModifiers::SHIFT) {
                            let Some(Icon::Emoji(e)) = self.matches.get(self.selected) else {
                                return false;
                            };
                            let Some(tones) = e.skin_tones() else {
                                return false;
                            };
                            self.tone = cycle(self.tone, tones.count(), back);
                        } else {
                            self.set = Set::ALL[cycle(self.set as usize, Set::ALL.len(), back)];
                            self.filter();
                        }
                    }
                    (KeyCode::Backspace, _) => {
                        self.query.pop();
                        self.filter();
                    }
                    (KeyCode::Char('u'), true) => {
                        self.query.clear();
                        self.filter();
                    }
                    (KeyCode::Char(c), false)
                        if self.query.chars().count() < 96 && !c.is_control() =>
                    {
                        self.query.push(c);
                        self.filter();
                    }
                    _ => return false,
                }
            }
            Event::Paste(text) => {
                let room = 96usize.saturating_sub(self.query.chars().count());
                self.query
                    .extend(text.chars().filter(|c| !c.is_control()).take(room));
                self.filter();
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => self.selected = self.selected.saturating_sub(3),
                MouseEventKind::ScrollDown => self.selected = (self.selected + 3).min(last),
                MouseEventKind::Down(MouseButton::Left) => {
                    self.pressed = self.row_at(&mouse);
                    if let Some(index) = self.pressed {
                        self.selected = index;
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if self.pressed.take() == Some(self.selected)
                        && self.row_at(&mouse) == Some(self.selected)
                    {
                        self.choose(false);
                    }
                }
                _ => return false,
            },
            _ => return false,
        }
        if before != self.selected {
            self.tone = 0;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(picker: &mut Picker, code: KeyCode) {
        picker.event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    #[test]
    fn search_prefers_exact_names_and_accepts_shortcodes_and_multiple_words() {
        let mut picker = Picker::default();
        for (query, expected) in [("rat", "🐀"), (":rocket:", "🚀"), ("circle YELLOW", "🟡")]
        {
            picker.query.clear();
            picker.event(Event::Paste(query.into()));
            assert_eq!(picker.choice().unwrap().text(), expected);
        }
        press(&mut picker, KeyCode::Char('z'));
        assert!(picker.choice().is_none());
        press(&mut picker, KeyCode::Backspace);
        assert_eq!(picker.choice().unwrap().text(), "🟡");
    }

    #[test]
    fn browsing_categories_wraps_and_tones_do_not_leak_between_rows() {
        let mut picker = Picker::default();
        press(&mut picker, KeyCode::BackTab);
        assert!(matches!(picker.choice(), Some(Icon::Emoji(e)) if e.group() == Group::Flags));
        press(&mut picker, KeyCode::Tab);
        picker.event(Event::Paste("thumbs up".into()));
        picker.event(Event::Key(KeyEvent::new(
            KeyCode::Left,
            KeyModifiers::SHIFT,
        )));
        assert_eq!(picker.choice().unwrap().text(), "👍🏿");
        picker.event(Event::Key(KeyEvent::new(
            KeyCode::Right,
            KeyModifiers::SHIFT,
        )));
        assert_eq!(picker.choice().unwrap().text(), "👍");
        picker.event(Event::Key(KeyEvent::new(
            KeyCode::Right,
            KeyModifiers::SHIFT,
        )));
        press(&mut picker, KeyCode::Backspace);
        assert_eq!(picker.tone, 0);
    }

    #[test]
    fn arrows_wrap_sets_keep_search_and_reset_the_list() {
        let mut picker = Picker::default();
        picker.filter();
        press(&mut picker, KeyCode::End);
        press(&mut picker, KeyCode::Right);
        assert_eq!(picker.set, Set::Kaomoji);
        assert_eq!(picker.selected, 0);
        press(&mut picker, KeyCode::Down);
        assert_eq!(picker.choice().unwrap().name(), "table flip");
        picker.event(Event::Paste("rocket".into()));
        assert!(picker.choice().is_none());
        for set in [Set::Unicode, Set::NerdFont, Set::Emoji] {
            press(&mut picker, KeyCode::Right);
            assert_eq!(picker.set, set);
            assert!(picker.choice().unwrap().name().contains("rocket"));
        }
        press(&mut picker, KeyCode::Left);
        assert_eq!(picker.set, Set::NerdFont);
    }

    #[test]
    fn mouse_targets_the_visible_row_after_paging() {
        let mut picker = Picker::default();
        picker.filter();
        let mut buf = Buffer::empty(Rect::new(0, 0, 38, 9));
        picker.render(&mut buf);
        press(&mut picker, KeyCode::PageDown);
        picker.render(&mut buf);
        let mouse = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1,
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        picker.event(Event::Mouse(mouse));
        assert_eq!(picker.choice().unwrap().text(), buf[(1, 2)].symbol());
        assert!(picker.row_at(&MouseEvent { row: 8, ..mouse }).is_none());
    }
}
