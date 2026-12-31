//! Draw tiny, palette-correct text strokes directly from the live grids.
//! No font rasterization, scrollback copies or full-size screenshots.
use super::{Canvas, Pixels, blend};
use crate::{compositor::palette::Palette, multiplexer::Pane, terminal::buffer::cell_style};
use ratatui::style::{Modifier, Style};
use ratspace_component::protocol::Image;

impl Canvas<'_> {
    pub(super) fn preview(&mut self, rect: Pixels, pane: &Pane, palette: &Palette) {
        let bg = palette.background_rgb();
        self.fill(rect.loc.x, rect.loc.y, rect.size.w, rect.size.h, bg);
        if let Some(terminal) = pane.terminal() {
            let screen = terminal.screen();
            let window = screen.window();
            let reverse = screen.mode(fux_vt::Mode::ReverseVideo);
            let start = screen
                .history_len()
                .saturating_sub(terminal.scroll_offset());
            let rows = screen.rows().skip(start).map(|row| {
                row.cells().map(move |cell| {
                    let attr = cell.attributes();
                    let ink = !attr.hidden() && !cell.is_wide_continuation() && cell.shown() != " ";
                    (cell_style(attr, reverse), ink)
                })
            });
            self.grid(rect, palette, (window.cols(), window.rows()), rows);
        } else {
            let size = if let Some(frame) = pane.component_frame().filter(|f| !f.area.is_empty()) {
                let size = (frame.area.width, frame.area.height);
                let rows = frame.content.chunks_exact(usize::from(size.0)).map(|row| {
                    row.iter().map(|cell| {
                        let ink = cell.symbol() != " " && !cell.modifier.contains(Modifier::HIDDEN);
                        (cell.style(), ink)
                    })
                });
                self.grid(rect, palette, size, rows);
                size
            } else {
                pane.size()
            };
            if let Some(image) = pane.component_image() {
                self.image(rect, size, image);
            }
        }
    }

    fn grid(
        &mut self,
        rect: Pixels,
        palette: &Palette,
        (cols, rows): (u16, u16),
        grid: impl Iterator<Item = impl Iterator<Item = (Style, bool)>>,
    ) {
        // Sample at most two cells per pixel along each axis. A single
        // character still leaves a mark when several cells share a pixel.
        let step = |cells, pixels| (usize::from(cells) / (pixels as usize * 2)).max(1);
        let x_step = step(cols, rect.size.w);
        let y_step = step(rows, rect.size.h);
        let default_bg = palette.background_rgb();
        for (y, row) in grid.take(rows.into()).enumerate().step_by(y_step) {
            let top = y as i32 * rect.size.h / i32::from(rows);
            let h = (((y + 1) as i32 * rect.size.h / i32::from(rows)) - top).max(1);
            for (x, (style, ink)) in row.take(cols.into()).enumerate().step_by(x_step) {
                let (fg, bg) = palette.cell_colors(style);
                if !ink && bg == default_bg {
                    continue;
                }
                let left = x as i32 * rect.size.w / i32::from(cols);
                let w = (((x + 1) as i32 * rect.size.w / i32::from(cols)) - left).max(1);
                let x = rect.loc.x + left;
                let y = rect.loc.y + top;
                if bg != default_bg {
                    self.fill(x, y, w, h, bg);
                }
                if ink {
                    self.fill(x, y, w, (h * 2 / 3).max(1), blend(bg, fg, 75));
                }
            }
        }
    }

    // Remote app frames and component images are already premultiplied RGBA.
    fn image(&mut self, rect: Pixels, (cols, rows): (u16, u16), image: &Image) {
        if cols == 0 || rows == 0 || image.width == 0 || image.height == 0 {
            return;
        }
        let x = |v| rect.loc.x + i32::from(v) * rect.size.w / i32::from(cols);
        let y = |v| rect.loc.y + i32::from(v) * rect.size.h / i32::from(rows);
        let width = x(image.area.right()) - x(image.area.x);
        let height = y(image.area.bottom()) - y(image.area.y);
        if width <= 0 || height <= 0 {
            return;
        }
        let (w, h) = crate::components::fit_image(image, (width, height), (1, 1));
        let left = x(image.area.x) + (width - w) / 2;
        let top = y(image.area.y) + (height - h) / 2;
        let clip = Pixels::from_size((self.width, self.height).into());
        let Some(clip) = rect.intersection(clip) else {
            return;
        };
        for dy in top.max(clip.loc.y)..(top + h).min(clip.loc.y + clip.size.h) {
            let sy = (dy - top) * i32::from(image.height) / h;
            for dx in left.max(clip.loc.x)..(left + w).min(clip.loc.x + clip.size.w) {
                let sx = (dx - left) * i32::from(image.width) / w;
                let src = (sy as usize * usize::from(image.width) + sx as usize) * 4;
                let dst = ((dy * self.width + dx) * 4) as usize;
                let Some(pixel) = image.pixels.get(src..src + 4) else {
                    return;
                };
                for i in 0..3 {
                    let c = &mut self.bytes[dst + i];
                    *c = pixel[i]
                        .saturating_add((u16::from(*c) * u16::from(255 - pixel[3]) / 255) as u8);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn component_image_is_letterboxed_blended_and_clipped() {
        let mut bytes = [20; 4 * 4 * 4];
        let mut canvas = Canvas {
            bytes: &mut bytes,
            width: 4,
            height: 4,
        };
        let image = Image {
            area: Rect::new(0, 0, 4, 4),
            width: 2,
            height: 1,
            pixels: [100, 0, 0, 128, 0, 100, 0, 128].into(),
        };
        // One column is outside the map. Only the two middle rows contain the image.
        canvas.image(Pixels::new((-1, 0).into(), (4, 4).into()), (4, 4), &image);
        let pixels = bytes.as_chunks::<4>().0;
        assert_eq!(pixels[0], [20; 4]);
        assert_eq!(pixels[4], [109, 9, 9, 20]);
        assert_eq!(pixels[5], [9, 109, 9, 20]);
        assert_eq!(pixels[7], [20; 4]);
        assert_eq!(pixels[12], [20; 4]);
    }
}
