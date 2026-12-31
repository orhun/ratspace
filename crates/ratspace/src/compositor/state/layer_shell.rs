//! Layer-shell surfaces for external panels, notifications and desktop widgets.

use smithay::{
    backend::renderer::{
        ImportAll,
        element::{AsRenderElements, surface::WaylandSurfaceRenderElement},
    },
    delegate_layer_shell,
    desktop::{LayerSurface, PopupKind, WindowSurfaceType, layer_map_for_output},
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        compositor::with_states,
        shell::wlr_layer::{
            KeyboardInteractivity, Layer, LayerSurface as WlrSurface, LayerSurfaceData,
            WlrLayerShellHandler, WlrLayerShellState,
        },
    },
};

use super::{ClientState, State};
use ratatui::layout::Rect;
use smithay::reexports::wayland_server::Resource;

delegate_layer_shell!(State);

impl WlrLayerShellHandler for State {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrSurface,
        requested: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let output = requested
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.output.clone());
        let Some(output) = output.filter(|output| self.output.as_ref() == Some(output)) else {
            surface.send_close();
            return;
        };
        if let Err(error) =
            layer_map_for_output(&output).map_layer(&LayerSurface::new(surface.clone(), namespace))
        {
            eprintln!("ratspace: cannot map layer surface: {error}");
            surface.send_close();
        }
        self.request_redraw();
    }

    fn layer_destroyed(&mut self, surface: WlrSurface) {
        if let Some(output) = &self.output {
            let mut map = layer_map_for_output(output);
            let layer = map
                .layers()
                .find(|layer| layer.layer_surface() == &surface)
                .cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        if self.layer_focus.as_ref() == Some(surface.wl_surface()) {
            self.restore_layer_focus();
        }
        self.refresh_layer_zone();
        self.update_exclusive_layer_focus();
        self.request_redraw();
    }
}

impl State {
    pub(super) fn commit_layer(&mut self, surface: &WlSurface) {
        self.popups.commit(surface);
        let Some(output) = self.output.clone() else {
            return;
        };
        let mut map = layer_map_for_output(&output);
        let layer = map
            .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
            .cloned();
        let changed_layer = layer.is_some();
        if let Some(layer) = layer {
            map.arrange();
            let initial = with_states(surface, |states| {
                states
                    .data_map
                    .get::<LayerSurfaceData>()
                    .is_some_and(|data| data.lock().unwrap().initial_configure_sent)
            });
            if !initial {
                layer.layer_surface().send_configure();
            }
        }
        drop(map);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface)
            && !popup.is_initial_configure_sent()
        {
            let _ = popup.send_configure();
        }
        if changed_layer {
            self.refresh_layer_zone();
            self.update_exclusive_layer_focus();
        }
    }

    // Keep the terminal, pointer projection and application layout on the
    // same physical cell grid. Only whole cells can be given to a PTY.
    pub(super) fn work_area(&self) -> Rect {
        let (cols, rows) = self.terminal_size();
        if self.fullscreen.is_some() {
            return Rect::new(0, 0, cols, rows);
        }
        let [left, mut top, right, mut bottom] = self.layer_insets;
        if self.legacy_persistent() && self.attachment.is_some() {
            match self.bar.position {
                crate::config::BarPosition::Top => top += self.panel_height(),
                crate::config::BarPosition::Bottom => bottom += self.panel_height(),
            }
        }
        let (cw, ch) = self.terminal_renderer.as_ref().unwrap().cell_pixel_size();
        let cells = |px: i32, size: usize| {
            (px.max(0) as usize).div_ceil(size).min(u16::MAX as usize) as u16
        };
        let x = cells(left, cw).min(cols.saturating_sub(1));
        let y = cells(top, ch).min(rows.saturating_sub(1));
        Rect::new(
            x,
            y,
            (cols - x).saturating_sub(cells(right, cw)).max(1),
            (rows - y).saturating_sub(cells(bottom, ch)).max(1),
        )
    }

    pub(super) fn popup_grid(&self) -> (u16, u16) {
        if self.space.visible {
            return self.terminal_size();
        }
        let area = self.work_area();
        (area.width, area.height)
    }

    pub(super) fn managed_layer(layer: &WlrSurface) -> bool {
        layer.wl_surface().client().is_some_and(|client| {
            client
                .get_data::<ClientState>()
                .is_some_and(|data| data.managed_panel)
        })
    }

    pub(super) fn layer_visible(&self, layer: &LayerSurface) -> bool {
        self.panel_visible() || !Self::managed_layer(layer.layer_surface())
    }

    fn layer_margins(&self) -> [i32; 4] {
        let Some(output) = self.output.as_ref() else {
            return [0; 4];
        };
        let mut map = layer_map_for_output(output);
        map.cleanup();
        if map.len() == 0 {
            // Reserve the first frame too, before the bundled client maps.
            let mut insets = [0; 4];
            if self.bar.visibility == crate::config::BarVisibility::Always
                && self.bar.panel.is_some()
                && self.status_provider.is_some()
            {
                insets[if self.bar.position == crate::config::BarPosition::Top {
                    1
                } else {
                    3
                }] = self.configured_panel_height();
            }
            return insets;
        }
        if self.bar.visibility != crate::config::BarVisibility::Always
            && map
                .layers()
                .all(|layer| Self::managed_layer(layer.layer_surface()))
        {
            return [0; 4];
        }
        let zone = map.non_exclusive_zone();
        let Some(mode) = output.current_mode() else {
            return [0; 4];
        };
        // LayerMap rounds fractional output dimensions. Space rounds up,
        // which would otherwise occasionally reserve an extra row or column.
        let size = output.current_transform().transform_size(
            mode.size
                .to_f64()
                .to_logical(output.current_scale().fractional_scale())
                .to_i32_round::<i32>(),
        );
        let scale = output.current_scale().fractional_scale();
        [
            zone.loc.x,
            zone.loc.y,
            size.w - zone.loc.x - zone.size.w,
            size.h - zone.loc.y - zone.size.h,
        ]
        .map(|px| (f64::from(px.max(0)) * scale).round() as i32)
    }

    fn refresh_layer_zone(&mut self) {
        // Preserve the last attached layout while the host runs headless.
        if self.detached() {
            return;
        }
        let margins = self.layer_margins();
        if self.layer_insets == margins {
            return;
        }
        self.layer_insets = margins;
        if self.terminal_renderer.is_none() {
            return;
        }
        self.pane_animations.clear();
        self.pending_pane_geometry = None;
        if let Err(error) = self.resize_terminal() {
            self.stop_with_error(error);
        }
        self.request_redraw();
    }

    pub(super) fn arrange_layers(&mut self) {
        if let Some(output) = &self.output {
            layer_map_for_output(output).arrange();
            self.layer_insets = self.layer_margins();
        }
    }

    pub(crate) fn render_layer_elements<R: ImportAll>(
        &self,
        renderer: &mut R,
        output: &Output,
        layers: &[Layer],
    ) -> Vec<WaylandSurfaceRenderElement<R>>
    where
        R::TextureId: Clone + 'static,
    {
        let map = layer_map_for_output(output);
        let scale = output.current_scale().fractional_scale();
        let mut elements = Vec::new();
        for kind in layers {
            for layer in map.layers_on(*kind).rev() {
                if !self.layer_visible(layer) {
                    continue;
                }
                let Some(geometry) = map.layer_geometry(layer) else {
                    continue;
                };
                let origin = geometry.loc - layer.bbox().loc;
                elements.extend(layer.render_elements(
                    renderer,
                    origin.to_physical_precise_round(scale),
                    scale.into(),
                    1.0,
                ));
            }
        }
        elements
    }

    pub(super) fn layer_at_pointer(
        &self,
        point: (f64, f64),
    ) -> Option<(WlSurface, Point<f64, Logical>, Option<WlSurface>)> {
        let output = self.output.as_ref()?;
        let map = layer_map_for_output(output);
        let point = Point::<f64, Logical>::from(point);
        for kind in [Layer::Overlay, Layer::Top] {
            for layer in map.layers_on(kind).rev() {
                // Spacebar displays the Snapshot mode label, but the drag owns the whole canvas.
                if !self.layer_visible(layer)
                    || (self.space.snapshots.is_some()
                        && Self::managed_layer(layer.layer_surface()))
                {
                    continue;
                }
                let Some(geometry) = map.layer_geometry(layer) else {
                    continue;
                };
                let origin = (geometry.loc - layer.bbox().loc).to_f64();
                if let Some((surface, offset)) =
                    layer.surface_under(point - origin, WindowSurfaceType::ALL)
                {
                    return Some((
                        surface,
                        origin + offset.to_f64(),
                        layer
                            .can_receive_keyboard_focus()
                            .then(|| layer.layer_surface().wl_surface().clone()),
                    ));
                }
            }
        }
        None
    }

    pub(super) fn focus_layer(&mut self, surface: WlSurface) {
        self.pending_hover = None;
        self.shell_key_repeat = None;
        self.release_popup_grab(Some(&surface));
        self.layer_focus = Some(surface.clone());
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        keyboard.set_focus(self, Some(surface), SERIAL_COUNTER.next_serial());
    }

    pub(super) fn restore_layer_focus(&mut self) {
        self.pending_hover = None;
        if self.layer_focus.take().is_some() {
            self.release_popup_grab(None);
            let keyboard = self.seat.get_keyboard().expect("keyboard was created");
            keyboard.set_focus(self, self.app_focus.clone(), SERIAL_COUNTER.next_serial());
        }
    }

    pub(super) fn exclusive_layer(&self) -> Option<WlSurface> {
        let map = layer_map_for_output(self.output.as_ref()?);
        [Layer::Overlay, Layer::Top].into_iter().find_map(|kind| {
            map.layers_on(kind).rev().find_map(|layer| {
                if !self.layer_visible(layer) {
                    return None;
                }
                let surface = layer.layer_surface().wl_surface();
                let interactive = with_states(surface, |states| {
                    states
                        .cached_state
                        .get::<smithay::wayland::shell::wlr_layer::LayerSurfaceCachedState>()
                        .current()
                        .keyboard_interactivity
                });
                (interactive == KeyboardInteractivity::Exclusive
                    && layer.bbox().size.w > 0
                    && layer.bbox().size.h > 0)
                    .then(|| surface.clone())
            })
        })
    }

    pub(super) fn update_exclusive_layer_focus(&mut self) {
        let Some(output) = &self.output else { return };
        let exclusive = self.exclusive_layer();
        if let Some(surface) = exclusive {
            if self.layer_focus.as_ref() != Some(&surface) {
                self.focus_layer(surface);
            }
        } else if self.layer_focus.as_ref().is_some_and(|surface| {
            let map = layer_map_for_output(output);
            map.layer_for_surface(surface, WindowSurfaceType::ALL)
                .is_none_or(|layer| {
                    let size = layer.bbox().size;
                    !layer.can_receive_keyboard_focus() || size.w <= 0 || size.h <= 0
                })
        }) {
            self.restore_layer_focus();
        }
    }
}
