//! Opening an item never executes an action. A second press confirms it.
use super::{BLUE, GREEN, MUTED, Row};
use ratspace_component::prelude::*;
use serde_json::json;
use std::io;

#[derive(Clone, PartialEq)]
pub(in crate::components) enum Kind {
    Approval(u64),
    Desktop {
        id: u32,
        revision: u64,
        actions: Vec<String>,
    },
}

impl Kind {
    pub(in crate::components) fn dismiss(&self) -> Option<io::Result<()>> {
        let Self::Desktop { id, revision, .. } = self else {
            return None;
        };
        Some(
            workspace::call(
                "notification.dismiss",
                &json!({"id":id,"revision":revision}),
            )
            .map(|_| ()),
        )
    }
}

pub(in crate::components) struct Review {
    kind: Kind,
    target: String,
    title: String,
    body: String,
    scroll: u16,
    end: u16,
    action: usize,
}

impl Review {
    pub fn new(kind: &Kind, row: &Row) -> Self {
        Self {
            kind: kind.clone(),
            target: row.target.clone(),
            title: row.time.as_ref().map_or_else(
                || row.label.clone(),
                |time| format!("{time}  {}", row.label),
            ),
            body: row.detail.clone(),
            scroll: 0,
            end: u16::MAX,
            action: 0,
        }
    }

    pub fn matches(&self, row: &Row) -> bool {
        row.review.as_ref() == Some(&self.kind) && row.target == self.target
    }

    pub fn event(&mut self, event: Event) -> Option<io::Result<()>> {
        let Event::Key(key) = event else { return None };
        if key.kind == crossterm::event::KeyEventKind::Release {
            return None;
        }
        match key.code {
            KeyCode::Esc => return Some(Ok(())),
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1).min(self.end)
            }
            KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
            _ if key.kind == crossterm::event::KeyEventKind::Repeat => return None,
            _ => match &self.kind {
                Kind::Approval(number) => {
                    let approved = key.code == KeyCode::Char('y');
                    if key.code == KeyCode::Char('n') || approved && self.scroll >= self.end {
                        return Some(
                            workspace::call(
                                "approval.respond",
                                &json!({
                                    "id":self.target,"request":number,"approved":approved
                                }),
                            )
                            .map(|_| ()),
                        );
                    }
                }
                Kind::Desktop {
                    id,
                    revision,
                    actions,
                } => match key.code {
                    KeyCode::Char('d') => return self.kind.dismiss(),
                    KeyCode::Char('o') if !self.target.is_empty() => {
                        let method = if self.target.starts_with("app-") {
                            "app.focus"
                        } else {
                            "pane.focus"
                        };
                        return Some(
                            workspace::call(method, &json!({"id":self.target})).map(|_| ()),
                        );
                    }
                    KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') if !actions.is_empty() => {
                        self.action = (self.action + 1) % actions.len()
                    }
                    KeyCode::Left | KeyCode::Char('h') if !actions.is_empty() => {
                        self.action = (self.action + actions.len() - 1) % actions.len()
                    }
                    KeyCode::Enter if !actions.is_empty() => {
                        return Some(
                            workspace::call(
                                "notification.invoke",
                                &json!({
                                    "id":id,"revision":revision,"action":self.action
                                }),
                            )
                            .map(|_| ()),
                        );
                    }
                    _ => {}
                },
            },
        }
        None
    }

    pub fn render(&mut self, buf: &mut Buffer) {
        let actions = matches!(&self.kind, Kind::Desktop { actions, .. } if !actions.is_empty());
        let [title, body, choices, hint] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(u16::from(actions)),
            Constraint::Length(1),
        ])
        .areas(buf.area);
        let heading = match self.kind {
            Kind::Approval(id) => format!(" {} · Request #{id}", self.title),
            Kind::Desktop { .. } => format!(" {}", self.title),
        };
        Line::from(heading).bold().fg(BLUE).render(title, buf);
        if body.is_empty() {
            self.end = u16::MAX;
            return;
        }
        let expanded;
        let body_text = if matches!(self.kind, Kind::Desktop { .. })
            && Line::from(self.title.as_str()).width() + 1 > usize::from(title.width)
        {
            expanded = format!("{}\n{}", self.title, self.body);
            expanded.as_str()
        } else {
            self.body.as_str()
        };
        let message = Paragraph::new(body_text).wrap(widgets::Wrap { trim: false });
        self.end = message
            .line_count(body.width)
            .saturating_sub(body.height.into()) as u16;
        self.scroll = self.scroll.min(self.end);
        message.scroll((self.scroll, 0)).render(body, buf);
        super::super::scrollbar(
            buf,
            body,
            usize::from(body.height) + usize::from(self.end),
            body.height.into(),
            self.scroll.into(),
        );
        match &self.kind {
            Kind::Approval(_) => {
                let text = if self.scroll < self.end {
                    " ↓ read more   n deny   esc back"
                } else {
                    " y approve   n deny   esc back"
                };
                Line::from(text).fg(GREEN).render(hint, buf)
            }
            Kind::Desktop { actions, .. } => {
                if let Some(label) = actions.get(self.action) {
                    let prefix = if actions.len() > 1 {
                        format!(" ← {}/{} → ", self.action + 1, actions.len())
                    } else {
                        String::new()
                    };
                    Line::from(format!("{prefix} ↵ {label}"))
                        .bold()
                        .fg(GREEN)
                        .render(choices, buf);
                }
                let open = if self.target.is_empty() {
                    ""
                } else {
                    " o source  "
                };
                Line::from(format!(" d dismiss  {open} esc back"))
                    .fg(MUTED)
                    .render(hint, buf);
            }
        }
    }
}
