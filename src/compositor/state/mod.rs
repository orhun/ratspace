use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use anyhow::{Context, Result, anyhow};
use smithay::{
    backend::allocator::dmabuf::Dmabuf,
    backend::renderer::element::memory::MemoryRenderBuffer,
    desktop::{Space, Window},
    input::{Seat, SeatState},
    output::Output,
    reexports::{
        calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic},
        wayland_server::{Display, DisplayHandle, protocol::wl_surface::WlSurface},
    },
    utils::{Logical, Size},
    wayland::{
        compositor::CompositorState, dmabuf::DmabufState, output::OutputManagerState,
        selection::data_device::DataDeviceState, shell::xdg::XdgShellState, shm::ShmState,
        socket::ListeningSocketSource, viewporter::ViewporterState,
    },
};

use crate::{
    config::Config,
    multiplexer::{Multiplexer, PaneId},
};

use super::{input as compositor_input, pane_style::PaneStyle, renderer::TerminalRenderer};

mod focus;
mod handlers;
mod panes;
mod xdg_shell;

use self::handlers::ClientState;

pub(crate) type DmabufImporter = Rc<dyn Fn(&Dmabuf) -> bool>;

/// Holds Wayland protocol state and the terminal panes shown on the output.
pub(crate) struct State {
    /// Socket name passed to the shell for Wayland client connections.
    pub(super) socket_name: OsString,
    /// Handle for publishing globals and managing connected clients.
    display_handle: DisplayHandle,
    /// Signal used to stop the compositor event loop.
    loop_signal: smithay::reexports::calloop::LoopSignal,
    /// Time origin used for Wayland frame callbacks.
    start_time: Instant,
    /// Current output dimensions in physical pixels.
    output_size: (i32, i32),
    /// Wayland output advertised to connected clients.
    output: Option<smithay::output::Output>,
    /// State and globals for wl_compositor and wl_surface.
    compositor_state: CompositorState,
    /// State and globals for shared-memory client buffers.
    shm_state: ShmState,
    /// State and globals for DMA-BUF client buffers.
    dmabuf_state: Option<DmabufState>,
    /// Imports client DMA-BUFs into the active output renderer.
    dmabuf_importer: Option<DmabufImporter>,
    /// State and global for Wayland clipboard and drag-and-drop devices.
    data_device_state: DataDeviceState,
    /// Keeps wl_output globals alive for the display lifetime.
    _output_manager_state: OutputManagerState,
    /// State for the Wayland keyboard seat.
    seat_state: SeatState<State>,
    /// Wayland seat advertised to clients.
    seat: Seat<State>,
    /// XDG shell global used by native Wayland application windows.
    xdg_shell_state: XdgShellState,
    /// Keeps the wp_viewporter global alive for the display lifetime.
    _viewporter_state: ViewporterState,
    /// Surface space containing application windows above the terminal.
    space: Space<Window>,
    /// Associates each application window with the pane active when it opened.
    window_panes: Vec<(WlSurface, PaneId)>,
    /// Current application keyboard focus, or none while typing into the shell.
    app_focus: Option<WlSurface>,
    /// Whether terminal cells render in front of application surfaces.
    terminal_on_top: bool,
    /// Tracks consumed shortcut presses so their releases do not leak to a newly focused app.
    suppressed_keys: HashSet<smithay::backend::input::Keycode>,
    /// Callback that requests a frame from the host window.
    redraw_requester: Option<Rc<dyn Fn()>>,
    /// Validated keyboard bindings for shell pane actions.
    multiplexer_bindings: Vec<compositor_input::KeyBinding>,
    /// Pane styling shared by terminal rendering and geometry calculations.
    pub(super) pane_style: PaneStyle,
    /// Environment variables passed to every shell pane.
    environment: HashMap<String, String>,
    /// Multiplexer receiving PTY output and keyboard input.
    pub(super) multiplexer: Option<Multiplexer>,
    /// Pixel renderer for the shell's terminal cells.
    pub(super) terminal_renderer: Option<TerminalRenderer>,
    /// Whether every shell PTY closed and caused the event loop to stop.
    pub(super) shell_closed: bool,
    /// First compositor or shell error raised by an event callback.
    pub(super) failure: Option<anyhow::Error>,
}

/// Creates Wayland globals and routes output, input, and shell events.
impl State {
    /// Builds the protocol state, client socket, and display event source.
    pub(super) fn new(
        event_loop: &mut EventLoop<'static, Self>,
        display: Display<Self>,
        config: &Config,
    ) -> Result<Self> {
        let multiplexer_bindings =
            compositor_input::resolve_multiplexer_bindings(&config.multiplexer.bindings.keys)
                .context("load multiplexer key bindings")?;
        let pane_style = PaneStyle::new(&config.compositor.style)?;
        let display_handle = display.handle();
        let compositor_state = CompositorState::new::<Self>(&display_handle);
        let shm_state = ShmState::new::<Self>(&display_handle, vec![]);
        let data_device_state = DataDeviceState::new::<Self>(&display_handle);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&display_handle);
        let xdg_shell_state = XdgShellState::new::<Self>(&display_handle);
        let viewporter_state = ViewporterState::new::<Self>(&display_handle);

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&display_handle, "ratspace");
        seat.add_keyboard(Default::default(), 200, 25)
            .context("create Wayland keyboard")?;

        let listening_socket =
            ListeningSocketSource::new_auto().context("create Wayland listening socket")?;
        let socket_name = listening_socket.socket_name().to_os_string();
        event_loop
            .handle()
            .insert_source(listening_socket, |stream, _, state| {
                if let Err(error) = state
                    .display_handle
                    .insert_client(stream, Arc::new(ClientState::default()))
                {
                    state.stop_with_error(anyhow!("accept Wayland client: {error}"));
                }
            })
            .map_err(|error| anyhow!("register Wayland listener: {error:?}"))?;
        event_loop
            .handle()
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // This event source owns the display for the compositor lifetime.
                    unsafe { display.get_mut().dispatch_clients(state)? };
                    Ok(PostAction::Continue)
                },
            )
            .context("register Wayland display")?;

        Ok(Self {
            socket_name,
            display_handle,
            loop_signal: event_loop.get_signal(),
            start_time: Instant::now(),
            output_size: (1, 1),
            output: None,
            compositor_state,
            shm_state,
            dmabuf_state: None,
            dmabuf_importer: None,
            data_device_state,
            _output_manager_state: output_manager_state,
            seat_state,
            seat,
            xdg_shell_state,
            _viewporter_state: viewporter_state,
            space: Space::default(),
            window_panes: Vec::new(),
            app_focus: None,
            terminal_on_top: false,
            suppressed_keys: HashSet::new(),
            redraw_requester: None,
            multiplexer_bindings,
            pane_style,
            environment: config.env.clone(),
            multiplexer: None,
            terminal_renderer: None,
            shell_closed: false,
            failure: None,
        })
    }

    /// Returns the terminal cell dimensions for the current output.
    pub(super) fn terminal_size(&self) -> (u16, u16) {
        self.terminal_renderer
            .as_ref()
            .map(TerminalRenderer::cell_size)
            .expect("terminal renderer initialized with compositor output")
    }

    /// Indicates whether the terminal should cover application surfaces.
    pub(crate) fn terminal_on_top(&self) -> bool {
        self.terminal_on_top
    }

    /// Resizes the output and updates the terminal and shell dimensions.
    pub(crate) fn set_output_size(
        &mut self,
        width: i32,
        height: i32,
        scale_factor: f64,
    ) -> Result<()> {
        self.output_size = (width.max(1), height.max(1));
        if let Some(output) = &self.output {
            output.change_current_state(
                Some(smithay::output::Mode {
                    size: self.output_size.into(),
                    refresh: 60_000,
                }),
                None,
                Some(smithay::output::Scale::Fractional(scale_factor)),
                None,
            );
        }
        if let Some(renderer) = &mut self.terminal_renderer {
            renderer.resize(self.output_size.0, self.output_size.1);
            self.resize_terminal()?;
        }
        self.space.refresh();
        Ok(())
    }

    /// Registers the output and maps it into the desktop space.
    pub(crate) fn install_output(&mut self, output: Output) {
        self.space.map_output(&output, (0, 0));
        self.output = Some(output);
        self.space.refresh();
    }

    /// Installs DMA-BUF protocol state and the renderer used to validate imports.
    pub(crate) fn install_dmabuf_support(
        &mut self,
        dmabuf_state: DmabufState,
        importer: DmabufImporter,
    ) {
        self.dmabuf_state = Some(dmabuf_state);
        self.dmabuf_importer = Some(importer);
    }

    /// Advertises shared-memory formats supported by the active renderer.
    pub(crate) fn update_shm_formats(
        &mut self,
        formats: impl IntoIterator<Item = smithay::reexports::wayland_server::protocol::wl_shm::Format>,
    ) {
        self.shm_state.update_formats(formats);
    }

    /// Stores the host-window callback used to schedule a compositor frame.
    pub(crate) fn set_redraw_requester(&mut self, requester: Rc<dyn Fn()>) {
        self.redraw_requester = Some(requester);
    }

    /// Requests a frame from the host window when terminal or surface content changes.
    pub(super) fn request_redraw(&self) {
        if let Some(requester) = &self.redraw_requester {
            requester();
        }
    }

    /// Sends an error to the event loop and stops further processing.
    pub(crate) fn stop_with_error(&mut self, error: anyhow::Error) {
        if self.failure.is_none() {
            self.failure = Some(error);
        }
        self.loop_signal.stop();
    }

    /// Returns the Wayland display handle used to publish backend globals.
    pub(crate) fn display_handle(&self) -> &DisplayHandle {
        &self.display_handle
    }

    /// Returns the mapped application windows for backend rendering.
    pub(crate) fn space(&self) -> &Space<Window> {
        &self.space
    }

    /// Returns the terminal's Smithay memory buffer when terminal rendering is ready.
    pub(crate) fn terminal_pixels(&self) -> Option<&MemoryRenderBuffer> {
        self.terminal_renderer
            .as_ref()
            .map(TerminalRenderer::pixels)
    }

    /// Returns the logical size of an output mapped into the compositor space.
    pub(crate) fn output_geometry_size(&self, output: &Output) -> Option<Size<i32, Logical>> {
        self.space
            .output_geometry(output)
            .map(|geometry| geometry.size)
    }

    /// Completes frame callbacks and flushes Wayland clients after presenting output.
    pub(crate) fn send_frame_callbacks(&mut self, output: &Output) {
        for window in self.space.elements() {
            window.send_frame(
                output,
                self.start_time.elapsed(),
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
        self.space.refresh();
        let _ = self.display_handle.flush_clients();
    }

    /// Stops the compositor event loop when the host output closes.
    pub(crate) fn stop(&self) {
        self.loop_signal.stop();
    }
}
