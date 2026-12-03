use anyhow::Result;
use fux_vt::{Mode, Screen};
use ratatui::{buffer::Buffer as RatatuiBuffer, layout::Rect, widgets::Widget};
use ratatui_smithay::RatatuiSmithay;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;

use crate::{
    config::{FontConfig, ThemeConfig},
    multiplexer::PaneId,
    terminal::buffer::Buffer,
};

use super::{palette::Palette, pane_style::PaneStyle};

/// Adapts VT screen changes into the Ratatui and Smithay terminal renderer.
pub(super) struct TerminalRenderer {
    renderer: RatatuiSmithay,
    cells: RatatuiBuffer,
    palette: Palette,
    pane_style: PaneStyle,
}

impl TerminalRenderer {
    /// Creates a font renderer and a cell buffer for one compositor output.
    pub(super) fn new(
        width: i32,
        height: i32,
        font: &FontConfig,
        theme: &ThemeConfig,
        pane_style: PaneStyle,
    ) -> Result<Self> {
        let palette = Palette::new(theme)?;
        let renderer = RatatuiSmithay::new(
            width,
            height,
            font.size,
            &font.family,
            palette.foreground_rgb(),
            palette.background_rgb(),
        )?;
        let cells = RatatuiBuffer::empty(Self::area(&renderer));

        Ok(Self {
            renderer,
            cells,
            palette,
            pane_style,
        })
    }

    /// Returns the output size in terminal cells.
    pub(super) fn cell_size(&self) -> (u16, u16) {
        self.renderer.cell_size()
    }

    /// Resizes the Smithay pixel buffer and resets the retained cell state.
    pub(super) fn resize(&mut self, width: i32, height: i32) {
        self.renderer.resize(width, height);
        self.cells = RatatuiBuffer::empty(Self::area(&self.renderer));
    }

    /// Combines pane screens into one output buffer and repaints changed cells.
    pub(super) fn draw_panes(
        &mut self,
        panes: &[(PaneId, &Screen, Rect)],
        active_pane: PaneId,
        cursor_pane: Option<PaneId>,
    ) -> Result<()> {
        let area = Self::area(&self.renderer);
        self.cells = RatatuiBuffer::empty(area);
        for (_, screen, pane_area) in panes {
            let content_area = self.pane_style.inner_area(*pane_area);
            let rows: Vec<_> = (0..content_area.height).collect();
            Buffer::new(screen, content_area).render_rows(&rows, &mut self.cells);
        }

        let changed_rows: Vec<_> = (0..area.height).collect();
        self.palette.resolve_rows(&mut self.cells, &changed_rows);
        for (pane_id, _, pane_area) in panes {
            self.pane_style
                .frame(*pane_id == active_pane)
                .render(*pane_area, &mut self.cells);
        }
        let cursor = cursor_pane.and_then(|active| {
            panes
                .iter()
                .find(|(id, _, _)| *id == active)
                .and_then(|(_, screen, pane_area)| {
                    Self::visible_cursor(screen, self.pane_style.inner_area(*pane_area))
                })
        });
        self.renderer.draw(&self.cells, &changed_rows, cursor)?;
        Ok(())
    }

    /// Returns the memory buffer used by the compositor output.
    pub(super) fn pixels(&self) -> &MemoryRenderBuffer {
        self.renderer.pixels()
    }

    /// Returns the terminal cell area matching the renderer's current size.
    fn area(renderer: &RatatuiSmithay) -> Rect {
        let (cols, rows) = renderer.cell_size();
        Rect::new(0, 0, cols, rows)
    }

    /// Returns the pane cursor in output-wide Ratatui x/y coordinates.
    fn visible_cursor(screen: &Screen, area: Rect) -> Option<(u16, u16)> {
        let (row, col) = screen.cursor_position();
        (screen.mode(Mode::ShowCursor) && row < area.height && col < area.width)
            .then_some((area.x.saturating_add(col), area.y.saturating_add(row)))
    }
}
