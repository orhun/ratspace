//! Filter the component's current scope without changing the session inbox.
use crate::components::monitor::{BLUE, GREEN, MUTED, SELECTED};
use crossterm::event::KeyEventKind;
use ratspace_component::prelude::*;
use std::collections::BTreeMap;

#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Choice {
    #[default]
    All,
    Attention,
    Approvals,
    Messages,
    Reports,
    Events,
    Source(String),
}

impl Choice {
    fn label(&self) -> &str {
        match self {
            Self::All => "All notifications",
            Self::Attention => "Needs attention",
            Self::Approvals => "Approvals",
            Self::Messages => "Desktop messages",
            Self::Reports => "Program reports",
            Self::Events => "Workspace events",
            Self::Source(name) => name,
        }
    }
}

#[derive(Default)]
pub(in crate::components) struct Filter {
    active: Choice,
    pub(super) newest_id: Option<u32>,
    counts: BTreeMap<Choice, usize>,
    sources: BTreeMap<String, usize>,
    picker: Option<Picker>,
    button: Rect,
}

struct Picker {
    options: Vec<(Choice, usize)>,
    selected: usize,
    offset: usize,
    area: Rect,
}

impl Filter {
    pub(super) fn reset_counts(&mut self) {
        self.counts.clear();
        self.sources.clear();
        self.counts.insert(Choice::All, 0);
    }

    /// Count before filtering so switching filters always offers the full set.
    pub(super) fn include(&mut self, kind: Choice, source: &str, attention: bool) -> bool {
        *self.counts.entry(Choice::All).or_default() += 1;
        let matches = match &self.active {
            Choice::All => true,
            Choice::Attention => attention,
            Choice::Source(name) => name == source,
            choice => *choice == kind,
        };
        *self.counts.entry(kind).or_default() += 1;
        if attention {
            *self.counts.entry(Choice::Attention).or_default() += 1;
        }
        if let Some(count) = self.sources.get_mut(source) {
            *count += 1;
        } else if !source.is_empty() {
            self.sources.insert(source.to_owned(), 1);
        }
        matches
    }

    pub fn label(&self) -> Option<&str> {
        (self.active != Choice::All).then(|| self.active.label())
    }

    pub fn button(&mut self, area: Rect, buf: &mut Buffer) {
        self.button = area;
        let active = self.label().is_some();
        let text = match (active, area.width) {
            (true, 3) => "esc",
            (true, _) => " esc Clear",
            (false, 3) => " f ",
            (false, _) => " f Filter ",
        };
        Line::from(text)
            .fg(if active { GREEN } else { BLUE })
            .render(area, buf);
    }

    fn open(&mut self) {
        // Freeze the choices so an incoming alert can't move a target under the cursor.
        let groups = self.counts.iter().map(|(k, n)| (k.clone(), *n));
        let sources = self
            .sources
            .iter()
            .map(|(s, n)| (Choice::Source(s.clone()), *n));
        let options: Vec<_> = groups.chain(sources).collect();
        let selected = options
            .iter()
            .position(|(k, _)| k == &self.active)
            .unwrap_or(0);
        self.picker = Some(Picker {
            options,
            selected,
            offset: 0,
            area: Rect::default(),
        });
    }

    /// Intercept only filter controls. A changed filter resets the list selection.
    pub fn event(&mut self, event: &Event) -> Option<bool> {
        if self.picker.is_some() {
            return Some(self.pick(event));
        }
        let clear = match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Char('f') => false,
                KeyCode::Esc if self.label().is_some() => true,
                _ => return None,
            },
            Event::Mouse(mouse)
                if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                    && self.button.contains((mouse.column, mouse.row).into()) =>
            {
                self.label().is_some()
            }
            _ => return None,
        };
        if clear {
            self.active = Choice::All;
        } else {
            self.open();
        }
        Some(clear)
    }

    fn pick(&mut self, event: &Event) -> bool {
        let Some(menu) = &mut self.picker else {
            return false;
        };
        let last = menu.options.len().saturating_sub(1);
        let key = match event {
            Event::Key(key)
                if key.kind == KeyEventKind::Press
                    || (key.kind == KeyEventKind::Repeat
                        && matches!(
                            key.code,
                            KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k')
                        )) =>
            {
                key.code
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => KeyCode::Up,
                MouseEventKind::ScrollDown => KeyCode::Down,
                MouseEventKind::Down(MouseButton::Left)
                    if menu.area.contains((mouse.column, mouse.row).into()) =>
                {
                    let index = menu.offset + usize::from(mouse.row - menu.area.y);
                    if index >= menu.options.len() {
                        return false;
                    }
                    menu.selected = index;
                    KeyCode::Enter
                }
                _ => return false,
            },
            _ => return false,
        };
        match key {
            KeyCode::Up | KeyCode::Char('k') => menu.selected = menu.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => menu.selected = (menu.selected + 1).min(last),
            KeyCode::Home => menu.selected = 0,
            KeyCode::End => menu.selected = last,
            KeyCode::Esc | KeyCode::Char('f') => self.picker = None,
            KeyCode::Enter => {
                if let Some((choice, _)) = menu.options.get(menu.selected) {
                    self.active = choice.clone();
                }
                self.picker = None;
                return true;
            }
            _ => {}
        }
        false
    }

    pub fn render_picker(&mut self, buf: &mut Buffer) -> bool {
        let Some(menu) = &mut self.picker else {
            return false;
        };
        let [title, list, hint] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(buf.area);
        menu.area = list;
        Line::from(" Filter notifications")
            .bold()
            .fg(BLUE)
            .render(title, buf);
        Line::from(" ↑↓ choose   ↵ apply   esc cancel")
            .fg(MUTED)
            .render(hint, buf);
        if list.is_empty() {
            return true;
        }
        let visible = usize::from(list.height);
        menu.offset = menu
            .offset
            .min(menu.options.len().saturating_sub(visible))
            .clamp((menu.selected + 1).saturating_sub(visible), menu.selected);
        for (row, (i, (choice, count))) in list
            .rows()
            .zip(menu.options.iter().enumerate().skip(menu.offset))
        {
            if menu.selected == i {
                buf.set_style(row, Style::default().bg(SELECTED).bold());
            }
            let number = Line::from(format!("{count}  ")).fg(MUTED);
            let name = Rect {
                width: row.width.saturating_sub(number.width() as u16),
                ..row
            };
            let marker = if *choice == self.active {
                " ✓ ".fg(GREEN)
            } else {
                "   ".into()
            };
            let label = if matches!(choice, Choice::Source(_)) {
                vec![marker, "From ".fg(MUTED), choice.label().into()]
            } else {
                vec![marker, choice.label().into()]
            };
            Line::from(label).render(name, buf);
            number.render(
                Rect {
                    x: name.right(),
                    width: row.width - name.width,
                    ..row
                },
                buf,
            );
        }
        crate::components::scrollbar(buf, list, menu.options.len(), visible, menu.offset);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers, MouseEvent};

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn source_choices_stay_stable_and_the_applied_filter_tracks_new_messages() {
        let mut filter = Filter::default();
        filter.reset_counts();
        filter.include(Choice::Messages, "Discord", false);
        filter.include(Choice::Messages, "Discord", true);
        filter.include(Choice::Reports, "Codex", false);
        assert_eq!(filter.counts[&Choice::All], 3);
        assert_eq!(filter.sources["Discord"], 2);
        assert_eq!(filter.counts[&Choice::Attention], 1);
        assert!(!filter.counts.contains_key(&Choice::Approvals));

        filter.event(&key(KeyCode::Char('f')));
        filter.event(&key(KeyCode::End));
        filter.reset_counts();
        filter.include(Choice::Messages, "Slack", false);
        assert_eq!(filter.event(&key(KeyCode::Enter)), Some(true));
        assert_eq!(filter.label(), Some("Discord"));
        assert!(!filter.include(Choice::Messages, "Slack", false));
        assert!(filter.include(Choice::Messages, "Discord", false));

        filter.event(&key(KeyCode::Char('f')));
        filter.event(&key(KeyCode::Home));
        assert_eq!(filter.event(&key(KeyCode::Esc)), Some(false));
        assert_eq!(filter.label(), Some("Discord"));
        assert_eq!(filter.event(&key(KeyCode::Esc)), Some(true));
        assert!(filter.label().is_none());
        assert_eq!(filter.event(&key(KeyCode::Esc)), None);
    }

    #[test]
    fn clicking_a_scrolled_option_filters_by_its_full_source_name() {
        let mut filter = Filter::default();
        filter.reset_counts();
        let name = "Codex · server:work";
        filter.include(Choice::Messages, name, true);
        let mut buf = Buffer::empty(Rect::new(0, 0, 16, 4));
        filter.button(Rect::new(10, 0, 3, 1), &mut buf);
        let click = |row| {
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                row,
                column: 11,
                modifiers: KeyModifiers::NONE,
            })
        };
        assert_eq!(filter.event(&click(0)), Some(false));
        filter.event(&key(KeyCode::End));
        assert!(filter.render_picker(&mut buf));
        assert_eq!(filter.event(&click(2)), Some(true));
        assert_eq!(filter.label(), Some(name));
        assert!(!filter.include(Choice::Messages, "Codex", true));
        assert_eq!(filter.event(&click(0)), Some(true));
        assert!(filter.label().is_none());
    }
}
