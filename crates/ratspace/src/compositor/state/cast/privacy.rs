//! Masks describe the presented buffer, not the next camera position. A
//! delayed screencopy request must always use the geometry of its source.
use super::{Rect, Source, State, source::Bounds};
use crate::multiplexer::PaneId;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;

impl State {
    pub(in crate::compositor::state) fn private_pane(&self, id: PaneId) -> bool {
        self.cast.private.contains(&id)
    }

    pub(in crate::compositor::state) fn toggle_privacy(&mut self, id: PaneId) {
        if !self.cast.private.remove(&id) {
            self.cast.private.insert(id);
            // The front slot might precede the action by a frame.
            self.cast.masks.clear();
            self.cast
                .masks
                .push(Rect::from_size(self.output_size.into()));
        }
        self.request_redraw();
    }

    pub(in crate::compositor::state) fn presented_masks(&mut self) {
        self.cast.masks.clear();
        if self.cast.private.is_empty() {
            return;
        }
        let screen = Rect::from_size(self.output_size.into());
        // During interpolated transforms, previews and close animations the
        // old position can still be sampled. Shield the whole transition.
        if self.tab_transition.is_some()
            || self.space.transition.is_some()
            || self.fullscreen_zoom.is_some()
            || self.window_fade.is_some()
            || !self.pane_animations.is_empty()
            || self.floating_exit.is_some()
            || !self.space.exits.is_empty()
            || !self.space.terminal_entrances.is_empty()
            || self.minimap_overlay().is_some()
            || self.gravity.is_some()
            || self.jump.is_some()
        {
            self.cast.masks.push(screen);
            return;
        }
        self.cast.private.retain(|id| {
            self.multiplexer
                .as_ref()
                .is_some_and(|mux| mux.pane(*id).is_some_and(|p| p.is_open()))
        });
        for &id in &self.cast.private {
            if let Bounds::Visible(mut rect) | Bounds::Clipped(mut rect) =
                Source::Pane(self.capture_target(id)).bounds(self)
            {
                rect.loc.x -= 3;
                rect.loc.y -= 3;
                rect.size.w += 6;
                rect.size.h += 6;
                self.cast.masks.push(rect);
            }
        }
    }

    pub(in crate::compositor::state) fn snapshot_region(
        &self,
        rect: Rect,
    ) -> Option<MemoryRenderBuffer> {
        let mut pixels = self.front_region(rect)?;
        if !self.cast.masks.is_empty() {
            let _ = pixels.render().draw::<_, ()>(|bytes| {
                for clip in clips(rect, &self.cast.masks) {
                    for y in clip.loc.y..clip.loc.y + clip.size.h {
                        let i = 4 * (y * rect.size.w + clip.loc.x) as usize;
                        bytes[i..i + 4 * clip.size.w as usize]
                            .as_chunks_mut::<4>()
                            .0
                            .fill([17, 24, 39, 255]);
                    }
                }
                Ok(vec![smithay::utils::Rectangle::from_size(
                    (rect.size.w, rect.size.h).into(),
                )])
            });
        }
        Some(pixels)
    }
}

pub(super) fn clips(rect: Rect, masks: &[Rect]) -> impl Iterator<Item = Rect> + '_ {
    masks.iter().filter_map(move |mask| {
        let mut r = rect.intersection(*mask)?;
        r.loc -= rect.loc;
        (!r.is_empty()).then_some(r)
    })
}

#[test]
fn masks_clip_to_crop_origin() {
    let crop = Rect::new((120, 40).into(), (300, 100).into());
    let masks = [
        Rect::new((40, 60).into(), (120, 100).into()),
        Rect::new((500, 0).into(), (200, 100).into()),
    ];
    assert_eq!(
        clips(crop, &masks).collect::<Vec<_>>(),
        [Rect::new((0, 20).into(), (40, 80).into())]
    );
}
