//! Compose a bounded, zoom-independent image of the selected workflow.
//! Capture app buffers on the renderer thread. Text, resampling, PNG and
//! filesystem work run on the screenshot worker.
use super::{PaneId, State, Target, camera::connected};
use crate::api::server::Frame;
use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage, imageops};
use ratatui::layout::Rect;

struct Tile {
    area: Rect,
    frame: Frame,
}

impl State {
    pub(super) fn export_workflow(&mut self, root: PaneId) -> Result<()> {
        ensure!(
            !self.clipboard.saving_screenshot(),
            "Screenshot already in progress"
        );
        let mux = self.multiplexer.as_ref().context("No workspace")?;
        let mut group = connected(root, mux.panes().flat_map(|(id, p)| p.links(id)));
        if self.space.in_marquee(root) {
            group.extend(self.space.marquee.panes.iter().copied());
        } else if let Some(frame) = self.space.frames.iter().find(|f| f.panes.contains(&root)) {
            group.extend(frame.panes.iter().copied());
        }
        let bounds = self
            .space
            .snapshot_bounds(group.iter().copied())
            .context("Empty workflow")?;
        let w = (bounds.right - bounds.left + 1) as f64;
        let h = (bounds.bottom - bounds.top + 1) as f64;
        let scale = (20_f64)
            .min(8192. / w)
            .min(4096. / (h * 2.))
            .min((16_000_000. / (w * h * 2.)).sqrt());
        ensure!(scale >= 1., "Move the panes closer together");
        let size = ((w * scale).ceil() as u32, (h * scale * 2.).ceil() as u32);
        let mut plan = Vec::new();
        let mut cells = 0;
        for item in &self.space.items {
            let Target::Terminal(id) = item.target else {
                continue;
            };
            if !group.contains(&id) || self.private_pane(id) {
                continue;
            }
            let x = (item.x.floor() - self.space.x.floor() - bounds.left as f64) * scale;
            let y = (item.y.floor() - self.space.y.floor() - bounds.top as f64) * scale * 2.;
            let area = Rect::new(
                x.round() as u16,
                y.round() as u16,
                (f64::from(item.width) * scale) as u16,
                (f64::from(item.height) * scale * 2.) as u16,
            );
            cells += usize::from(item.width) * usize::from(item.height);
            ensure!(
                cells <= 160_000 && plan.len() < 32,
                "Select a smaller workflow"
            );
            plan.push((id, area));
        }
        ensure!(!plan.is_empty(), "No panes available for capture");
        let mut tiles = Vec::with_capacity(plan.len());
        let mut bytes = 0;
        let mut grids = 0;
        for (id, area) in plan {
            let frame = if let Some(app) = self.visible_app(id).cloned() {
                let image = self.export_window(&app)?;
                bytes += image.as_raw().len();
                ensure!(bytes <= 64 * 1024 * 1024, "Too many large windows");
                Frame::Window(image)
            } else {
                let pane = self
                    .multiplexer
                    .as_ref()
                    .and_then(|m| m.pane(id))
                    .context("Pane closed")?;
                let (w, h) = pane.size();
                grids += usize::from(w) * usize::from(h);
                ensure!(grids <= 160_000, "Pane grid too large");
                self.terminal_renderer
                    .as_ref()
                    .context("Missing renderer")?
                    .pane_frame(pane, self.space.mux_font_size.clamp(18., 36.))
            };
            tiles.push(Tile { area, frame });
        }
        self.clipboard.save_workflow(move || compose(size, tiles))
    }
}

fn compose((w, h): (u32, u32), tiles: Vec<Tile>) -> Result<RgbaImage> {
    let mut out = RgbaImage::from_pixel(w, h, Rgba([12, 18, 31, 255]));
    for Tile { area, frame } in tiles {
        let (x, y, w, h) = (
            area.x as u32,
            area.y as u32,
            area.width as u32,
            area.height as u32,
        );
        let image = frame.image()?;
        ensure!(
            w > 2 && h > 2 && image.width() > 0 && image.height() > 0,
            "Empty pane"
        );
        let scale = ((w - 2) as f64 / f64::from(image.width()))
            .min((h - 2) as f64 / f64::from(image.height()));
        let target = imageops::resize(
            &image,
            (f64::from(image.width()) * scale).round().max(1.) as u32,
            (f64::from(image.height()) * scale).round().max(1.) as u32,
            imageops::FilterType::Triangle,
        );
        let border = Rgba([109, 133, 164, 255]);
        ensure!(
            x + w <= out.width() && y + h <= out.height(),
            "Invalid pane bounds"
        );
        for u in x..x + w {
            out.put_pixel(u, y, border);
            out.put_pixel(u, y + h - 1, border);
        }
        for v in y..y + h {
            out.put_pixel(x, v, border);
            out.put_pixel(x + w - 1, v, border);
        }
        imageops::overlay(
            &mut out,
            &target,
            (x + (w - target.width()) / 2).into(),
            (y + (h - target.height()) / 2).into(),
        );
    }
    Ok(out)
}

#[test]
fn distant_tiles_keep_relative_positions() {
    let tile = |x| Tile {
        area: Rect::new(x, 2, 12, 12),
        frame: Frame::Window(RgbaImage::from_pixel(8, 8, Rgba([240, 55, 180, 255]))),
    };
    let out = compose((512, 20), vec![tile(2), tile(494)]).unwrap();
    assert_eq!(out[(6, 6)], out[(500, 6)]);
    assert_ne!(out[(6, 6)], out[(300, 6)]);
}
