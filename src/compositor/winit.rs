use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use anyhow::{Context, Result, anyhow};
use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        egl::EGLDevice,
        renderer::{
            ImportDma,
            damage::OutputDamageTracker,
            element::surface::WaylandSurfaceRenderElement,
            element::{Kind, memory::MemoryRenderBufferRenderElement},
            gles::GlesRenderer,
        },
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    desktop::space::{SpaceRenderElements, space_render_elements},
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Rectangle, Transform},
    wayland::dmabuf::{DmabufFeedbackBuilder, DmabufState},
};

use super::state::State;

smithay::backend::renderer::element::render_elements! {
    OutputElement<=GlesRenderer>;
    Terminal=MemoryRenderBufferRenderElement<GlesRenderer>,
    Space=SpaceRenderElements<GlesRenderer, WaylandSurfaceRenderElement<GlesRenderer>>,
}

const OUTPUT_NAME: &str = env!("CARGO_PKG_NAME");
const OUTPUT_REFRESH: i32 = 60_000;
const OUTPUT_CLEAR_COLOR: [f32; 4] = [0.04, 0.04, 0.04, 1.0];

/// Owns the initial size of Ratspace's nested Winit output.
pub(super) struct WinitOutput {
    size: (i32, i32),
    scale_factor: f64,
}

/// Creates the nested window, advertises its output, and renders its events.
impl WinitOutput {
    /// Initializes a Winit window and registers it with the compositor event loop.
    pub(super) fn init(
        event_loop: &mut EventLoop<'static, State>,
        state: &mut State,
    ) -> Result<Self> {
        let (mut backend, winit_events) = winit::init::<GlesRenderer>()
            .map_err(|error| anyhow!("initialize nested Winit output: {error:?}"))?;
        let size = backend.window_size();
        let scale_factor = backend.scale_factor();
        let dmabuf_formats: Vec<_> = backend.renderer().dmabuf_formats().into_iter().collect();
        let default_feedback =
            EGLDevice::device_for_display(backend.renderer().egl_context().display())
                .ok()
                .and_then(|device| device.try_get_render_node().ok().flatten())
                .and_then(|node| {
                    DmabufFeedbackBuilder::new(node.dev_id(), dmabuf_formats.clone())
                        .build()
                        .ok()
                });
        let mut dmabuf_state = DmabufState::new();
        if let Some(feedback) = default_feedback {
            dmabuf_state
                .create_global_with_default_feedback::<State>(&state.display_handle, &feedback);
        } else {
            dmabuf_state.create_global::<State>(&state.display_handle, dmabuf_formats);
        }
        let output = Self::create_output(state, size, scale_factor);
        let mut damage_tracker = OutputDamageTracker::from_output(&output);
        let render_output = output.clone();
        let backend = Rc::new(RefCell::new(backend));
        let dmabuf_backend = Rc::clone(&backend);
        state.install_dmabuf_support(
            dmabuf_state,
            Rc::new(move |dmabuf: &Dmabuf| {
                dmabuf_backend
                    .borrow_mut()
                    .renderer()
                    .import_dmabuf(dmabuf, None)
                    .is_ok()
            }),
        );
        let redraw_backend = Rc::clone(&backend);
        let pending_redraw = Rc::new(Cell::new(false));
        let deferred_redraw = Rc::clone(&pending_redraw);
        state.set_redraw_requester(Rc::new(move || {
            if let Ok(backend) = redraw_backend.try_borrow() {
                backend.window().request_redraw();
            } else {
                deferred_redraw.set(true);
            }
        }));

        event_loop
            .handle()
            .insert_source(winit_events, move |event, _, state| {
                let mut backend = backend.borrow_mut();
                Self::handle_event(
                    event,
                    state,
                    &mut backend,
                    &mut damage_tracker,
                    &render_output,
                );
                if pending_redraw.replace(false) {
                    backend.window().request_redraw();
                }
            })
            .map_err(|error| anyhow!("register Winit event source: {error:?}"))?;

        Ok(Self {
            size: (size.w, size.h),
            scale_factor,
        })
    }

    /// Returns the nested window's initial pixel dimensions.
    pub(super) fn size(&self) -> (i32, i32) {
        self.size
    }

    /// Returns the nested window's display scale factor.
    pub(super) fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    /// Registers an output global and maps it at the origin.
    fn create_output(
        state: &mut State,
        size: smithay::utils::Size<i32, smithay::utils::Physical>,
        scale_factor: f64,
    ) -> Output {
        let output = Output::new(
            OUTPUT_NAME.to_owned(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Ratspace".into(),
                model: "Winit".into(),
            },
        );
        output.create_global::<State>(&state.display_handle);
        let mode = Mode {
            size,
            refresh: OUTPUT_REFRESH,
        };
        output.change_current_state(
            Some(mode),
            Some(Transform::Flipped180),
            Some(Scale::Fractional(scale_factor)),
            Some((0, 0).into()),
        );
        output.set_preferred(mode);
        state.install_output(output.clone());
        output
    }

    /// Dispatches a Winit event to input handling, resize handling, or rendering.
    fn handle_event(
        event: WinitEvent,
        state: &mut State,
        backend: &mut WinitGraphicsBackend<GlesRenderer>,
        damage_tracker: &mut OutputDamageTracker,
        output: &Output,
    ) {
        match event {
            WinitEvent::Resized { size, scale_factor } => {
                if let Err(error) = state.set_output_size(size.w, size.h, scale_factor) {
                    state.stop_with_error(error.context("resize compositor output"));
                } else {
                    backend.window().request_redraw();
                }
            }
            WinitEvent::Input(event) => state.process_input_event(event),
            WinitEvent::Redraw => {
                if let Err(error) = Self::render_frame(backend, state, damage_tracker, output) {
                    state.stop_with_error(error.context("render compositor output"));
                }
            }
            WinitEvent::CloseRequested => state.loop_signal.stop(),
            WinitEvent::Focus(_) => {}
        }
    }

    /// Renders terminal and Wayland surfaces into the nested window.
    fn render_frame(
        backend: &mut WinitGraphicsBackend<GlesRenderer>,
        state: &mut State,
        damage_tracker: &mut OutputDamageTracker,
        output: &Output,
    ) -> Result<()> {
        // Query the age before binding because binding borrows the backend's renderer.
        let age = backend.buffer_age().unwrap_or(0);
        let damage = {
            let (renderer, mut framebuffer) = backend.bind().context("bind Winit framebuffer")?;
            let mut elements = Vec::new();
            // Smithay's output element list is front-to-back, so application surfaces come first.
            let space_elements = space_render_elements(renderer, [&state.space], output, 1.0)
                .context("render Wayland application surfaces")?;
            let terminal_element = if let Some(terminal) = state.terminal_renderer.as_mut() {
                let physical_size = output
                    .current_mode()
                    .context("output has no current mode")?
                    .size;
                let logical_size = state
                    .space
                    .output_geometry(output)
                    .context("output is not mapped in the desktop space")?
                    .size;
                // Map the physical pixel buffer onto the output's logical bounds.
                Some(OutputElement::Terminal(
                    MemoryRenderBufferRenderElement::from_buffer(
                        renderer,
                        (0.0, 0.0),
                        terminal.pixels(),
                        None,
                        Some(Rectangle::from_size(
                            (f64::from(physical_size.w), f64::from(physical_size.h)).into(),
                        )),
                        Some(logical_size),
                        Kind::Unspecified,
                    )
                    .context("upload terminal buffer")?,
                ))
            } else {
                None
            };
            // Render elements are front-to-back, so place the terminal first when it is on top.
            if state.terminal_on_top() {
                elements.extend(terminal_element);
                elements.extend(space_elements.into_iter().map(OutputElement::Space));
            } else {
                elements.extend(space_elements.into_iter().map(OutputElement::Space));
                elements.extend(terminal_element);
            }
            let rendered = damage_tracker
                .render_output(
                    renderer,
                    &mut framebuffer,
                    age,
                    &elements,
                    OUTPUT_CLEAR_COLOR,
                )
                .context("render compositor frame")?;
            rendered.damage.cloned()
        };
        if let Some(damage) = damage {
            backend
                .submit(Some(&damage))
                .context("submit Winit frame")?;
        }

        state.space.elements().for_each(|window| {
            window.send_frame(
                output,
                state.start_time.elapsed(),
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        });
        state.space.refresh();
        let _ = state.display_handle.flush_clients();
        Ok(())
    }
}
