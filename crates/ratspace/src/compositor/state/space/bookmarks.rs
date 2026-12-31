//! Named views belong to this session. They never own, move or recreate panes.
use super::{Space, State};
use crate::{
    api::{Request, RpcError},
    session::{Name, profiles::Accent, store::Bookmark},
};
use anyhow::{Context, Result, ensure};
use crossterm::event::KeyCode;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use ratatui_smithay::RatatuiSmithay;
use serde_json::{Value, json};
use smithay::{
    backend::renderer::element::memory::MemoryRenderBuffer,
    utils::{Physical, Rectangle},
};

pub(in crate::compositor::state) struct Menu {
    renderer: RatatuiSmithay,
    actions: Option<super::tools::Actions>,
    carry: Vec<super::PaneId>,
    draft: String,
    selected: usize,
    error: Option<String>,
}

impl Menu {
    fn draw(&mut self, marks: &[Bookmark], output: (i32, i32)) -> Result<()> {
        let (cw, ch) = self.renderer.cell_pixel_size();
        let width = (output.0 as usize / cw).min(48);
        let count = self
            .actions
            .as_ref()
            .map_or(marks.len() + 1, |a| a.rows.len());
        let height = (output.1 as usize / ch).min(13).min(count + 2);
        ensure!(width >= 10 && height >= 3, "display too small");
        let area = Rect::new(0, 0, width as u16, height as u16);
        let mut buf = Buffer::empty(area);
        let gold = Style::new().fg(Accent::Gold.fg());
        buf.set_stringn(
            0,
            0,
            if self.actions.is_some() {
                " ✦ Pane actions"
            } else if self.carry.is_empty() {
                " ✦ Camera bookmarks"
            } else {
                " ✦ Move to bookmark"
            },
            width,
            gold,
        );
        let entries = count;
        let count = height - 2;
        let start = (self.selected + 1).saturating_sub(count);
        for (row, i) in (start..entries).take(count).enumerate() {
            let (title, mut style) = if let Some(a) = &self.actions {
                (format!(" {}", a.rows[i].1), Style::new().fg(Color::White))
            } else if i == 0 {
                let text = if self.draft.is_empty() {
                    "Type a name to save this view"
                } else {
                    &self.draft
                };
                (format!(" + {text}"), gold)
            } else {
                let b = &marks[i - 1];
                (format!(" ◆ {}", b.name), Style::new().fg(b.color.fg()))
            };
            if i == self.selected {
                style = style.add_modifier(Modifier::REVERSED);
            }
            buf.set_stringn(0, row as u16 + 1, title, width, style);
        }
        let hint = if self.actions.is_some() {
            " Enter choose   Esc cancel"
        } else if self.selected == 0 {
            " Enter save   ↓ choose   Esc cancel"
        } else {
            " Enter go   Tab color   Del remove   Esc cancel"
        };
        buf.set_stringn(
            0,
            height as u16 - 1,
            self.error.as_deref().unwrap_or(hint),
            width,
            Style::new().fg(if self.error.is_some() {
                Accent::Coral.fg()
            } else {
                Color::Gray
            }),
        );
        self.renderer
            .resize((cw * width) as i32, (ch * height) as i32);
        self.renderer
            .draw(&buf, &(0..height as u16).collect::<Vec<_>>(), None)
    }
}

impl State {
    pub(super) fn open_tool_panel(&mut self, actions: super::tools::Actions) {
        if let Some(renderer) = self
            .terminal_renderer
            .as_ref()
            .and_then(|r| r.overlay_renderer().ok())
        {
            let mut menu = Menu {
                renderer,
                actions: Some(actions),
                draft: String::new(),
                selected: 0,
                error: None,
                carry: Vec::new(),
            };
            if menu.draw(&[], self.output_size).is_ok() {
                self.shell_key_repeat = None;
                self.space.bookmark_menu = Some(menu);
                self.request_redraw();
            }
        }
    }

    pub(in crate::compositor::state) fn open_bookmarks(&mut self) -> Result<()> {
        let carry = match &self.space.drag {
            Some(super::Drag::Item { group, target, .. }) if group.is_empty() => match target {
                super::Target::Terminal(id) => vec![*id],
                super::Target::App(s) => self.window_pane_id(s).into_iter().collect(),
            },
            Some(super::Drag::Item { group, .. })
            | Some(super::Drag::Snapshot { panes: group, .. }) => group.clone(),
            _ => Vec::new(),
        };
        if !carry.is_empty() && !self.space.bookmarks.is_empty() {
            self.space.drag = None;
            self.schedule_save();
        }
        if !self.space.visible
            || self.workspace_focus_blocked()
            || self.space.wire.is_some()
            || self.fullscreen.is_some()
        {
            return Ok(());
        }
        self.finish_space_animations()?;
        self.shell_key_repeat = None;
        let mut menu = Menu {
            actions: None,
            renderer: self
                .terminal_renderer
                .as_ref()
                .context("missing renderer")?
                .overlay_renderer()?,
            draft: String::new(),
            selected: usize::from(!carry.is_empty()),
            carry,
            error: None,
        };
        menu.draw(&self.space.bookmarks, self.output_size)?;
        self.space.bookmark_menu = Some(menu);
        self.request_redraw();
        Ok(())
    }

    pub(crate) fn bookmark_panel(&self) -> Option<(&MemoryRenderBuffer, Rectangle<i32, Physical>)> {
        let renderer = &self.space.bookmark_menu.as_ref()?.renderer;
        let (w, h) = renderer.cell_size();
        let (cw, ch) = renderer.cell_pixel_size();
        let (w, h) = (w as i32 * cw as i32, h as i32 * ch as i32);
        Some((
            renderer.pixels(),
            Rectangle::new(
                ((self.output_size.0 - w) / 2, (self.output_size.1 - h) / 2).into(),
                (w, h).into(),
            ),
        ))
    }

    pub(in crate::compositor::state) fn bookmark_click(
        &mut self,
        button: Option<smithay::backend::input::MouseButton>,
    ) {
        use smithay::backend::input::MouseButton;
        let Some((_, rect)) = self.bookmark_panel() else {
            return;
        };
        let Some((x, y)) = self.pointer_location else {
            return;
        };
        let scale = self
            .output
            .as_ref()
            .map_or(1., |o| o.current_scale().fractional_scale());
        let point = (x * scale, y * scale);
        if !rect.to_f64().contains(point) {
            self.bookmark_key(KeyCode::Esc);
            return;
        }
        let menu = self.space.bookmark_menu.as_mut().unwrap();
        let height = menu.renderer.cell_pixel_size().1;
        let visible = rect.size.h as usize / height - 2;
        let row = (point.1 - f64::from(rect.loc.y)) as usize / height;
        if !(1..=visible).contains(&row) {
            return;
        }
        let start = (menu.selected + 1).saturating_sub(visible);
        let selected = start + row - 1;
        if selected
            >= menu
                .actions
                .as_ref()
                .map_or(self.space.bookmarks.len() + 1, |a| a.rows.len())
        {
            return;
        }
        menu.selected = selected;
        match button {
            Some(MouseButton::Left) if selected > 0 || menu.actions.is_some() => {
                self.bookmark_key(KeyCode::Enter)
            }
            Some(MouseButton::Right) if selected > 0 => self.bookmark_key(KeyCode::Tab),
            _ => {
                let _ = menu.draw(&self.space.bookmarks, self.output_size);
                self.request_redraw();
            }
        }
    }

    pub(in crate::compositor::state) fn bookmark_key(&mut self, key: KeyCode) {
        let Some(mut menu) = self.space.bookmark_menu.take() else {
            return;
        };
        self.request_redraw();
        menu.error = None;
        if let Some(actions) = &menu.actions {
            let n = actions.rows.len();
            match key {
                KeyCode::Esc => return,
                KeyCode::Up | KeyCode::Char('k') => menu.selected = (menu.selected + n - 1) % n,
                KeyCode::Down | KeyCode::Char('j') => menu.selected = (menu.selected + 1) % n,
                KeyCode::Enter => {
                    if let Err(e) = self.pane_action(actions.id, actions.rows[menu.selected].0) {
                        menu.error = Some(e.to_string());
                    } else {
                        return;
                    }
                }
                _ => {}
            }
            if menu.draw(&[], self.output_size).is_ok() {
                self.space.bookmark_menu = Some(menu);
            }
            return;
        }
        let n = self.space.bookmarks.len();
        match key {
            KeyCode::Esc => return,
            KeyCode::Down => menu.selected = (menu.selected + 1) % (n + 1),
            KeyCode::Up => menu.selected = (menu.selected + n) % (n + 1),
            KeyCode::Backspace => {
                menu.selected = 0;
                menu.draft.pop();
            }
            KeyCode::Char(c)
                if menu.draft.len() < 32 && (c.is_ascii_alphanumeric() || "-_.".contains(c)) =>
            {
                menu.selected = 0;
                menu.draft.push(c);
            }
            KeyCode::Delete if menu.selected > 0 => {
                self.space.bookmarks.remove(menu.selected - 1);
                menu.selected = menu.selected.min(n - 1);
                self.landmarks_changed();
            }
            KeyCode::Tab if menu.selected > 0 => {
                self.cycle_bookmark(menu.selected - 1);
            }
            KeyCode::Enter if menu.selected > 0 => {
                if !menu.carry.is_empty()
                    && let Some(bounds) = self.space.snapshot_bounds(menu.carry.iter().copied())
                {
                    let center = self.space.bookmarks[menu.selected - 1].center;
                    let delta = (
                        (center.0
                            - self.space.x.floor()
                            - (bounds.left + bounds.right + 1) as f64 / 2.)
                            .round(),
                        (center.1
                            - self.space.y.floor()
                            - (bounds.top + bounds.bottom + 1) as f64 / 2.)
                            .round(),
                    );
                    if self.move_space_panes(&menu.carry, delta)
                        && let Err(e) = self.update_space_placements(false)
                    {
                        self.stop_with_error(e.context("carry panes to bookmark"));
                        return;
                    }
                    self.schedule_save();
                }
                self.visit_bookmark(menu.selected - 1);
                return;
            }
            KeyCode::Enter => match menu.draft.parse::<Name>() {
                Err(_) => menu.error = Some(" Start with a letter or digit".into()),
                Ok(name) => match self.save_bookmark(name, None) {
                    Ok(()) => return,
                    Err(err) => menu.error = Some(err.to_string()),
                },
            },
            _ => {}
        }
        if menu.draw(&self.space.bookmarks, self.output_size).is_ok() {
            self.space.bookmark_menu = Some(menu);
        }
    }

    fn landmarks_changed(&mut self) {
        self.schedule_save();
        self.queue_terminal_redraw();
    }

    pub(in crate::compositor::state) fn cycle_bookmark(&mut self, index: usize) {
        let mark = &mut self.space.bookmarks[index];
        mark.color = mark.color.next();
        self.landmarks_changed();
    }

    fn save_bookmark(&mut self, name: Name, color: Option<Accent>) -> Result<()> {
        ensure!(self.space.bookmarks.len() < 128, "Bookmark limit reached");
        ensure!(
            !self.space.bookmarks.iter().any(|b| b.name == name),
            "Name in use. Choose another name."
        );
        // Scripted go/save can arrive in the same frame. Use the landing grid
        // for the center, zoom and sign instead of sampling a flight in progress.
        if self.space.camera_animation.is_some() {
            self.finish_space_animations()?;
        }
        let (cols, rows) = self.terminal_size();
        let font = self
            .terminal_renderer
            .as_ref()
            .context("missing renderer")?
            .font_size();
        let center = (
            self.space.x + f64::from(cols) / 2.,
            self.space.y + f64::from(rows) / 2.,
        );
        // Keep the sign above the nearest visible pane, including a
        // full-screen terminal that covers the top of the viewport.
        let top = self
            .space
            .items
            .iter()
            .filter(|item| {
                item.x <= center.0
                    && center.0 < item.x + f64::from(item.width)
                    && item.y + f64::from(item.height) > self.space.y
                    && item.y < self.space.y + 8.
            })
            .map(|i| i.y - 7.)
            .fold(self.space.y + 2., f64::min);
        let sign = (center.0, top);
        let color = color.unwrap_or_else(|| Accent::for_label(name.as_str()));
        self.space.bookmarks.push(Bookmark {
            name,
            center,
            font,
            sign,
            color,
        });
        self.landmarks_changed();
        Ok(())
    }

    pub(in crate::compositor::state) fn visit_bookmark(&mut self, index: usize) {
        let mark = &self.space.bookmarks[index];
        let (x, y) = mark.center;
        let font = mark.font;
        self.space.pending_zoom = 0.;
        self.space.temporary_view = None;
        self.animate_space_camera((x, y, x, y), font, self.animations.camera);
    }

    pub(in crate::compositor::state) fn bookmark_request(
        &mut self,
        req: &Request,
    ) -> Result<Value, RpcError> {
        if req.method == "bookmark.list" {
            return Ok(json!(self.space.bookmarks));
        }
        if !self.space.visible || self.fullscreen.is_some() {
            return Err(RpcError::invalid("switch to Space first"));
        }
        // A CLI change could invalidate the selected index before Enter.
        if self
            .space
            .bookmark_menu
            .as_ref()
            .is_some_and(|m| m.actions.is_none())
        {
            return Err(RpcError::invalid("close the bookmarks menu first"));
        }
        self.stop_tour(false);
        let name: Name = serde_json::from_value(req.params["name"].clone())
            .map_err(|_| RpcError::invalid("invalid bookmark name"))?;
        if req.method == "bookmark.save" {
            let color = serde_json::from_value(req.params["color"].clone())
                .map_err(|_| RpcError::invalid("invalid bookmark color"))?;
            self.save_bookmark(name, color)?;
        } else {
            let i = self
                .space
                .bookmarks
                .iter()
                .position(|b| b.name == name)
                .ok_or_else(|| RpcError::not_found("bookmark"))?;
            if req.method == "bookmark.go" {
                self.visit_bookmark(i);
            } else {
                self.space.bookmarks.remove(i);
                self.landmarks_changed();
            }
        }
        Ok(json!(true))
    }

    pub(in crate::compositor::state) fn bookmark_at(&self, point: (f64, f64)) -> Option<usize> {
        let height = self.terminal_renderer.as_ref()?.cell_pixel_size().1;
        let (x, y) = (
            point.0.floor() as i64 - self.space.x.floor() as i64,
            point.1.floor() as i64 - self.space.y.floor() as i64,
        );
        self.space.bookmarks.iter().rposition(|b| {
            let (left, top, w, h) = self.space.sign_bounds(b, height);
            (left..left + w).contains(&x) && (top..top + h).contains(&y)
        })
    }
}

impl Space {
    pub(in crate::compositor) fn sign_bounds(
        &self,
        b: &Bookmark,
        height: usize,
    ) -> (i64, i64, i64, i64) {
        let len = b.name.as_str().len() as i64;
        let (w, h) = if height <= 15 {
            (8 * len, 4)
        } else {
            (len + 2, 1)
        };
        (
            (b.sign.0.floor() - self.x.floor()) as i64 - w / 2,
            (b.sign.1.floor() - self.y.floor()) as i64,
            w,
            h,
        )
    }
}
