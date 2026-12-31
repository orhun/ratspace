//! Encode the frame once. The clipboard and the saved file use identical bytes.
use super::{Clipboard, Message, Offer, State};
use crate::notifications::appearance::Kind;
use anyhow::{Context, Result};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use std::{io::Write, path::PathBuf, sync::Arc, thread};

pub(super) struct Encoded {
    png: Arc<[u8]>,
    path: Result<PathBuf>,
}

impl Clipboard {
    pub(in crate::compositor::state) fn screenshot_copy(&self) -> crate::api::server::CopyImage {
        let sender = self.sender.clone();
        let generation = self.generation;
        Box::new(move |png| {
            let _ = sender.send(Message::Png(generation, png));
        })
    }

    pub(in crate::compositor::state) fn saving_screenshot(&self) -> bool {
        self.saving_screenshot
    }

    pub(in crate::compositor::state) fn save_workflow(
        &mut self,
        render: impl FnOnce() -> Result<image::RgbaImage> + Send + 'static,
    ) -> Result<()> {
        let sender = self.sender.clone();
        let generation = self.generation;
        thread::Builder::new()
            .name("ratspace-workflow".into())
            .spawn(move || {
                let result = render().and_then(|rgba| {
                    let mut png = Vec::new();
                    PngEncoder::new(&mut png).write_image(
                        &rgba,
                        rgba.width(),
                        rgba.height(),
                        ExtendedColorType::Rgba8,
                    )?;
                    Ok(Encoded {
                        path: save(&png),
                        png: png.into(),
                    })
                });
                let _ = sender.send(Message::Screenshot(generation, result));
            })?;
        self.saving_screenshot = true;
        Ok(())
    }

    pub(in crate::compositor::state) fn save_screenshot(
        &mut self,
        pixels: MemoryRenderBuffer,
        width: u32,
        height: u32,
    ) -> Result<()> {
        let sender = self.sender.clone();
        let generation = self.generation;
        thread::Builder::new()
            .name("ratspace-screenshot".into())
            .spawn(move || {
                let result = encode(pixels, width, height);
                let _ = sender.send(Message::Screenshot(generation, result));
            })?;
        self.saving_screenshot = true;
        Ok(())
    }
}

fn encode(mut pixels: MemoryRenderBuffer, width: u32, height: u32) -> Result<Encoded> {
    let mut png = Vec::new();
    pixels.render().draw(|rgba| {
        PngEncoder::new(&mut png).write_image(rgba, width, height, ExtendedColorType::Rgba8)?;
        Ok::<_, image::ImageError>(vec![])
    })?;
    drop(pixels);
    Ok(Encoded {
        path: save(&png),
        png: png.into(),
    })
}

fn save(bytes: &[u8]) -> Result<PathBuf> {
    let dir = dirs::picture_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Pictures")))
        .context("No pictures directory")?
        .join("Screenshots");
    std::fs::create_dir_all(&dir)?;
    let mut file = tempfile::Builder::new()
        .prefix("Ratspace-")
        .suffix(".png")
        .tempfile_in(&dir)?;
    file.write_all(bytes)?;
    Ok(file.keep()?.1)
}

impl State {
    pub(in crate::compositor::state) fn copy_png(&mut self, png: Arc<[u8]>) {
        if self.exports_copies() {
            use super::{Destination, Input};
            if self.clipboard.viewer {
                if let Some(stream) =
                    self.viewer_clipboard_stream(crate::session::wire::Reply::WriteClipboard)
                {
                    self.clipboard.worker.transfer(
                        Input::Bytes(png.clone()),
                        Destination::Client(stream.into()),
                    );
                }
            } else {
                self.clipboard
                    .worker
                    .transfer(Input::Bytes(png.clone()), Destination::Host);
            }
        }
        self.offer(Offer::Png(png));
    }

    pub(super) fn finish_screenshot(&mut self, generation: u64, result: Result<Encoded>) {
        self.clipboard.saving_screenshot = false;
        let result = match result {
            Ok(encoded) => encoded,
            Err(e) => {
                self.notify(Kind::Warning, "Screenshot failed", e.to_string(), None);
                return;
            }
        };
        // A more recent copy always wins over a slow capture.
        let copy = self.clipboard.generation == generation && !self.detached();
        if copy {
            self.copy_png(result.png);
        }
        match result.path {
            Ok(path) => self.notify(
                Kind::Success,
                if copy {
                    "Screenshot saved and copied"
                } else {
                    "Screenshot saved"
                },
                path.to_string_lossy(),
                None,
            ),
            Err(error) => self.notify(
                Kind::Warning,
                if copy {
                    "Screenshot copied but not saved"
                } else {
                    "Screenshot failed"
                },
                error.to_string(),
                None,
            ),
        }
    }
}
