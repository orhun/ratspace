//! Reuse imported Wayland surfaces at thumbnail scale, without GPU readback.
use super::super::{PaneWindowRenderElement, xdg_shell::window_for_surface};
use super::{Pixels, Preview, State};
use smithay::{
    backend::renderer::{
        ImportAll, Renderer,
        element::{
            AsRenderElements,
            surface::WaylandSurfaceRenderElement,
            utils::{
                ConstrainAlign, ConstrainScaleBehavior, CropRenderElement,
                constrain_as_render_elements,
            },
        },
    },
    desktop::Window,
    utils::Scale,
};

impl State {
    pub(crate) fn minimap_windows<R>(
        &self,
        renderer: &mut R,
        output_scale: f64,
        opacity: f32,
    ) -> Vec<PaneWindowRenderElement<R>>
    where
        R: Renderer + ImportAll,
        R::TextureId: Clone + 'static,
        Window: AsRenderElements<R, RenderElement = WaylandSurfaceRenderElement<R>>,
    {
        let mut elements = Vec::new();
        let (tiles, frame, unit) = if let Some(jump) = &self.jump {
            (
                &jump.tiles,
                jump.frame,
                jump.renderer.cell_pixel_size().1 as i32,
            )
        } else if let Some(map) = &self.minimap {
            (&map.scene.tiles, map.scene.frame, map.scene.unit)
        } else {
            return elements;
        };
        let scale = Scale::from(output_scale);
        for (i, tile) in tiles.iter().enumerate().rev() {
            if tile.preview != Preview::Window {
                continue;
            }
            let Some(window) = self
                .visible_app(tile.pane)
                .and_then(|surface| window_for_surface(&self.desktop, surface))
            else {
                continue;
            };
            let bounds = window.geometry().to_physical_precise_round(scale);
            let Some(mut target) = tile.interior(unit) else {
                continue;
            };
            target.loc += frame.loc;
            let Some(clip) = target.intersection(frame) else {
                continue;
            };
            if bounds.is_empty() {
                continue;
            }
            // App elements sit above the map texture. Cut out every tile
            // in front of this one, including its border.
            let above = tiles[i + 1..]
                .iter()
                .map(|t| Pixels::new(t.rect.loc + frame.loc, t.rect.size));
            for region in Pixels::subtract_rects_many_in_place(vec![clip], above) {
                let surfaces = constrain_as_render_elements::<R, Window, CropRenderElement<_>>(
                    window,
                    renderer,
                    target.loc - bounds.loc,
                    opacity,
                    target,
                    bounds,
                    ConstrainScaleBehavior::Fit,
                    ConstrainAlign::CENTER,
                    scale,
                );
                elements.extend(
                    surfaces.into_iter().filter_map(|element| {
                        CropRenderElement::from_element(element, scale, region)
                    }),
                );
            }
        }
        elements
    }
}
