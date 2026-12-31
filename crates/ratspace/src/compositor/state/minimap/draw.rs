mod preview;

use super::{Color, Minimap, Pixels, Preview, State};
use smithay::utils::Rectangle;

struct Canvas<'a> {
    bytes: &'a mut [u8],
    width: i32,
    height: i32,
}

impl Canvas<'_> {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, [r, g, b]: Color) {
        let pixel = [r, g, b, 255];
        let start = x.max(0);
        let end = (x + w).min(self.width);
        if start >= end {
            return;
        }
        for row in y.max(0)..(y + h).min(self.height) {
            let at = ((row * self.width + start) * 4) as usize;
            self.bytes[at..at + 4 * (end - start) as usize]
                .as_chunks_mut::<4>()
                .0
                .fill(pixel);
        }
    }

    // Tiny tab labels stay legible without another font atlas on the host.
    fn label(&mut self, number: usize, center: i32, unit: i32, color: Color) {
        const DIGITS: [[u8; 5]; 10] = [
            [7, 5, 5, 5, 7],
            [2, 6, 2, 2, 7],
            [7, 1, 7, 4, 7],
            [7, 1, 7, 1, 7],
            [5, 5, 7, 1, 1],
            [7, 4, 7, 1, 7],
            [7, 4, 7, 5, 7],
            [7, 1, 2, 2, 2],
            [7, 5, 7, 5, 7],
            [7, 5, 7, 1, 7],
        ];
        let label = number.to_string();
        let mut x = center - (label.len() as i32 * 4 - 1) * unit / 2;
        for digit in label.bytes() {
            for (row, bits) in DIGITS[usize::from(digit - b'0')].iter().enumerate() {
                for col in 0..3 {
                    if bits & (4 >> col) != 0 {
                        self.fill(
                            x + col * unit,
                            self.height - (6 - row as i32) * unit,
                            unit,
                            unit,
                            color,
                        );
                    }
                }
            }
            x += 4 * unit;
        }
    }
}

fn blend(a: Color, b: Color, percent: u16) -> Color {
    std::array::from_fn(|i| {
        ((u16::from(a[i]) * (100 - percent) + u16::from(b[i]) * percent) / 100) as u8
    })
}

impl Minimap {
    pub(super) fn paint(&mut self, state: &State, cfg: &spacebar::Settings, changed: &[usize]) {
        let scene = &self.scene;
        let (width, height) = (scene.frame.size.w, scene.frame.size.h);
        let unit = scene.unit;
        let a = &cfg.theme;
        let bg = spacebar::rgb(&a.background).expect("validated panel color");
        let muted = spacebar::rgb(&a.muted).expect("validated panel color");
        let accent = spacebar::rgb(&a.accent).expect("validated panel color");
        let _ = self.pixels.render().draw(|bytes| {
            let full = changed.is_empty();
            if full {
                bytes.fill(0);
            }
            let mut damage: Vec<Pixels> = Vec::new();
            let bounds = Pixels::from_size(scene.frame.size);
            let mut canvas = Canvas {
                bytes,
                width,
                height,
            };
            for (i, tile) in scene.tiles.iter().enumerate() {
                let r = tile.rect;
                let Some(clip) = r.intersection(bounds) else {
                    continue;
                };
                if !full {
                    // Repaint any higher tile covering the changed pixels.
                    if changed.binary_search(&i).is_err()
                        && !damage.iter().any(|d| d.overlaps(clip))
                    {
                        continue;
                    }
                    damage.push(clip);
                }
                let border = if tile.active {
                    blend(tile.color, [255; 3], 40)
                } else {
                    tile.color
                };
                canvas.fill(r.loc.x, r.loc.y, r.size.w, r.size.h, border);
                if tile.preview != Preview::Window
                    && let Some(inner) = tile.interior(unit)
                    && let Some(pane) = state.multiplexer.as_ref().and_then(|m| m.pane(tile.pane))
                    && let Some(renderer) = &state.terminal_renderer
                {
                    canvas.preview(inner, pane, &renderer.palette);
                } else if let Some(inner) = tile.interior(unit) {
                    canvas.fill(inner.loc.x, inner.loc.y, inner.size.w, inner.size.h, bg);
                }
            }
            if !full {
                return Ok::<_, std::convert::Infallible>(
                    damage
                        .into_iter()
                        .map(|r| {
                            Rectangle::new((r.loc.x, r.loc.y).into(), (r.size.w, r.size.h).into())
                        })
                        .collect(),
                );
            }
            for (i, tab) in scene.tabs.iter().enumerate() {
                let Some(x) = tab.center else { continue };
                let digit = unit + 1;
                let width = (tab.number.max(1).ilog10() as i32 * 4 + 5) * digit;
                canvas.fill(x - width / 2, height - 7 * digit, width, 7 * digit, bg);
                canvas.label(
                    tab.number,
                    x,
                    unit + 1,
                    if i == scene.active { accent } else { muted },
                );
            }
            Ok::<_, std::convert::Infallible>(vec![Rectangle::from_size((width, height).into())])
        });
    }
}

pub(super) fn jump_previews(
    pixels: &mut super::MemoryRenderBuffer,
    state: &State,
    frame: Pixels,
    tiles: &[super::Tile],
    cell: (i32, i32),
) {
    let _ = pixels.render().draw(|bytes| {
        let mut canvas = Canvas {
            bytes,
            width: frame.size.w,
            height: frame.size.h,
        };
        for tile in tiles {
            if tile.preview != Preview::Window
                && let Some(pane) = state.multiplexer.as_ref().and_then(|m| m.pane(tile.pane))
                && let Some(renderer) = &state.terminal_renderer
            {
                let mut inner = tile.rect;
                inner.loc.x += cell.0;
                inner.loc.y += cell.1;
                inner.size.w -= 2 * cell.0;
                inner.size.h -= 2 * cell.1;
                canvas.preview(inner, pane, &renderer.palette);
            }
        }
        Ok::<_, std::convert::Infallible>(vec![Rectangle::from_size(
            (frame.size.w, frame.size.h).into(),
        )])
    });
}
