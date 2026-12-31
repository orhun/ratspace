//! Viewer-local review and pointer feedback for a mirrored terminal.
use super::{Link, Pane, RemotePane, Terminal, WebId};
use crate::terminal::{links::is_web_uri, remote::HistoryRequest};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::{Color, Modifier};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) struct Pending {
    pub token: u64,
    pub editor: bool,
    pub keys: Vec<KeyEvent>,
    pub deadline: std::time::Instant,
}

impl Pane {
    pub(crate) fn can_review(&self) -> bool {
        self.terminal().is_some() || self.remote().is_some_and(RemotePane::is_terminal)
    }

    pub(crate) fn hovered_link(&self) -> Option<WebId> {
        match self.terminal() {
            Some(t) => t.hovered_link,
            None => self.remote()?.hovered,
        }
    }

    pub(crate) fn set_hovered_link(&mut self, link: Option<WebId>) {
        if let Some(t) = self.terminal_mut() {
            t.hovered_link = link;
        } else if let Some(r) = self.remote_mut() {
            r.hovered = link;
            r.fit();
        }
    }
}

impl RemotePane {
    pub(crate) fn is_terminal(&self) -> bool {
        !self.graphical && self.component.is_none() && !self.dimmed()
    }

    pub(crate) fn request_history(&mut self, editor: bool, supported: bool) -> Result<Option<u64>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let token = NEXT.fetch_add(1, Ordering::Relaxed);
        if supported && let Some(sender) = &self.sender {
            sender.send(
                ratspace_protocol::Kind::Terminal,
                self.id,
                // Older peers return the inactive shell for editor requests.
                // Ask for active rows and choose the review UI locally.
                &HistoryRequest {
                    token,
                    editor: false,
                },
            )?;
        }
        self.pending = Some(Pending {
            token,
            editor,
            keys: vec![],
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(10),
        });
        Ok((!supported).then_some(token))
    }

    // Do not leak fast navigation keys to the remote PTY during a round trip.
    pub(crate) fn hold_review_key(&mut self, event: KeyEvent) -> bool {
        let Some(pending) = &mut self.pending else {
            return false;
        };
        if event.code == KeyCode::Esc {
            self.pending = None;
        } else if !pending.editor && pending.keys.len() < 64 {
            pending.keys.push(event);
        }
        true
    }

    pub(crate) fn end_review(&mut self) {
        self.review = None;
        self.pending = None;
        self.hovered = None;
        self.fit();
    }

    pub(crate) fn reviewing(&self) -> bool {
        self.review.is_some()
    }

    pub(crate) fn start_review(
        &mut self,
        text: &str,
        cursor: (u16, u16),
        offset: usize,
    ) -> Result<()> {
        self.review = Some(Box::new(Terminal::review(
            self.size.0,
            self.size.1,
            text,
            cursor,
            offset,
        )?));
        Ok(())
    }

    pub(crate) fn set_links(&mut self, mut links: Vec<Link>, with_grid: bool) {
        links.retain(|l| {
            l.start <= l.end && is_web_uri(&l.uri) && !l.uri.contains(char::is_control)
        });
        if with_grid {
            self.next_links = Some(links);
            return;
        }
        self.links = links;
        self.hovered = None;
        self.fit();
    }

    pub(crate) fn link(&self, row: u16, col: u16) -> Option<(WebId, &str)> {
        if !self.is_terminal() || self.grid.is_none() {
            return None;
        }
        let pos = (
            row.checked_add(self.origin.1)?,
            col.checked_add(self.origin.0)?,
        );
        let link = self
            .links
            .get(self.links.partition_point(|l| l.end < pos))?;
        (link.start <= pos).then_some((
            WebId::Plain(link.start.0.into(), link.start.1),
            link.uri.as_str(),
        ))
    }

    pub(super) fn highlight_link(&mut self) {
        let Some(WebId::Plain(row, col)) = self.hovered else {
            return;
        };
        let Some(link) = self.links.iter().find(|l| l.start == (row as u16, col)) else {
            return;
        };
        let Some(grid) = &self.grid else { return };
        let b = self.cropped.get_or_insert_with(|| grid.clone());
        let (left, top) = self.origin;
        for y in 0..b.area.height {
            let r = y + top;
            if r < link.start.0 || r > link.end.0 {
                continue;
            }
            for x in 0..b.area.width {
                if (link.start..=link.end).contains(&(r, x + left)) {
                    let cell = &mut b[(x, y)];
                    cell.fg = if cell.fg == Color::Indexed(14) {
                        Color::LightYellow
                    } else {
                        Color::LightCyan
                    };
                    cell.modifier.remove(Modifier::DIM);
                }
            }
        }
    }
}
