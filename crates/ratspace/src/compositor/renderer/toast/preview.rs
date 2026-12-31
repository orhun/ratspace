//! Rasterize the draft locally in the component. No session or D-Bus traffic.
use super::{Kind, Notification, RatatuiSmithay, UiPalette, contrast, lines};
use crate::{
    compositor::palette::Palette,
    config::{Config, NotificationConfig},
};
use ratatui::prelude::*;
use ratspace_component::protocol::{Image, draw_image};
use std::time::Instant;

pub(crate) struct NotificationPreview {
    renderer: RatatuiSmithay,
    ui: UiPalette,
    background: [u8; 3],
    cell: (usize, usize),
    cached: Option<(NotificationConfig, Rect, Image)>,
}

impl NotificationPreview {
    pub fn new() -> anyhow::Result<Self> {
        Self::with_config(Config::load().or_else(|_| Config::builtin())?)
    }

    fn with_config(config: Config) -> anyhow::Result<Self> {
        let palette = Palette::new(&config.theme)?;
        let background = palette.background_rgb();
        let mut renderer = RatatuiSmithay::new(
            1,
            1,
            config.font.size,
            config.font.family,
            palette.foreground_rgb(),
            background,
        )?;
        renderer.set_background_alpha(0);
        let cell = renderer.cell_pixel_size();
        Ok(Self {
            renderer,
            cell,
            ui: UiPalette::new(&config.theme)?,
            background,
            cached: None,
        })
    }

    pub fn draw(&mut self, settings: NotificationConfig, area: Rect) -> anyhow::Result<()> {
        if let Some((old, rect, image)) = &self.cached
            && *old == settings
            && *rect == area
        {
            draw_image(image.clone());
            return Ok(());
        }
        let image = self.sample(&settings, area)?;
        draw_image(image.clone());
        self.cached = Some((settings, area, image));
        Ok(())
    }

    fn sample(&mut self, s: &NotificationConfig, area: Rect) -> anyhow::Result<Image> {
        self.renderer.set_font_size(f32::from(s.font_size))?;
        let (cw, ch) = self.renderer.cell_pixel_size();
        // Keep the preview within the component image budget even on large displays.
        let width = (usize::from(area.width) * self.cell.0).clamp(800, 1536);
        let height = (usize::from(area.height) * self.cell.1).clamp(224, 960);
        let margin = usize::from(s.margin);
        let cols = (width.saturating_sub(2 * margin) / cw).clamp(8, s.width.into()) as u16;
        let rows = (height.saturating_sub(2 * margin) / ch)
            .max(4 + usize::from(s.max_visible))
            .min((960 - 2 * margin) / ch);
        let now = Instant::now();
        let examples = [
            "All 28 tests passed.",
            "Compiled in 1.4s.",
            "Running tests…",
            "Dependencies ready.",
            "Checking sources…",
            "Workspace loaded.",
            "Branch updated.",
            "Build queued.",
        ];
        let messages: Vec<_> = examples
            .iter()
            .take(usize::from(s.max_visible))
            .map(|body| Notification {
                app: "Ratspace".into(),
                summary: "Build complete".into(),
                body: (*body).into(),
                kind: Kind::Success,
                ..Default::default()
            })
            .collect();
        let messages: Vec<_> = messages.iter().map(|m| (m, now)).collect();
        let mut banner = lines(&messages, cols, rows, &self.ui);
        if let Some(kind) = banner.kind {
            for (row, line) in banner
                .buffer
                .area
                .rows()
                .zip(&kind.sprite().frames[super::FRAMES - 1])
            {
                Line::from(line.as_str()).fg(kind.color()).render(
                    Rect::new(1, row.y, super::PULSE_WIDTH, 1),
                    &mut banner.buffer,
                );
            }
        }
        let w = usize::from(banner.buffer.area.width) * cw;
        let h = usize::from(banner.buffer.area.height) * ch;
        let mut pixels = super::raster(&mut self.renderer, &banner.buffer)?;
        contrast::backdrop(
            &mut pixels,
            (w as i32, h as i32),
            (cw, ch),
            banner.kind.is_some(),
            self.background,
        );
        // Keep the complete sample visible in short panes, even at the largest size.
        let width = width.max(w + 2 * margin);
        let height = height.max(h + 2 * margin);
        let offset = |space: usize, end: bool| {
            let pad = margin.min(space / 2);
            if end { space - pad } else { pad }
        };
        let x = offset(width - w, s.position.right());
        let y = offset(height - h, !s.position.top());
        let mut rgba = vec![0; width * height * 4];
        pixels.render().draw(|bytes| {
            for (i, row) in bytes.chunks_exact(w * 4).enumerate() {
                let start = ((y + i) * width + x) * 4;
                rgba[start..start + row.len()].copy_from_slice(row);
            }
            Ok::<_, std::convert::Infallible>(Vec::new())
        })?;
        Ok(Image {
            area,
            width: width as u16,
            height: height as u16,
            pixels: rgba.into(),
        })
    }
}

#[test]
fn artwork_and_text_share_a_feathered_backdrop() {
    let mut preview = NotificationPreview::with_config(Config::builtin().unwrap()).unwrap();
    let s = NotificationConfig {
        margin: 0,
        width: 30,
        ..Default::default()
    };
    let image = preview.sample(&s, Rect::new(0, 0, 50, 12)).unwrap();
    let (cw, ch) = preview.renderer.cell_pixel_size();
    let stride = image.width as usize;
    let x = stride - (stride / cw).min(usize::from(s.width)) * cw;
    let alpha = |col: usize, row: usize| image.pixels[(row * stride + x + col) * 4 + 3];
    assert_eq!(alpha(0, ch), 0);
    assert!(alpha(4 * cw, ch / 2) >= 240);
    assert!(alpha(10 * cw, ch) >= 240);
    assert!((cw..8 * cw).all(|x| alpha(x, ch) >= 240));
}
