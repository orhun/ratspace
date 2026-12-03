use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use anyhow::{Context, Result, anyhow};
use ratatui::layout::Rect;
use smithay::{
    backend::allocator::dmabuf::Dmabuf,
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_output, delegate_seat,
    delegate_shm, delegate_xdg_shell,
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
    utils::{Logical, SERIAL_COUNTER, Size},
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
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

use crate::{
    config::Config,
    multiplexer::{Multiplexer, MultiplexerAction, Pane, PaneId, SplitAxis},
    terminal::{input, pty::OutputPoll},
};

use super::{input as compositor_input, pane_style::PaneStyle, terminal::TerminalRenderer};

pub(super) type DmabufImporter = Rc<dyn Fn(&Dmabuf) -> bool>;

/// Holds Wayland protocol state and the terminal panes shown on the output.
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
    /// Surface space containing application windows above the terminal.
    pub(super) space: Space<Window>,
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
    pub(super) fn terminal_on_top(&self) -> bool {
        self.terminal_on_top
    }

    /// Resizes the output and updates the terminal and shell dimensions.
    pub(super) fn set_output_size(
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
    pub(super) fn install_output(&mut self, output: smithay::output::Output) {
        self.space.map_output(&output, (0, 0));
        self.output = Some(output);
        self.space.refresh();
    }

    /// Installs DMA-BUF protocol state and the renderer used to validate imports.
    pub(super) fn install_dmabuf_support(
        &mut self,
        dmabuf_state: DmabufState,
        importer: DmabufImporter,
    ) {
        self.dmabuf_state = Some(dmabuf_state);
        self.dmabuf_importer = Some(importer);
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
        let mut layout_changed = false;
        let pane_ids: Vec<_> = self
            .multiplexer
            .as_ref()
            .map(Multiplexer::pane_ids)
            .into_iter()
            .flatten()
            .collect();
        for pane_id in pane_ids {
            loop {
                let output = {
                    let Some(pane) = self
                        .multiplexer
                        .as_mut()
                        .and_then(|multiplexer| multiplexer.pane_mut(pane_id))
                    else {
                        break;
                    };
                    if !pane.is_open() {
                        break;
                    }
                    pane.poll_output()
                };
                match output {
                    OutputPoll::Data(bytes) => {
                        self.multiplexer
                            .as_mut()
                            .and_then(|multiplexer| multiplexer.pane_mut(pane_id))
                            .context("pane disappeared")?
                            .process_output(&bytes)?;
                        changed = true;
                    }
                    OutputPoll::Empty => break,
                    OutputPoll::Closed => {
                        let closed_pane_id = pane_id;
                        let mut pane = self
                            .multiplexer
                            .as_mut()
                            .and_then(|multiplexer| multiplexer.remove_closed_pane(closed_pane_id))
                            .context("closed pane disappeared")?;
                        pane.wait()?;
                        let active_pane_id = self.multiplexer.as_ref().and_then(|multiplexer| {
                            multiplexer
                                .active_pane()
                                .map(|_| multiplexer.active_pane_id())
                        });
                        if let Some(active_pane_id) = active_pane_id {
                            for (_, assigned_pane_id) in &mut self.window_panes {
                                if *assigned_pane_id == closed_pane_id {
                                    *assigned_pane_id = active_pane_id;
                                }
                            }
                        } else {
                            self.window_panes.retain(|(_, assigned_pane_id)| {
                                *assigned_pane_id != closed_pane_id
                            });
                        }
                        layout_changed = true;
                        changed = true;
                        break;
                    }
                }
            }
        }
        if changed {
            if layout_changed {
                self.resize_terminal()?;
            } else {
                self.redraw_terminal()?;
            }
            self.request_redraw();
        }
        if self
            .multiplexer
            .as_ref()
            .is_some_and(Multiplexer::all_panes_closed)
        {
            self.shell_closed = true;
            self.loop_signal.stop();
        }
        Ok(())
    }

    /// Composes all pane screens into the output-sized terminal pixel buffer.
    pub(super) fn redraw_terminal(&mut self) -> Result<()> {
        let Some(multiplexer) = &self.multiplexer else {
            return Ok(());
        };
        let (cols, rows) = self.terminal_size();
        let area = Rect::new(0, 0, cols, rows);
        let panes: Vec<_> = multiplexer
            .arrange(area, self.pane_style.shares_borders())
            .into_iter()
            .filter_map(|(id, pane_area)| {
                multiplexer
                    .pane(id)
                    .map(|pane| (id, pane.terminal().screen(), pane_area))
            })
            .collect();
        let active_pane = multiplexer.active_pane_id();
        let cursor_pane = self.app_focus.is_none().then_some(active_pane);
        self.terminal_renderer
            .as_mut()
            .context("terminal renderer not initialized")?
            .draw_panes(&panes, active_pane, cursor_pane)
    }

    /// Resizes every pane's VT screen and PTY to match its styled content area.
    pub(super) fn resize_terminal(&mut self) -> Result<()> {
        let (cols, rows) = self.terminal_size();
        let pane_areas = self
            .multiplexer
            .as_ref()
            .map(|multiplexer| {
                multiplexer.arrange(
                    Rect::new(0, 0, cols, rows),
                    self.pane_style.shares_borders(),
                )
            })
            .unwrap_or_default();
        for (pane_id, area) in pane_areas {
            let content_area = self.pane_style.inner_area(area);
            if let Some(pane) = self
                .multiplexer
                .as_mut()
                .and_then(|multiplexer| multiplexer.pane_mut(pane_id))
            {
                pane.resize(content_area.width, content_area.height)?;
            }
        }
        self.update_window_placements();
        if self.multiplexer.is_some() && self.terminal_renderer.is_some() {
            self.redraw_terminal()?;
        }
        Ok(())
    }

    /// Converts a pane's content-cell area into Wayland logical coordinates.
    fn pane_bounds(&self, pane_id: PaneId) -> Option<((i32, i32), Size<i32, Logical>)> {
        let multiplexer = self.multiplexer.as_ref()?;
        let output = self.output.as_ref()?;
        let output_size = self.space.output_geometry(output)?.size;
        let (cols, rows) = self.terminal_size();
        if cols == 0 || rows == 0 || output_size.w <= 0 || output_size.h <= 0 {
            return None;
        }
        let pane_area = multiplexer
            .arrange(
                Rect::new(0, 0, cols, rows),
                self.pane_style.shares_borders(),
            )
            .into_iter()
            .find_map(|(id, area)| (id == pane_id).then_some(self.pane_style.inner_area(area)))?;
        let project = |start_cell: u16, length: u16, cells: u16, extent: i32| {
            let start_pixel = (i64::from(start_cell) * i64::from(extent) / i64::from(cells)) as i32;
            let end_cell = u32::from(start_cell) + u32::from(length);
            let end_pixel = (i64::from(end_cell) * i64::from(extent) / i64::from(cells)) as i32;
            (start_pixel, end_pixel - start_pixel)
        };
        let (x, width) = project(pane_area.x, pane_area.width, cols, output_size.w);
        let (y, height) = project(pane_area.y, pane_area.height, rows, output_size.h);
        Some(((x, y), (width, height).into()))
    }

    /// Finds the pane assigned to a Wayland surface.
    fn window_pane_id(&self, surface: &WlSurface) -> Option<PaneId> {
        self.window_panes
            .iter()
            .find_map(|(window, pane_id)| (window == surface).then_some(*pane_id))
    }

    /// Moves and resizes each application window to its assigned pane.
    fn update_window_placements(&mut self) {
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            let Some(surface) = window
                .toplevel()
                .map(|toplevel| toplevel.wl_surface().clone())
            else {
                continue;
            };
            let Some(pane_id) = self.window_pane_id(&surface) else {
                continue;
            };
            let Some((location, size)) = self.pane_bounds(pane_id) else {
                continue;
            };
            self.space.map_element(window.clone(), location, false);
            super::xdg_shell::resize_toplevel(&window, size);
        }
        self.space.refresh();
    }

    /// Splits the active pane along its longer pixel dimension.
    pub(super) fn split_active_pane(&mut self) -> Result<()> {
        let (cols, rows) = self.terminal_size();
        let area = Rect::new(0, 0, cols, rows);
        let Some(multiplexer) = &self.multiplexer else {
            return Ok(());
        };
        let active_id = multiplexer.active_pane_id();
        let Some((_, active_area)) = multiplexer
            .arrange(area, self.pane_style.shares_borders())
            .into_iter()
            .find(|(pane_id, _)| *pane_id == active_id)
        else {
            return Ok(());
        };
        let axis = SplitAxis::for_pane(active_area, self.output_size, (cols, rows));
        let dimension = match axis {
            SplitAxis::LeftRight => active_area.width,
            SplitAxis::TopBottom => active_area.height,
        };
        if dimension < 2 {
            return Ok(());
        }

        let share_border = self.pane_style.shares_borders();
        let (existing_pane_area, new_pane_area) = axis.divide(active_area, share_border);
        let existing_content_area = self.pane_style.inner_area(existing_pane_area);
        let new_content_area = self.pane_style.inner_area(new_pane_area);
        if existing_content_area.width == 0
            || existing_content_area.height == 0
            || new_content_area.width == 0
            || new_content_area.height == 0
        {
            return Ok(());
        }
        let pane = Pane::new(
            new_content_area.width,
            new_content_area.height,
            &self.socket_name,
            &self.environment,
        )?;
        self.multiplexer
            .as_mut()
            .and_then(|multiplexer| multiplexer.split_active(pane, axis))
            .context("split active pane")?;
        self.set_app_focus(None);
        self.resize_terminal()?;
        self.request_redraw();
        Ok(())
    }

    /// Focuses the next pane's app, or returns to its shell.
    pub(super) fn focus_next_pane(&mut self) -> Result<()> {
        let changed = self
            .multiplexer
            .as_mut()
            .is_some_and(Multiplexer::focus_next_pane);
        self.update_pane_focus(changed)
    }

    /// Focuses the previous pane's app, or returns to its shell.
    pub(super) fn focus_previous_pane(&mut self) -> Result<()> {
        let changed = self
            .multiplexer
            .as_mut()
            .is_some_and(Multiplexer::focus_previous_pane);
        self.update_pane_focus(changed)
    }

    /// Focuses the active pane's app or shell after pane navigation.
    fn update_pane_focus(&mut self, pane_changed: bool) -> Result<()> {
        let surface = if !pane_changed && self.app_focus.is_some() {
            None
        } else {
            self.focused_window_in_active_pane()
        };
        let focus_changed = self.app_focus != surface;
        if focus_changed {
            self.set_app_focus(surface);
        }
        if pane_changed || focus_changed {
            self.redraw_terminal()?;
            self.request_redraw();
        }
        Ok(())
    }

    /// Returns the most recently created app surface assigned to the active pane.
    fn focused_window_in_active_pane(&self) -> Option<WlSurface> {
        let active_pane = self.multiplexer.as_ref()?.active_pane_id();
        self.window_panes
            .iter()
            .rev()
            .find_map(|(surface, pane)| (*pane == active_pane).then(|| surface.clone()))
    }

    /// Toggles keyboard focus between the active pane's app and its shell.
    fn toggle_terminal_focus(&mut self) -> Result<()> {
        if self.app_focus.is_some() {
            self.terminal_on_top = true;
            self.set_app_focus(None);
        } else if let Some(surface) = self.focused_window_in_active_pane() {
            self.set_app_focus(Some(surface));
        } else {
            return Ok(());
        }
        self.redraw_terminal()?;
        self.request_redraw();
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
        // Defer focus changes until Smithay finishes dispatching the key event.
        let mut binding_action = None;
        keyboard.input::<(), _>(
            self,
            key_code,
            key_state,
            serial,
            time,
            |state, modifiers, sym| {
                // Consume the release for any shortcut press intercepted earlier.
                if key_state == KeyState::Released && state.suppressed_keys.remove(&key_code) {
                    return FilterResult::Intercept(());
                }
                let key_event = compositor_input::crossterm_key(sym.modified_sym()).map(|key| {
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
                    if modifiers.logo {
                        key_modifiers |= crossterm::event::KeyModifiers::SUPER;
                    }
                    crossterm::event::KeyEvent::new(key, key_modifiers)
                });
                let action = (key_state == KeyState::Pressed)
                    .then(|| {
                        let event = key_event.as_ref()?;
                        let binding_sym = sym.raw_latin_sym_or_raw_current_sym()?;
                        let binding_key = compositor_input::crossterm_key(binding_sym)?;
                        state
                            .multiplexer_bindings
                            .iter()
                            .find(|binding| {
                                binding.key == binding_key && binding.modifiers == event.modifiers
                            })
                            .map(|binding| binding.action)
                    })
                    .flatten();

                // Match compositor bindings before routing keys to the focused app or shell.
                if state.app_focus.is_some() && action.is_none() {
                    return FilterResult::Forward;
                }
                if key_state == KeyState::Pressed {
                    if let Some(action) = action {
                        state.suppressed_keys.insert(key_code);
                        binding_action = Some(action);
                        return FilterResult::Intercept(());
                    }
                    let encoded = key_event.and_then(|event| {
                        state
                            .multiplexer
                            .as_ref()
                            .and_then(Multiplexer::active_pane)
                            .filter(|pane| pane.is_open())
                            .and_then(|pane| input::encode_key(event, pane.terminal()))
                    });
                    let write_error = if let Some(bytes) = encoded {
                        state
                            .multiplexer
                            .as_mut()
                            .and_then(Multiplexer::active_pane_mut)
                            .and_then(|pane| pane.write_to_shell(&bytes).err())
                    } else {
                        None
                    };
                    if let Some(error) = write_error {
                        state.stop_with_error(error.context("write keyboard input to shell"));
                    }
                }
                FilterResult::Intercept(())
            },
        );

        match binding_action {
            Some(MultiplexerAction::NewPane) => {
                if let Err(error) = self.split_active_pane() {
                    self.stop_with_error(error.context("split terminal pane"));
                }
            }
            Some(MultiplexerAction::ToggleTerminalFocus) => {
                if let Err(error) = self.toggle_terminal_focus() {
                    self.stop_with_error(error.context("toggle app and terminal focus"));
                }
            }
            Some(MultiplexerAction::FocusNextPane) => {
                if let Err(error) = self.focus_next_pane() {
                    self.stop_with_error(error.context("focus terminal pane"));
                }
            }
            Some(MultiplexerAction::FocusPreviousPane) => {
                if let Err(error) = self.focus_previous_pane() {
                    self.stop_with_error(error.context("focus terminal pane"));
                }
            }
            None => {}
        }
    }

    /// Moves keyboard focus between a Wayland app and the shell.
    fn set_app_focus(&mut self, surface: Option<WlSurface>) {
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        keyboard.set_focus(self, surface.clone(), SERIAL_COUNTER.next_serial());
        if surface.is_some() {
            self.terminal_on_top = false;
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
        let pane_size = self
            .window_pane_id(surface)
            .and_then(|pane_id| self.pane_bounds(pane_id).map(|(_, size)| size));
        super::xdg_shell::handle_commit(&self.space, surface, pane_size);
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
delegate_dmabuf!(State);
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

/// Imports client DMA-BUFs into the renderer before accepting them as Wayland buffers.
impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        self.dmabuf_state
            .as_mut()
            .expect("DMA-BUF state is installed with the output backend")
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        if self
            .dmabuf_importer
            .as_ref()
            .is_some_and(|importer| importer(&dmabuf))
        {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}

/// Implements the XDG shell lifecycle for native Wayland application windows.
impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        let pane_id = self.multiplexer.as_ref().map(Multiplexer::active_pane_id);
        let location = pane_id
            .and_then(|pane_id| self.pane_bounds(pane_id).map(|(location, _)| location))
            .unwrap_or((0, 0));
        let window = Window::new_wayland_window(surface.clone());
        self.space.map_element(window, location, true);
        if let Some(pane_id) = pane_id {
            self.window_panes.push((wl_surface.clone(), pane_id));
        }
        self.set_app_focus(Some(wl_surface));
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
        self.window_panes
            .retain(|(window_surface, _)| window_surface != wl_surface);
        let window = self
            .space
            .elements()
            .find(|window| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
            })
            .cloned();
        if let Some(window) = window {
            self.space.unmap_elem(&window);
        }
        if self
            .app_focus
            .as_ref()
            .is_some_and(|focus| focus == wl_surface)
        {
            self.set_app_focus(None);
        }
        self.space.refresh();
        self.request_redraw();
    }
}
