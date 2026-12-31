//! One-shot captures use the same physical pixels and region picker as screencasts.
use super::{Capture, PendingScreenshot, Rect, Source, State, source::Bounds};
use crate::{
    multiplexer::MultiplexerAction, notifications::appearance::Kind, portals::ScreenshotReply,
};
use anyhow::{Context, Result};

impl Capture {
    pub(in crate::compositor::state) fn taking_screenshot(&self) -> bool {
        self.screenshot.is_some()
    }
}

impl Source {
    pub(super) fn screenshot_rect(&self, state: &State) -> Option<Rect> {
        match self.bounds(state) {
            Bounds::Visible(rect) | Bounds::Clipped(rect) => Some(rect),
            Bounds::Hidden | Bounds::Gone => None,
        }
    }
}

impl State {
    pub(in crate::compositor::state) fn screenshot(&mut self, action: MultiplexerAction) {
        if self.detached()
            || self.cast.picker.is_some()
            || self.cast.taking_screenshot()
            || self.clipboard.saving_screenshot()
        {
            return;
        }
        let source = match action {
            MultiplexerAction::Screenshot => Source::Screen,
            MultiplexerAction::ScreenshotRegion => return self.pick_screenshot_region(),
            MultiplexerAction::ScreenshotPane => {
                let target = if self.space.visible && self.fullscreen.is_none() {
                    self.space
                        .focus
                        .clone()
                        .or_else(|| self.space.selected.clone())
                } else {
                    self.multiplexer
                        .as_ref()
                        .filter(|m| !m.active_tab_empty())
                        .map(|m| self.capture_target(m.active_pane_id()))
                };
                let Some(target) = target else {
                    self.notify(
                        Kind::Warning,
                        "No focused pane",
                        "Select a pane to capture",
                        None,
                    );
                    return;
                };
                Source::Pane(target)
            }
            _ => return,
        };
        self.cast.screenshot = Some(PendingScreenshot::Local(source));
        self.request_redraw();
    }

    // Wait for the first frame without the picker, outline or leader overlay.
    pub(super) fn capture_screenshot(&mut self, screenshot: PendingScreenshot) {
        match screenshot {
            PendingScreenshot::Local(source) => {
                if let Err(e) = self.save_frame(source) {
                    self.notify(Kind::Warning, "Screenshot failed", e.to_string(), None);
                }
            }
            PendingScreenshot::Portal { source, reply, .. } => {
                let result = match source.screenshot_rect(self) {
                    Some(rect) => match self.read_front_pixels(rect) {
                        Ok(image) => ScreenshotReply::Captured(image),
                        Err(error) => {
                            eprintln!("ratspace: screenshot capture: {error:#}");
                            ScreenshotReply::Failed
                        }
                    },
                    None => ScreenshotReply::Failed,
                };
                let _ = reply.try_send(result);
            }
        }
        self.request_redraw();
    }

    fn save_frame(&mut self, source: Source) -> Result<()> {
        let rect = source
            .screenshot_rect(self)
            .context("The selected area is no longer visible")?;
        let pixels = self
            .snapshot_region(rect)
            .context("Could not read the display")?;
        self.clipboard
            .save_screenshot(pixels, rect.size.w as u32, rect.size.h as u32)
    }
}
