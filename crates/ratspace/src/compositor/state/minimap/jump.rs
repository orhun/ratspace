//! Window Jump holds pane IDs stable until the user chooses or cancels.
//! Only the visible page needs thumbnails. No snapshots of Wayland clients.
use super::{MemoryRenderBuffer, PaneId, Pixels, Preview, State, Tile};
use anyhow::{Context, Result};
use crossterm::event::KeyCode;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, Widget},
};
use ratatui_smithay::RatatuiSmithay;

const LETTERS: &[u8] = b"ASDFGHJKLQWE";

pub(in crate::compositor::state) struct Jump {
    ids: Vec<PaneId>,
    page: usize,
    capacity: usize,
    pub(super) renderer: RatatuiSmithay,
    pub(super) frame: Pixels,
    pub(super) tiles: Vec<Tile>,
}

fn grid(count: usize, cols: u16, rows: u16) -> (usize, usize) {
    let wide = usize::from((cols / 26).clamp(1, 4));
    let high = usize::from((rows.saturating_sub(2) / 8).clamp(1, 3));
    let n = count.min(wide * high);
    let columns = ((n as f64).sqrt().ceil() as usize)
        .max(n.div_ceil(high))
        .clamp(1, wide);
    (columns, n.div_ceil(columns).max(1))
}

impl Jump {
    fn draw(&mut self, state: &State) -> Result<()> {
        let mux = state.multiplexer.as_ref().context("missing workspace")?;
        let (width, height) = state.output_size;
        let (cw, ch) = self.renderer.cell_pixel_size();
        let cols = (width.max(1) as usize / cw).min(144) as u16;
        let rows = (height.max(1) as usize / ch).min(41) as u16;
        anyhow::ensure!(cols >= 12 && rows >= 6, "display too small");
        let (nx, ny) = grid(self.ids.len(), cols, rows);
        self.capacity = nx * ny;
        self.page %= self.ids.len().div_ceil(self.capacity);
        let w = (cols / nx as u16).min(36);
        let h = ((rows - 2) / ny as u16).min(13);
        let area = Rect::new(0, 0, w * nx as u16, h * ny as u16 + 2);
        let pixels = |x: u16, y: u16| ((usize::from(x) * cw) as i32, (usize::from(y) * ch) as i32);
        let (pw, ph) = pixels(area.width, area.height);
        self.frame = Pixels::new(
            ((width - pw) / 2, (height - ph) / 2).into(),
            (pw, ph).into(),
        );
        let mut buf = Buffer::empty(area);
        let gold = Color::Rgb(255, 201, 60);
        let pages = self.ids.len().div_ceil(self.capacity);
        buf.set_stringn(
            0,
            0,
            " ✦ Window Jump",
            area.width as usize,
            Style::new().fg(gold),
        );
        let hint = if pages > 1 {
            format!(" ← →  {}/{}   Esc cancel", self.page + 1, pages)
        } else {
            " Letter or click   Esc cancel".into()
        };
        buf.set_stringn(
            0,
            area.height - 1,
            hint,
            area.width as usize,
            Style::new().fg(Color::Gray),
        );
        self.tiles.clear();
        let tabs: Vec<_> = mux.tabs().map(|(_, number)| number).collect();
        for (i, &id) in self
            .ids
            .iter()
            .skip(self.page * self.capacity)
            .take(self.capacity)
            .enumerate()
        {
            let Some(pane) = mux.pane(id) else { continue };
            let Some(tab) = mux.tab_for_pane(id) else {
                continue;
            };
            let active = id == mux.active_pane_id();
            let [r, g, b] = pane
                .remote()
                .map(|r| r.profile.color.rgb())
                .unwrap_or(if active {
                    [255, 201, 60]
                } else {
                    [145, 164, 188]
                });
            let color = Color::Rgb(r, g, b);
            let area = Rect::new((i % nx) as u16 * w, 1 + (i / nx) as u16 * h, w, h);
            Block::bordered()
                .border_style(Style::new().fg(color))
                .render(area, &mut buf);
            let app = state.visible_app(id);
            let title = app.and_then(State::surface_title).unwrap_or_else(|| {
                pane.label
                    .as_deref()
                    .unwrap_or(pane.header_title())
                    .to_owned()
            });
            let marker = if pane.statuses().indicator().is_some() {
                "•"
            } else {
                ""
            };
            buf.set_string(
                area.x + 1,
                area.y,
                format!(" {} ", char::from(LETTERS[i])),
                Style::new().bg(gold).fg(Color::Black),
            );
            buf.set_stringn(
                area.x + 4,
                area.y,
                format!(" {} {marker}{} ", tabs[tab], title),
                usize::from(w - 5),
                Style::new().fg(color),
            );
            let rect = Pixels::new(pixels(area.x, area.y).into(), pixels(w, h).into());
            self.tiles.push(Tile {
                pane: id,
                tab,
                rect,
                color: [r, g, b],
                active,
                preview: if app.is_some() {
                    Preview::Window
                } else {
                    Preview::Still
                },
            });
        }
        self.renderer.resize(pw, ph);
        self.renderer
            .draw(&buf, &(0..area.height).collect::<Vec<_>>(), None)?;
        let mut texture = self.renderer.pixels().clone();
        super::draw::jump_previews(
            &mut texture,
            state,
            self.frame,
            &self.tiles,
            (cw as i32, ch as i32),
        );
        Ok(())
    }
}

impl State {
    pub(in crate::compositor::state) fn open_jump(&mut self) -> Result<()> {
        if self.workspace_focus_blocked()
            || self.space.wire.is_some()
            || !self.space.pointer_to_app.is_empty()
        {
            return Ok(());
        }
        let Some(mux) = &self.multiplexer else {
            return Ok(());
        };
        let mut ids: Vec<_> = mux
            .panes()
            .filter(|(id, p)| p.is_open() && !self.closing_panes.contains(id))
            .map(|(id, _)| id)
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        ids.sort_by_key(|&id| (mux.tab_for_pane(id), id));
        let mut jump = Jump {
            ids,
            page: 0,
            capacity: 1,
            renderer: self
                .terminal_renderer
                .as_ref()
                .context("missing renderer")?
                .overlay_renderer()?,
            frame: Pixels::default(),
            tiles: Vec::new(),
        };
        jump.draw(self)?;
        self.shell_key_repeat = None;
        self.jump = Some(jump);
        self.request_redraw();
        Ok(())
    }

    pub(crate) fn jump_overlay(&self) -> Option<(&MemoryRenderBuffer, Pixels)> {
        let jump = self.jump.as_ref()?;
        Some((jump.renderer.pixels(), jump.frame))
    }

    pub(in crate::compositor::state) fn jump_key(&mut self, key: KeyCode) {
        let Some(mut jump) = self.jump.take() else {
            return;
        };
        self.request_redraw();
        match key {
            KeyCode::Esc => {}
            KeyCode::Char(c) if c.is_ascii_alphabetic() => {
                let Some(i) = LETTERS
                    .iter()
                    .position(|&b| b == c.to_ascii_uppercase() as u8)
                else {
                    self.jump = Some(jump);
                    return;
                };
                if let Some(&id) = jump
                    .ids
                    .get(jump.page * jump.capacity + i)
                    .filter(|_| i < jump.capacity)
                {
                    self.jump_to(id);
                } else {
                    self.jump = Some(jump);
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                let pages = jump.ids.len().div_ceil(jump.capacity);
                jump.page = (jump.page + if key == KeyCode::Left { pages - 1 } else { 1 }) % pages;
                if let Err(e) = jump.draw(self) {
                    eprintln!("ratspace: window jump: {e}");
                } else {
                    self.jump = Some(jump);
                }
            }
            _ => self.jump = Some(jump),
        }
    }

    pub(in crate::compositor::state) fn jump_click(&mut self, left: bool) {
        let Some(jump) = self.jump.take() else { return };
        self.request_redraw();
        if left
            && let Some((x, y)) = self.pointer_location
            && let Some(output) = &self.output
        {
            let scale = output.current_scale().fractional_scale();
            let p = (
                x * scale - f64::from(jump.frame.loc.x),
                y * scale - f64::from(jump.frame.loc.y),
            );
            if let Some(tile) = jump.tiles.iter().find(|t| t.rect.to_f64().contains(p)) {
                self.jump_to(tile.pane);
            }
        }
    }

    fn jump_to(&mut self, id: PaneId) {
        if self
            .multiplexer
            .as_ref()
            .is_none_or(|m| m.pane(id).is_none())
        {
            return;
        }
        if self.fullscreen.is_some() && self.set_pane_fullscreen(false).is_err() {
            return;
        }
        if let Err(e) = self.api_focus_target(id, self.visible_app(id).cloned()) {
            eprintln!("ratspace: jump: {}", e.message);
        } else if self.space.visible
            && let Err(e) = self.reset_space_camera(false)
        {
            eprintln!("ratspace: jump: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_never_runs_out_of_unique_letters() {
        for n in 1..100 {
            for (w, h) in [(12, 6), (55, 20), (144, 41)] {
                let (x, y) = grid(n, w, h);
                assert!((1..=LETTERS.len()).contains(&(x * y)));
                assert!(x * 12 <= w as usize && y * 4 + 2 <= h as usize);
            }
        }
        assert_eq!(grid(12, 144, 41), (4, 3));
    }
}
