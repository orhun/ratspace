use std::{
    collections::HashMap,
    ffi::OsString,
    rc::Rc,
    sync::{Arc, mpsc::Receiver},
    time::Instant,
};

use anyhow::{Context, Result, anyhow};
use smithay::{
    delegate_compositor, delegate_data_device, delegate_output, delegate_seat, delegate_shm,
    delegate_xdg_shell,
    desktop::{Space, Window},
    input::{Seat, SeatHandler, SeatState},
    reexports::{
        calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic},
        wayland_server::{
            Client, Display, DisplayHandle, Resource,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer, wl_output::WlOutput, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER, Size},
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        output::{OutputHandler, OutputManagerState},
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
    },
};

use crate::shell::{ShellReport, ShellReportEvent};
use crate::terminal::{
    Terminal, input,
    pty::{OutputPoll, PtySession},
};

use super::{input as compositor_input, terminal::TerminalRenderer};

/// Holds Wayland protocol state and the shell terminal shown on the output.
pub(super) struct State {
    /// Socket name passed to the shell for Wayland client connections.
    pub(super) socket_name: OsString,
    /// Handle for publishing globals and managing connected clients.
    pub(super) display_handle: DisplayHandle,
    /// Signal used to stop the compositor event loop.
    pub(super) loop_signal: smithay::reexports::calloop::LoopSignal,
    /// Time origin used for Wayland frame callbacks.
    pub(super) start_time: Instant,
    /// Current output dimensions in physical pixels.
    output_size: (i32, i32),
    /// Scale factor mapping output pixels to Wayland logical coordinates.
    output_scale_factor: f64,
    /// Wayland output advertised to connected clients.
    output: Option<smithay::output::Output>,
    /// State and globals for wl_compositor and wl_surface.
    compositor_state: CompositorState,
    /// State and globals for shared-memory client buffers.
    shm_state: ShmState,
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
    /// Surface space containing application windows above the terminal.
    pub(super) space: Space<Window>,
    /// Wayland windows and the shell process whose pane owns each window.
    windows: Vec<ManagedWindow>,
    /// Current application keyboard focus, or none while typing into the shell.
    app_focus: Option<WlSurface>,
    /// Callback that requests a frame from the host window.
    redraw_requester: Option<Rc<dyn Fn()>>,
    /// VT model receiving shell output and keyboard input.
    pub(super) terminal: Option<Terminal>,
    /// Pixel renderer for the shell's terminal cells.
    pub(super) terminal_renderer: Option<TerminalRenderer>,
    /// Shell process and its pseudoterminal.
    pub(super) pty: Option<PtySession>,
    /// Whether the shell PTY closed and caused the event loop to stop.
    pub(super) shell_closed: bool,
    /// Receives metadata reports from initialized Bash shells.
    shell_report_receiver: Receiver<ShellReportEvent>,
    /// Latest PTY and Zellij metadata keyed by reporting shell process ID.
    shell_reports: HashMap<u32, ShellReport>,
    /// First compositor or shell error raised by an event callback.
    pub(super) failure: Option<anyhow::Error>,
}

/// Tracks a Wayland window's owning shell and current pane placement.
struct ManagedWindow {
    /// Root surface used to identify this toplevel and its Wayland client.
    surface: WlSurface,
    /// Smithay window mapped in the desktop space.
    window: Window,
    /// Process ID supplied by the local Wayland client connection.
    client_pid: Option<u32>,
    /// Nearest reporting shell process found in the client's ancestry.
    owner_shell_pid: Option<u32>,
    /// Pane-sized logical dimensions most recently requested from the client.
    target_size: Size<i32, Logical>,
    /// Dimensions from the most recent configure sent to the client.
    configured_size: Option<Size<i32, Logical>>,
    /// Whether this window's owning pane is currently visible.
    visible: bool,
}

/// Creates Wayland globals and routes output, input, and shell events.
impl State {
    /// Builds the protocol state, client socket, and display event source.
    pub(super) fn new(
        event_loop: &mut EventLoop<'static, Self>,
        display: Display<Self>,
        shell_report_receiver: Receiver<ShellReportEvent>,
    ) -> Result<Self> {
        let display_handle = display.handle();
        let compositor_state = CompositorState::new::<Self>(&display_handle);
        let shm_state = ShmState::new::<Self>(&display_handle, vec![]);
        let data_device_state = DataDeviceState::new::<Self>(&display_handle);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&display_handle);
        let xdg_shell_state = XdgShellState::new::<Self>(&display_handle);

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
            output_scale_factor: 1.0,
            output: None,
            compositor_state,
            shm_state,
            data_device_state,
            _output_manager_state: output_manager_state,
            seat_state,
            seat,
            xdg_shell_state,
            space: Space::default(),
            windows: Vec::new(),
            app_focus: None,
            redraw_requester: None,
            terminal: None,
            terminal_renderer: None,
            pty: None,
            shell_closed: false,
            shell_report_receiver,
            shell_reports: HashMap::new(),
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

    /// Resizes the output and updates the terminal and shell dimensions.
    pub(super) fn set_output_size(
        &mut self,
        width: i32,
        height: i32,
        scale_factor: f64,
    ) -> Result<()> {
        self.output_size = (width.max(1), height.max(1));
        self.output_scale_factor = scale_factor.max(0.1);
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
        self.refresh_window_placements();
        Ok(())
    }

    /// Registers the output and maps it into the desktop space.
    pub(super) fn install_output(&mut self, output: smithay::output::Output) {
        self.space.map_output(&output, (0, 0));
        self.output = Some(output);
        self.space.refresh();
    }

    /// Stores the host-window callback used to schedule a compositor frame.
    pub(super) fn set_redraw_requester(&mut self, requester: Rc<dyn Fn()>) {
        self.redraw_requester = Some(requester);
    }

    /// Requests a frame from the host window when terminal or surface content changes.
    pub(super) fn request_redraw(&self) {
        if let Some(requester) = &self.redraw_requester {
            requester();
        }
    }

    /// Drains available shell output, parses it, and redraws changed cells.
    pub(super) fn poll_shell(&mut self) -> Result<()> {
        let mut changed = false;
        loop {
            let Some(pty) = self.pty.as_ref() else { break };
            match pty.poll_output() {
                OutputPoll::Data(bytes) => {
                    let replies = self
                        .terminal
                        .as_mut()
                        .context("terminal not initialized")?
                        .process_output(&bytes)?;
                    if !replies.is_empty() {
                        self.pty
                            .as_mut()
                            .context("shell PTY not initialized")?
                            .write(&replies)?;
                    }
                    changed = true;
                }
                OutputPoll::Empty => break,
                OutputPoll::Closed => {
                    if changed {
                        self.redraw_terminal()?;
                        self.request_redraw();
                    }
                    self.shell_closed = true;
                    self.loop_signal.stop();
                    return Ok(());
                }
            }
        }
        if changed {
            self.redraw_terminal()?;
            self.request_redraw();
        }
        Ok(())
    }

    /// Stores the latest PTY and Zellij metadata from each Bash shell.
    pub(super) fn poll_shell_reports(&mut self) {
        let mut changed = false;
        while let Ok(event) = self.shell_report_receiver.try_recv() {
            match event {
                ShellReportEvent::Update(report) => {
                    if self.shell_reports.get(&report.shell_pid) != Some(&report) {
                        self.shell_reports.insert(report.shell_pid, report);
                        changed = true;
                    }
                }
                ShellReportEvent::Remove(shell_pid) => {
                    changed |= self.shell_reports.remove(&shell_pid).is_some();
                }
            }
        }
        if changed {
            self.refresh_window_placements();
            self.request_redraw();
        }
    }

    /// Places Wayland windows inside their owner's visible pane, or over the full output.
    fn refresh_window_placements(&mut self) {
        let output_size = self
            .output
            .as_ref()
            .and_then(|output| self.space.output_geometry(output))
            .map(|geometry| geometry.size)
            .unwrap_or_else(|| {
                Size::from((
                    (f64::from(self.output_size.0) / self.output_scale_factor).round() as i32,
                    (f64::from(self.output_size.1) / self.output_scale_factor).round() as i32,
                ))
            });
        let (cell_pixel_width, cell_pixel_height) = self
            .terminal_renderer
            .as_ref()
            .map(TerminalRenderer::cell_pixel_size)
            .unwrap_or((1, 1));
        let cell_width = (cell_pixel_width as f64 / self.output_scale_factor)
            .round()
            .max(1.0) as i32;
        let cell_height = (cell_pixel_height as f64 / self.output_scale_factor)
            .round()
            .max(1.0) as i32;

        let reports = &self.shell_reports;
        let windows = &mut self.windows;
        let space = &mut self.space;
        for managed in windows.iter_mut() {
            let owner_shell_pid = managed
                .client_pid
                .and_then(|pid| crate::shell::reporting_shell_ancestor(pid, reports));
            let pane = owner_shell_pid
                .and_then(|pid| reports.get(&pid))
                .and_then(|report| report.zellij_pane.as_ref());

            let (location, size, visible) = if let Some(pane) = pane {
                let x = i32::from(pane.x).saturating_mul(cell_width).max(0);
                let y = i32::from(pane.y).saturating_mul(cell_height).max(0);
                let remaining_width = (output_size.w - x).max(1);
                let remaining_height = (output_size.h - y).max(1);
                let width = i32::from(pane.width)
                    .saturating_mul(cell_width)
                    .max(1)
                    .min(remaining_width);
                let height = i32::from(pane.height)
                    .saturating_mul(cell_height)
                    .max(1)
                    .min(remaining_height);
                let location = if pane.visible {
                    Point::from((x, y))
                } else {
                    Point::from((
                        output_size.w.saturating_add(1),
                        output_size.h.saturating_add(1),
                    ))
                };
                (location, Size::from((width, height)), pane.visible)
            } else {
                (Point::from((0, 0)), output_size, true)
            };

            managed.owner_shell_pid = owner_shell_pid;
            managed.target_size = size;
            managed.visible = visible;
            space.map_element(managed.window.clone(), location, false);

            if managed
                .configured_size
                .is_some_and(|configured| configured != size)
                && let Some(toplevel) = managed.window.toplevel()
            {
                toplevel.with_pending_state(|state| state.size = Some(size));
                toplevel.send_pending_configure();
                managed.configured_size = Some(size);
            }
        }
        space.refresh();

        let focused_surface = windows
            .iter()
            .rev()
            .find(|managed| {
                managed.visible
                    && managed
                        .owner_shell_pid
                        .and_then(|pid| reports.get(&pid))
                        .and_then(|report| report.zellij_pane.as_ref())
                        .is_none_or(|pane| pane.focused)
            })
            .map(|managed| managed.surface.clone());
        if self.app_focus != focused_surface {
            self.set_app_focus(focused_surface);
        }
    }

    /// Reads the process ID attached to a Wayland surface's client connection.
    fn surface_client_pid(&self, surface: &WlSurface) -> Option<u32> {
        let client = self.display_handle.get_client(surface.id()).ok()?;
        Some(client.get_credentials(&self.display_handle).ok()?.pid as u32)
    }

    /// Redraws the terminal's current VT screen into its pixel buffer.
    pub(super) fn redraw_terminal(&mut self) -> Result<()> {
        let terminal = self.terminal.as_ref().context("terminal not initialized")?;
        self.terminal_renderer
            .as_mut()
            .context("terminal renderer not initialized")?
            .draw(terminal.screen())
    }

    /// Resizes the VT screen and the shell PTY to match the output.
    pub(super) fn resize_terminal(&mut self) -> Result<()> {
        let (cols, rows) = self.terminal_size();
        if let Some(terminal) = &mut self.terminal {
            if let Some(report) = terminal.resize(cols, rows)? {
                self.pty
                    .as_mut()
                    .context("shell PTY not initialized")?
                    .write(&report)?;
            }
        }
        if let Some(pty) = &self.pty {
            pty.resize(cols, rows)?;
        }
        if self.terminal.is_some() && self.terminal_renderer.is_some() {
            self.redraw_terminal()?;
        }
        Ok(())
    }

    /// Sends an error to the event loop and stops further processing.
    pub(super) fn stop_with_error(&mut self, error: anyhow::Error) {
        if self.failure.is_none() {
            self.failure = Some(error);
        }
        self.loop_signal.stop();
    }

    /// Routes keyboard events to the focused Wayland app or the shell.
    pub(super) fn process_input_event<I: smithay::backend::input::InputBackend>(
        &mut self,
        event: smithay::backend::input::InputEvent<I>,
    ) {
        use smithay::backend::input::{Event, InputEvent, KeyState, KeyboardKeyEvent};
        use smithay::input::keyboard::FilterResult;

        let InputEvent::Keyboard { event, .. } = event else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time(&event) as u32;
        let key_code = event.key_code();
        let key_state = event.state();
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        keyboard.input::<(), _>(
            self,
            key_code,
            key_state,
            serial,
            time,
            |state, modifiers, sym| {
                if state.app_focus.is_some() {
                    return FilterResult::Forward;
                }
                if key_state == KeyState::Pressed {
                    if let Some(key) = compositor_input::crossterm_key(sym.modified_sym()) {
                        let mut key_modifiers = crossterm::event::KeyModifiers::empty();
                        if modifiers.shift {
                            key_modifiers |= crossterm::event::KeyModifiers::SHIFT;
                        }
                        if modifiers.ctrl {
                            key_modifiers |= crossterm::event::KeyModifiers::CONTROL;
                        }
                        if modifiers.alt {
                            key_modifiers |= crossterm::event::KeyModifiers::ALT;
                        }
                        let event = crossterm::event::KeyEvent::new(key, key_modifiers);
                        let write_error = if let (Some(terminal), Some(pty)) =
                            (&state.terminal, &mut state.pty)
                            && let Some(bytes) = input::encode_key(event, terminal)
                        {
                            pty.write(&bytes).err()
                        } else {
                            None
                        };
                        if let Some(error) = write_error {
                            state.stop_with_error(error.context("write keyboard input to shell"));
                        }
                    }
                }
                FilterResult::Intercept(())
            },
        );
    }

    /// Moves keyboard focus between a Wayland app and the shell.
    fn set_app_focus(&mut self, surface: Option<WlSurface>) {
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        keyboard.set_focus(self, surface.clone(), SERIAL_COUNTER.next_serial());
        for managed in &self.windows {
            let active = surface.as_ref() == Some(&managed.surface);
            if managed.window.set_activated(active)
                && managed.configured_size.is_some()
                && let Some(toplevel) = managed.window.toplevel()
            {
                toplevel.send_pending_configure();
            }
        }
        if let Some(surface) = &surface
            && let Some(window) = self
                .windows
                .iter()
                .find(|managed| &managed.surface == surface && managed.visible)
                .map(|managed| managed.window.clone())
        {
            self.space.raise_element(&window, true);
        }
        self.app_focus = surface;
    }
}

/// Releases client buffer resources when their Wayland buffers are destroyed.
impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

/// Implements surface lifecycle and damage tracking for Wayland clients.
impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        if !smithay::wayland::compositor::is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
                root = parent;
            }
            if let Some(window) = self.space.elements().find(|window| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == &root)
            }) {
                window.on_commit();
            }
        }
        let target_size = self
            .windows
            .iter()
            .find(|managed| &managed.surface == surface)
            .map(|managed| managed.target_size);
        if let Some(size) = target_size
            && super::xdg_shell::handle_commit(&self.space, surface, size)
            && let Some(managed) = self
                .windows
                .iter_mut()
                .find(|managed| &managed.surface == surface)
        {
            managed.configured_size = Some(size);
        }
        self.space.refresh();
        self.request_redraw();
    }
}

/// Provides shared-memory buffers to Wayland clients.
impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

/// Tracks clients that bind the compositor's output.
impl OutputHandler for State {
    fn output_bound(&mut self, _output: smithay::output::Output, _wl_output: WlOutput) {}
}

/// Routes the Wayland keyboard seat for app focus and shell input.
impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|surface| self.display_handle.get_client(surface.id()).ok());
        set_data_device_focus(&self.display_handle, seat, client);
    }

    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        _image: smithay::input::pointer::CursorImageStatus,
    ) {
    }
}

/// Stores surface bookkeeping for each connected Wayland client.
#[derive(Default)]
struct ClientState {
    /// Smithay state associated with the client's compositor surfaces.
    compositor_state: CompositorClientState,
}

/// Receives Wayland client connection and disconnection notifications.
impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

// These macros connect the handlers above to Smithay's Wayland protocol dispatchers.
delegate_compositor!(State);
delegate_shm!(State);
delegate_seat!(State);
delegate_output!(State);
delegate_xdg_shell!(State);
delegate_data_device!(State);

/// Stores per-seat clipboard selection state for connected Wayland clients.
impl SelectionHandler for State {
    type SelectionUserData = ();
}

/// Handles client initiated drag-and-drop requests.
impl ClientDndGrabHandler for State {}

/// Handles compositor initiated drag-and-drop requests.
impl ServerDndGrabHandler for State {}

/// Exposes the Wayland clipboard and data device manager.
impl DataDeviceHandler for State {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

/// Implements the XDG shell lifecycle for native Wayland application windows.
impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let window = Window::new_wayland_window(surface.clone());
        let wl_surface = surface.wl_surface().clone();
        let client_pid = self.surface_client_pid(surface.wl_surface());
        self.windows.push(ManagedWindow {
            surface: wl_surface,
            window,
            client_pid,
            owner_shell_pid: None,
            target_size: Size::from((1, 1)),
            configured_size: None,
            visible: true,
        });
        self.refresh_window_placements();
        self.space.refresh();
        self.request_redraw();
    }

    fn new_popup(&mut self, _surface: PopupSurface, _positioner: PositionerState) {
        // This step supports top-level windows only; popup surfaces are not mapped yet.
    }

    fn grab(
        &mut self,
        _surface: PopupSurface,
        _seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        _serial: smithay::utils::Serial,
    ) {
        // Pointer grabs are outside this keyboard-only milestone.
    }

    fn reposition_request(
        &mut self,
        _surface: PopupSurface,
        _positioner: PositionerState,
        _token: u32,
    ) {
        // Popup repositioning is outside this keyboard-only milestone.
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface();
        if let Some(index) = self
            .windows
            .iter()
            .position(|managed| &managed.surface == wl_surface)
        {
            let managed = self.windows.remove(index);
            self.space.unmap_elem(&managed.window);
        }
        if self
            .app_focus
            .as_ref()
            .is_some_and(|focus| focus == wl_surface)
        {
            self.set_app_focus(None);
        }
        self.refresh_window_placements();
        self.space.refresh();
        self.request_redraw();
    }
}
