//! Rasterize terminal cells and encode PNGs on the API worker.
use anyhow::{Context, Result, ensure};
use ratatui::buffer::Buffer;
use serde_json::Value;

pub(crate) enum Frame {
    Window(image::RgbaImage),
    Terminal {
        cells: Buffer,
        font: String,
        size: f32,
        fg: [u8; 3],
        bg: [u8; 3],
    },
}

impl Frame {
    pub(super) fn image(self) -> Result<image::RgbaImage> {
        let (cells, font, size, fg, bg) = match self {
            Self::Window(image) => return Ok(image),
            Self::Terminal {
                cells,
                font,
                size,
                fg,
                bg,
            } => (cells, font, size, fg, bg),
        };
        let mut renderer = ratatui_smithay::RatatuiSmithay::new(1, 1, size, font, fg, bg)?;
        let (w, h) = renderer.cell_pixel_size();
        let width = w * usize::from(cells.area.width);
        let height = h * usize::from(cells.area.height);
        ensure!(
            width * height <= 16_777_216 && width <= 16384 && height <= 16384,
            "Terminal image too large"
        );
        renderer.resize(width as i32, height as i32);
        renderer.draw(&cells, &(0..cells.area.height).collect::<Vec<_>>(), None)?;
        let mut image = None;
        let _ = renderer.pixels().clone().render().draw(|bytes| {
            image = image::RgbaImage::from_raw(width as u32, height as u32, bytes.to_owned());
            Ok::<_, std::convert::Infallible>(Vec::new())
        });
        image.context("Invalid terminal framebuffer")
    }
}

// Encoding and disk I/O run on the calling client's worker, never the display loop.
pub(crate) fn save_png(image: &image::RgbaImage, prefix: &str) -> Result<std::path::PathBuf> {
    let dir = dirs::cache_dir()
        .context("no cache directory")?
        .join("ratspace/captures");
    std::fs::create_dir_all(&dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(".png")
        .tempfile_in(dir)?;
    image.write_to(&mut file, image::ImageFormat::Png)?;
    let (_, path) = file.keep()?;
    Ok(path)
}

pub(crate) fn save_capture(image: image::RgbaImage) -> Result<Value> {
    let path = save_png(&image, "window-")?;
    Ok(serde_json::json!({"path":path,"width":image.width(),"height":image.height()}))
}
