//! Rasterize pane contents and encode PNGs on the API worker.
use anyhow::{Context, Result, ensure};
use ratatui::buffer::Buffer;
use ratspace_component::protocol::Image;
use serde_json::Value;
use std::{io::Write, sync::Arc};

pub(crate) enum Frame {
    Window(image::RgbaImage),
    Pane {
        cells: Buffer,
        overlay: Option<Image>,
        font: String,
        size: f32,
        fg: [u8; 3],
        bg: [u8; 3],
    },
}

impl Frame {
    pub(super) fn image(self) -> Result<image::RgbaImage> {
        let (cells, overlay, font, size, fg, bg) = match self {
            Self::Window(image) => return Ok(image),
            Self::Pane {
                cells,
                overlay,
                font,
                size,
                fg,
                bg,
            } => (cells, overlay, font, size, fg, bg),
        };
        let mut renderer = ratatui_smithay::RatatuiSmithay::new(1, 1, size, font, fg, bg)?;
        let (w, h) = renderer.cell_pixel_size();
        let width = w * usize::from(cells.area.width);
        let height = h * usize::from(cells.area.height);
        ensure!(
            width * height <= 16_777_216 && width <= 16384 && height <= 16384,
            "Pane image too large"
        );
        renderer.resize(width as i32, height as i32);
        renderer.draw(&cells, &(0..cells.area.height).collect::<Vec<_>>(), None)?;
        let mut image = None;
        let _ = renderer.pixels().clone().render().draw(|bytes| {
            image = image::RgbaImage::from_raw(width as u32, height as u32, bytes.to_owned());
            Ok::<_, std::convert::Infallible>(Vec::new())
        });
        let mut image = image.context("Invalid pane framebuffer")?;
        if let Some(overlay) = overlay {
            draw_image(&mut image, &overlay, (w, h))?;
        }
        Ok(image)
    }
}

/// The component protocol carries a separate premultiplied RGBA layer.
fn draw_image(frame: &mut image::RgbaImage, im: &Image, cell: (usize, usize)) -> Result<()> {
    let (cw, ch) = (cell.0 as u32, cell.1 as u32);
    let area = im.area;
    ensure!(
        !area.is_empty()
            && u32::from(area.right()) * cw <= frame.width()
            && u32::from(area.bottom()) * ch <= frame.height(),
        "Component image outside pane"
    );
    let (w, h) = (i32::from(area.width), i32::from(area.height));
    let (iw, ih) = crate::components::fit_image(im, (w, h), cell);
    let left = (i32::from(area.x) + (w - iw) / 2) as u32 * cw;
    let top = (i32::from(area.y) + (h - ih) / 2) as u32 * ch;
    let source = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(
        u32::from(im.width),
        u32::from(im.height),
        &*im.pixels,
    )
    .context("Invalid component image")?;
    let scaled = image::imageops::resize(
        &source,
        iw as u32 * cw,
        ih as u32 * ch,
        image::imageops::FilterType::Triangle,
    );
    for (x, y, src) in scaled.enumerate_pixels() {
        let dst = frame.get_pixel_mut(left + x, top + y);
        let remaining = 255 - u16::from(src[3]);
        for (out, &channel) in dst.0.iter_mut().zip(&src.0) {
            *out = channel.saturating_add(((u16::from(*out) * remaining + 127) / 255) as u8);
        }
    }
    Ok(())
}

// Encoding and disk I/O run on the calling client's worker, never the display loop.
pub(crate) fn save_capture(image: image::RgbaImage) -> Result<Value> {
    save_with_clipboard(image, None)
}

pub(super) fn save_with_clipboard(
    image: image::RgbaImage,
    copy: Option<super::CopyImage>,
) -> Result<Value> {
    let path = save_png(&image, "window-", copy)?;
    Ok(serde_json::json!({"path":path,"width":image.width(),"height":image.height()}))
}

pub(crate) fn save_png(
    image: &image::RgbaImage,
    prefix: &str,
    copy: Option<super::CopyImage>,
) -> Result<std::path::PathBuf> {
    let dir = dirs::cache_dir()
        .context("no cache directory")?
        .join("ratspace/captures");
    std::fs::create_dir_all(&dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(".png")
        .tempfile_in(dir)?;
    if let Some(copy) = copy {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png)?;
        let bytes: Arc<[u8]> = bytes.into_inner().into();
        copy(bytes.clone());
        file.write_all(&bytes)?;
    } else {
        image.write_to(&mut file, image::ImageFormat::Png)?;
    }
    let (_, path) = file.keep()?;
    Ok(path)
}
