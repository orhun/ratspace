use std::{
    collections::HashSet,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use crossterm::event::KeyModifiers;
use rustc_hash::FxHashMap;
use smithay::{
    backend::allocator::dmabuf::Dmabuf,
    backend::renderer::element::memory::MemoryRenderBuffer,
    desktop::{PopupManager, Space, Window},
    input::{Seat, SeatState, keyboard::XkbConfig},
    output::Output,
    reexports::{
        calloop::{EventLoop, Interest, Mode, PostAction, channel, generic::Generic},
        wayland_server::{
            Display, DisplayHandle, ListeningSocket, protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Size},
    wayland::{
        compositor::CompositorState,
        cursor_shape::CursorShapeManagerState,
        dmabuf::DmabufState,
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::{
            wlr_layer::WlrLayerShellState,
            xdg::{ToplevelSurface, XdgShellState},
        },
        shm::ShmState,
        viewporter::ViewporterState,
        xdg_foreign::XdgForeignState,
    },
};

use crate::{
    config::{BarPosition, Config},
    multiplexer::{Multiplexer, PaneHost, PaneId},
};

use super::input::PaneMode;
use super::{
    input as compositor_input,
    pane_style::PaneStyle,
    renderer::{TerminalRenderer, intro},
    status,
};

mod api;
mod bar;
pub(crate) mod cast;
mod checkpoint;
pub(crate) mod clipboard;
mod close;
mod compose;
mod density;
mod floating_exit;
mod focus;
mod fullscreen;
mod gravity;
mod handlers;
mod host_keyboard;
mod hover_focus;
mod layer_shell;
#[cfg(feature = "lock")]
mod locker;
mod meteor;
mod minimap;
mod notifications;
mod overlay_input;
mod pane_geometry;
mod pane_mode;
mod panes;
mod pointer;
mod polling;
mod popups;
mod reload;
mod system_keys;
mod workflows;
pub(crate) use reload::Reload;
pub(super) mod space;
mod space_input;
mod terminal_pointer;
mod toplevel;
mod touch;
mod touchpad;
pub(crate) mod upgrade;
pub(in crate::compositor) mod view;
mod windows;
mod xdg_shell;
mod xwayland;

use self::handlers::ClientState;
pub(crate) use self::windows::PaneWindowRenderElement;
use super::animation::Animation;

type RedrawRequester = Rc<dyn Fn(Option<u32>)>;

pub(crate) type DmabufImporter = Rc<dyn Fn(&Dmabuf) -> bool>;

type PointerReload = Box<dyn Fn(&crate::config::PointerConfig) -> Result<()>>;

const SPLASH_DURATION: Duration = Duration::from_secs(2);
const SPLASH_FADE_DURATION: Duration = Duration::from_millis(300);

/// Holds Wayland protocol state and the terminal panes shown on the output.
pub(crate) struct State {
    pub(super) host: PaneHost,
    window_groups: std::collections::HashMap<String, crate::multiplexer::Membership>,
    pub(in crate::compositor) viewer: Option<view::Viewer>,
    attachment: Option<view::Attachment>,
    voice: crate::voice::Settings,
    dictation: Option<Box<api::dictation::Dictation>>,
    cast: cast::Capture,
    render_node: Option<u64>,
    session_gpu: Option<crate::output::shared::gpu::Gpu>,
    pixman: Option<std::cell::RefCell<smithay::backend::renderer::pixman::PixmanRenderer>>,
    bar: crate::config::BarConfig,
    edge_revealed: bool,
    layer_insets: [i32; 4],
    /// Handle for publishing globals and managing connected clients.
    display_handle: DisplayHandle,
    /// One PID per connection, including background services without windows.
    wayland_clients: Arc<std::sync::Mutex<Vec<u32>>>,
    dispatching_clients: bool,
    pub(super) stopped: bool,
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
    host_locks: Option<host_keyboard::HostLocks>,
    clipboard: clipboard::Clipboard,
    /// Keeps wl_output globals alive for the display lifetime.
    _output_manager_state: OutputManagerState,
    /// State for the Wayland keyboard seat.
    seat_state: SeatState<State>,
    /// Wayland seat advertised to clients.
    seat: Seat<State>,
    #[cfg(feature = "tty")]
    keyboards: Vec<smithay::reexports::input::Device>,
    /// XDG shell global used by native Wayland application windows.
    xdg_shell_state: XdgShellState,
    xdg_foreign_state: XdgForeignState,
    pending_toplevels: Vec<ToplevelSurface>,
    layer_shell_state: WlrLayerShellState,
    popups: PopupManager,
    popup_grab: Option<smithay::desktop::PopupGrab<Self>>,
    layer_focus: Option<WlSurface>,
    layer_pointer_buttons: HashSet<u32>,
    overlay_pointer_buttons: HashSet<u32>,
    /// Keeps the wp_viewporter global alive for the display lifetime.
    _viewporter_state: ViewporterState,
    _scale_manager: smithay::wayland::fractional_scale::FractionalScaleManagerState,
    density: density::Density,
    _cursor_shape_state: CursorShapeManagerState,
    /// Surface space containing application windows above the terminal.
    desktop: Space<Window>,
    /// Associates each application window with the pane active when it opened.
    window_panes: Vec<(WlSurface, PaneId)>,
    api: api::WorkspaceApi,
    alerts: crate::notifications::audio::Alerts,
    inbox: crate::notifications::Inbox,
    notification_requests: Option<channel::SyncSender<crate::notifications::bus::Request>>,
    xwayland: Option<xwayland::XWayland>,
    pub(super) checkpoints: Option<crate::session::store::Writer>,
    pub(super) lease: Option<crate::session::Lease>,
    pub(super) automatic_session: bool,
    /// Panes waiting for their graphical applications to accept a close request.
    closing_panes: HashSet<PaneId>,
    /// Non-terminal children whose original waiters disappeared on exec.
    inherited_helpers: Vec<rustix::process::Pid>,
    /// Background cleanup for explicitly closed shells.
    pub(super) pty_reapers: Vec<std::thread::JoinHandle<()>>,
    /// Current application keyboard focus, or none while typing into the shell.
    app_focus: Option<WlSurface>,
    fullscreen: Option<fullscreen::Fullscreen>,
    fullscreen_zoom: Option<fullscreen::Zoom>,
    /// Panes whose terminal is shown instead of their graphical windows.
    terminal_visible_panes: HashSet<PaneId>,
    window_fade: Option<WindowFade>,
    /// Most recent pointer position in output logical coordinates.
    pointer_location: Option<(f64, f64)>,
    /// Whether hovering a different pane changes focus.
    hover_focus_enabled: bool,
    /// Milliseconds the pointer must remain over a pane before focus changes.
    hover_focus_delay_ms: u64,
    /// Pane waiting for the hover delay to expire.
    pending_hover: Option<hover_focus::PendingHover>,
    /// Only direct outputs draw a software cursor and own libinput devices.
    tty_pointer: Option<PointerReload>,
    cursor_image: smithay::input::pointer::CursorImageStatus,
    touchscreen: touch::Touchscreen,
    touchpad_scroll_speed: f64,
    terminal_scroll: terminal_pointer::Scroll,
    pub(super) output_ready: bool,
    terminal_dirty: bool,
    tab_swipe: touchpad::TabSwipe,
    shell_poll_cursor: usize,
    next_title_check: Instant,
    hovered_terminal: Option<PaneId>,
    selecting: Option<terminal_pointer::Drag>,
    terminal_mouse_button: Option<(PaneId, fux_vt::keys::mouse::MouseButton, u16, u16)>,
    /// Drag from the header or with the leader, keeping the grab point under the pointer.
    dragged_pane: Option<PaneId>,
    drag_offset: (u16, u16),
    resize_drag: Option<(PaneId, crate::multiplexer::SplitAxis, i8, (f64, f64))>,
    /// Pane currently highlighted as the border-drag drop target.
    drag_target_pane: Option<PaneId>,
    /// Floating pane geometry preview following the pointer during a drag.
    split_stroke: Option<(PaneId, (f64, f64))>,
    drag_preview_area: Option<ratatui::layout::Rect>,
    /// A tab indicator press is consumed until its matching release.
    /// Active pane geometry transitions, keyed by stable pane ID.
    pane_animations: FxHashMap<PaneId, PaneTransition>,
    /// Last rendered animation frame, to avoid repainting above display refresh rates.
    last_pane_animation_frame: Option<Instant>,
    /// Current pane geometry captured before a layout mutation.
    pending_pane_geometry: Option<FxHashMap<PaneId, ratatui::layout::Rect>>,
    floating_exit: Option<floating_exit::FloatingExit>,
    tab_transition: Option<TabTransition>,
    pub(in crate::compositor) startup_splash: bool,
    splash: Option<Splash>,
    splash_tool: Option<PaneId>,
    /// Keys forwarded to the Wayland seat, awaiting their matching releases.
    forwarded_keys: HashSet<smithay::backend::input::Keycode>,
    compose: compose::Compose,
    /// Shell key currently repeating while it remains held.
    shell_key_repeat: Option<ShellKeyRepeat>,
    /// XKB layout of the current keymap, as set in the config.
    keyboard_layout: String,
    /// XKB options of the current keymap, as set in the config.
    keyboard_options: String,
    /// Delay before a held shell key starts repeating.
    keyboard_repeat_delay: Duration,
    /// Repeated shell key events per second; zero disables repetition.
    keyboard_repeat_rate: i32,
    /// Schedule a frame at the given millihertz limit. None marks a detached session.
    redraw_requester: Option<RedrawRequester>,
    #[cfg(feature = "lock")]
    locker: locker::Locker,
    system_keys: system_keys::SystemKeys,
    /// Validated keyboard bindings for shell pane actions.
    bindings: compositor_input::Bindings,
    pane_mode: Option<PaneMode>,
    pane_repeat: Option<pane_mode::PaneKeyRepeat>,
    leader_pressed_at: Option<Instant>,
    bar_key: Option<(smithay::backend::input::Keycode, KeyModifiers)>,
    bar_animation: bar::BarAnimation,
    gravity: Option<Box<gravity::Gravity>>,
    jump: Option<minimap::jump::Jump>,
    minimap: Option<minimap::Minimap>,
    tab_notice: Option<Instant>,
    notice: Option<(Instant, &'static str)>,
    /// Panes opened by ExecPopup bindings, with the command each runs (to close it on a second press).
    command_popups: Vec<(Vec<String>, PaneId)>,
    status_provider: Option<bar::Source>,
    status_blocks: Vec<status::Block>,
    status_ready_at: Option<Instant>,
    /// Pane styling shared by terminal rendering and geometry calculations.
    pub(super) pane_style: PaneStyle,
    /// Multiplexer receiving PTY output and keyboard input.
    pub(super) multiplexer: Option<Multiplexer>,
    /// Pixel renderer for the shell's terminal cells.
    pub(super) terminal_renderer: Option<TerminalRenderer>,
    wallpapers: crate::output::wallpaper::Wallpapers,
    space: space::Space,
    tour_settings: crate::config::TourSettings,
    animations: crate::config::Animations,
    star_interval: Option<Duration>,
    meteors: meteor::Meteors,
    max_fps: u16,
    detach_on_close: bool,
    /// A quick quit from the splash should not add an unused desktop to the picker.
    pub(super) discard_checkpoint: bool,
    /// First compositor or shell error raised by an event callback.
    pub(super) failure: Option<anyhow::Error>,
}

fn notice_opacity(start: Instant) -> f32 {
    let elapsed = start.elapsed().as_secs_f32();
    (elapsed / 0.16)
        .min(((1.8 - elapsed) / 0.4).clamp(0.0, 1.0))
        .clamp(0.0, 1.0)
}

fn notice_overlay_opacity(start: Instant, now: Instant, persistent: bool, tabs: f32) -> f32 {
    let fade_in = (now.saturating_duration_since(start).as_secs_f32() / 0.16).min(1.0);
    if persistent {
        fade_in
    } else {
        tabs.min(fade_in)
    }
}

/// Timing and translated key for repeating shell input.
struct ShellKeyRepeat {
    pane: PaneId,
    key_code: smithay::backend::input::Keycode,
    event: crossterm::event::KeyEvent,
    next_repeat: Instant,
    interval: Duration,
}

struct PaneTransition {
    from: ratatui::layout::Rect,
    to: ratatui::layout::Rect,
    clock: Animation,
}

struct WindowFade {
    surface: WlSurface,
    pane: PaneId,
    space: bool,
    clock: Animation,
    from: f32,
    to: f32,
}

impl WindowFade {
    fn amount(&self) -> f32 {
        let t = self.clock.progress(Instant::now()) as f32;
        let eased = t * t * (3.0 - 2.0 * t);
        self.from + (self.to - self.from) * eased
    }
}

type TabPaneBounds = ((i32, i32), Size<i32, Logical>);
type TabTransitionWindow = (WlSurface, TabPaneBounds, bool);

struct TabTransition {
    clock: Animation,
    direction: isize,
    pixels: MemoryRenderBuffer,
    font_layers: Vec<super::renderer::FontLayer>,
    cell_pixels: (usize, usize),
    source_size: (f64, f64),
    windows: Vec<TabTransitionWindow>,
}

struct Splash {
    idle: bool,
    started: Instant,
    last_frame: Instant,
    logo_step: u8,
    star_tick: u8,
}

fn xkb_config(keyboard: &crate::config::KeyboardConfig) -> XkbConfig<'_> {
    XkbConfig {
        layout: &keyboard.layout,
        options: (!keyboard.options.is_empty()).then(|| keyboard.options.clone()),
        ..Default::default()
    }
}

/// Creates Wayland globals and routes output, input, and shell events.
impl State {
    pub(crate) fn output_clear_color(&self) -> [f32; 4] {
        if self.viewing_session() {
            return [0., 0., 0., 1.];
        }
        self.terminal_renderer
            .as_ref()
            .map_or([0.0, 0.0, 0.0, 1.0], TerminalRenderer::background_rgba)
    }

    /// Builds the protocol state, client socket, and display event source.
    pub(super) fn new(
        event_loop: &mut EventLoop<'static, Self>,
        display: Display<Self>,
        config: &Config,
        role: view::Role,
    ) -> Result<Self> {
        let (private_socket, viewer) = match role {
            view::Role::Session(path) => (Some(path), None),
            view::Role::Viewer(viewer) => (None, viewer),
        };
        let headless = private_socket.is_some();
        let bindings = compositor_input::Bindings::resolve(&config.bindings)?;
        let pane_style = PaneStyle::new(&config.compositor.style)?;
        let display_handle = display.handle();
        if headless {
            cast::register(&display_handle);
        }
        let compositor_state = CompositorState::new::<Self>(&display_handle);
        let shm_state = ShmState::new::<Self>(
            &display_handle,
            [smithay::reexports::wayland_server::protocol::wl_shm::Format::Abgr8888],
        );
        let history = if headless {
            Some(clipboard::History::open_shared(&config.clipboard)?)
        } else {
            None
        };
        let clipboard = clipboard::Clipboard::new(event_loop, &display_handle, history)?;
        let data_device_state = DataDeviceState::new::<Self>(&display_handle);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&display_handle);
        let xdg_shell_state = XdgShellState::new::<Self>(&display_handle);
        let xdg_foreign_state = XdgForeignState::new::<Self>(&display_handle);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&display_handle);
        let scale_manager = smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<
            Self,
        >(&display_handle);
        let viewporter_state = ViewporterState::new::<Self>(&display_handle);
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&display_handle);

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(&display_handle, "ratspace");
        seat.add_keyboard(
            xkb_config(&config.keyboard),
            config.keyboard.repeat_delay,
            config.keyboard.repeat_rate,
        )
        .context("create Wayland keyboard")?;
        seat.add_pointer();

        let socket_name = if let Some(path) = private_socket {
            let listener = ListeningSocket::bind_absolute(path.clone())
                .context("create Wayland listening socket")?;
            event_loop
                .handle()
                .insert_source(
                    Generic::new(listener, Interest::READ, Mode::Level),
                    |_, listener, state| {
                        while let Some(stream) = listener.accept()? {
                            let pid = rustix::net::sockopt::socket_peercred(&stream)?
                                .pid
                                .as_raw_nonzero()
                                .get() as u32;
                            let managed = state.status_provider.as_ref().and_then(bar::Source::pid)
                                == Some(pid);
                            state.display_handle.insert_client(
                                stream,
                                Arc::new(ClientState::new(
                                    state.wayland_clients.clone(),
                                    pid,
                                    managed,
                                )),
                            )?;
                        }
                        Ok(PostAction::Continue)
                    },
                )
                .context("register Wayland listener")?;
            path.into_os_string()
        } else {
            Default::default()
        };
        event_loop
            .handle()
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // This event source owns the display for the compositor lifetime.
                    state.dispatching_clients = true;
                    let result = unsafe { display.get_mut().dispatch_clients(state) };
                    state.dispatching_clients = false;
                    result?;
                    state.display_handle.flush_clients()?;
                    Ok(PostAction::Continue)
                },
            )
            .context("register Wayland display")?;

        let (signal, output) = smithay::reexports::calloop::ping::make_ping()?;
        event_loop
            .handle()
            .insert_source(output, |(), _, state| state.output_ready = true)
            .map_err(|error| anyhow::anyhow!("watch pane output: {error:?}"))?;

        Ok(Self {
            voice: config.voice.clone(),
            dictation: None,
            window_groups: config.window_groups.clone(),
            host: PaneHost {
                headless,
                signal,
                display: socket_name,
                x11_display: None,
                activation: None,
                environment: config.env.clone(),
                components: config.components.clone(),
            },
            display_handle,
            wayland_clients: Default::default(),
            dispatching_clients: false,
            stopped: false,
            start_time: Instant::now(),
            output_size: (1, 1),
            output: None,
            compositor_state,
            shm_state,
            dmabuf_state: None,
            dmabuf_importer: None,
            data_device_state,
            host_locks: None,
            clipboard,
            _output_manager_state: output_manager_state,
            seat_state,
            seat,
            #[cfg(feature = "tty")]
            keyboards: Vec::new(),
            xdg_shell_state,
            xdg_foreign_state,
            pending_toplevels: Vec::new(),
            layer_shell_state,
            popups: PopupManager::default(),
            popup_grab: None,
            layer_focus: None,
            layer_pointer_buttons: HashSet::new(),
            overlay_pointer_buttons: HashSet::new(),
            _viewporter_state: viewporter_state,
            _scale_manager: scale_manager,
            density: Default::default(),
            _cursor_shape_state: cursor_shape_state,
            desktop: Space::default(),
            window_panes: Vec::new(),
            api: api::WorkspaceApi::default(),
            alerts: Default::default(),
            inbox: crate::notifications::Inbox::new(config.notifications.clone()),
            notification_requests: None,
            xwayland: None,
            checkpoints: None,
            lease: None,
            automatic_session: false,
            closing_panes: HashSet::new(),
            inherited_helpers: Vec::new(),
            pty_reapers: Vec::new(),
            app_focus: None,
            fullscreen: None,
            fullscreen_zoom: None,
            terminal_visible_panes: HashSet::new(),
            window_fade: None,
            pointer_location: None,
            touchscreen: Default::default(),
            hover_focus_enabled: config.pointer.hover_focus,
            hover_focus_delay_ms: config.pointer.hover_focus_delay_ms,
            pending_hover: None,
            tty_pointer: None,
            cursor_image: smithay::input::pointer::CursorImageStatus::default_named(),
            touchpad_scroll_speed: config.pointer.touchpad_scroll_speed,
            terminal_scroll: Default::default(),
            output_ready: false,
            terminal_dirty: false,
            tab_swipe: touchpad::TabSwipe::default(),
            shell_poll_cursor: 0,
            next_title_check: Instant::now(),
            hovered_terminal: None,
            selecting: None,
            terminal_mouse_button: None,
            dragged_pane: None,
            drag_offset: (0, 0),
            resize_drag: None,
            drag_target_pane: None,
            split_stroke: None,
            drag_preview_area: None,
            pane_animations: FxHashMap::default(),
            last_pane_animation_frame: None,
            pending_pane_geometry: None,
            floating_exit: None,
            tab_transition: None,
            startup_splash: false,
            splash: None,
            splash_tool: None,
            forwarded_keys: HashSet::new(),
            compose: compose::Compose::new(),
            shell_key_repeat: None,
            keyboard_layout: config.keyboard.layout.clone(),
            keyboard_options: config.keyboard.options.clone(),
            keyboard_repeat_delay: Duration::from_millis(config.keyboard.repeat_delay.max(0) as u64),
            keyboard_repeat_rate: config.keyboard.repeat_rate.max(0),
            redraw_requester: None,
            system_keys: Default::default(),
            #[cfg(feature = "lock")]
            locker: locker::Locker::new(config.spacelock.clone()),
            bindings,
            pane_mode: None,
            pane_repeat: None,
            leader_pressed_at: None,
            bar_key: None,
            bar_animation: bar::BarAnimation::default(),
            gravity: None,
            jump: None,
            minimap: None,
            tab_notice: None,
            notice: None,
            command_popups: Vec::new(),
            status_provider: None,
            bar: config.bar.clone(),
            edge_revealed: false,
            layer_insets: [0; 4],
            attachment: None,
            cast: cast::Capture::new(&config.pointer),
            viewer,
            render_node: None,
            session_gpu: None,
            pixman: None,
            status_blocks: Vec::new(),
            status_ready_at: None,
            pane_style,
            multiplexer: None,
            terminal_renderer: None,
            wallpapers: crate::output::wallpaper::Wallpapers::new(&config.theme),
            space: space::Space::default(),
            tour_settings: config.tour.clone(),
            animations: config.compositor.animations,
            star_interval: config.theme.space.interval(),
            meteors: Default::default(),
            max_fps: config.output.max_fps,
            detach_on_close: config.compositor.detach_on_close,
            discard_checkpoint: false,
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
    pub(crate) fn set_output_size(
        &mut self,
        width: i32,
        height: i32,
        scale_factor: f64,
    ) -> Result<()> {
        let old_size = self.output_size;
        if old_size != (width, height) {
            self.gravity = None;
            self.stop_tour(false);
            self.jump = None;
            self.space.bookmark_menu = None;
        }
        if self.space.visible
            && (self.space.transition.is_some() || self.space.camera_animation.is_some())
        {
            self.finish_space_animations()?;
        }
        self.output_size = (width.max(1), height.max(1));
        self.inbox.hide_banners();
        if let Some(toasts) = self
            .terminal_renderer
            .as_mut()
            .and_then(|r| r.toasts.as_mut())
        {
            toasts.groups.clear();
        }
        if let Some(viewer) = &mut self.viewer {
            viewer.resize(
                self.output_size,
                scale_factor,
                self.tty_pointer.is_some(),
                self.render_node,
                self.output
                    .as_ref()
                    .and_then(|output| output.current_mode()),
            )?;
            if self.tty_pointer.is_some() && self.pointer_location.is_none() {
                // A previous viewer may have left a different keyboard lock state.
                let caps = self
                    .seat
                    .get_keyboard()
                    .is_some_and(|k| k.modifier_state().caps_lock);
                self.forward(crate::session::wire::Request::CapsLock(caps));
            }
        }
        if self.tty_pointer.is_some() && self.pointer_location.is_none() {
            self.pointer_location = Some((
                f64::from(width.max(1)) / 2.0 / scale_factor,
                f64::from(height.max(1)) / 2.0 / scale_factor,
            ));
        }
        self.pane_animations.clear();
        self.floating_exit = None;
        self.tab_transition = None;
        self.fullscreen_zoom = None;
        self.pending_pane_geometry = None;
        self.dragged_pane = None;
        self.resize_drag = None;
        self.drag_target_pane = None;
        self.split_stroke = None;
        self.drag_preview_area = None;
        if let Some(output) = &self.output {
            output.change_current_state(
                Some(smithay::output::Mode {
                    size: self.output_size.into(),
                    refresh: output.current_mode().map_or(60_000, |mode| mode.refresh),
                }),
                None,
                Some(smithay::output::Scale::Fractional(scale_factor)),
                None,
            );
        }
        self.reset_density(scale_factor);
        self.arrange_layers();
        if let Some(renderer) = &mut self.terminal_renderer {
            if self.space.visible && old_size != self.output_size {
                self.space
                    .resize_viewport(renderer, old_size, self.output_size)?;
            } else {
                renderer.resize(self.output_size.0, self.output_size.1);
            }
            if let Some(splash) = &self.splash {
                renderer.start_splash(
                    self.output_size.0,
                    self.output_size.1,
                    splash.logo_step,
                    splash.star_tick,
                )?;
            }
            self.resize_terminal()?;
        }
        self.desktop.refresh();
        Ok(())
    }

    /// Registers the output and maps it into the desktop space.
    pub(crate) fn install_output(&mut self, output: Output) {
        self.desktop.map_output(&output, (0, 0));
        self.output = Some(output);
        self.desktop.refresh();
    }

    /// Installs DMA-BUF protocol state and the renderer used to validate imports.
    pub(crate) fn install_dmabuf_support(
        &mut self,
        node: Option<smithay::backend::drm::DrmNode>,
        dmabuf_state: DmabufState,
        importer: DmabufImporter,
    ) {
        self.render_node = node
            .filter(|_| std::env::var_os("RATSPACE_DISABLE_GPU").is_none())
            .map(|n| n.dev_id());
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
    pub(crate) fn set_redraw_requester(&mut self, requester: RedrawRequester) {
        self.redraw_requester = Some(requester);
    }

    /// Requests a frame from the host window when terminal or surface content changes.
    pub(super) fn request_redraw(&self) {
        if let Some(requester) = &self.redraw_requester {
            let detached = self.checkpoints.is_some() && self.attachment.is_none();
            requester((!detached).then(|| self.frame_rate_mhz()));
        }
    }

    /// Sends an error to the event loop and stops further processing.
    pub(crate) fn stop_with_error(&mut self, error: anyhow::Error) {
        if self.failure.is_none() {
            self.failure = Some(error);
        }
        self.stop();
    }

    /// Flushing a disconnected client can destroy its resources. Never do that
    /// recursively from a Wayland callback, especially during window teardown.
    /// The display event source flushes once after dispatch returns.
    fn flush_clients(&mut self) -> std::io::Result<()> {
        if self.dispatching_clients {
            return Ok(());
        }
        self.display_handle.flush_clients()
    }

    /// Returns the Wayland display handle used to publish backend globals.
    pub(crate) fn display_handle(&self) -> &DisplayHandle {
        &self.display_handle
    }

    #[cfg(feature = "tty")]
    pub(crate) fn enable_software_cursor(
        &mut self,
        reload: impl Fn(&crate::config::PointerConfig) -> Result<()> + 'static,
    ) {
        self.tty_pointer = Some(Box::new(reload));
    }

    pub(crate) fn space_resize_cursor(&self) -> bool {
        let Some(location) = self.pointer_location else {
            return false;
        };
        self.space.visible
            && self.fullscreen.is_none()
            && (matches!(self.space.drag, Some(space::Drag::Resize { .. })) || {
                let world = self.space_point(location);
                self.space
                    .at(
                        world.0,
                        world.1,
                        &self.window_panes,
                        &self.terminal_visible_panes,
                    )
                    .is_some_and(|target| self.space_resize_hit(&target, world).is_some())
            })
    }

    pub(crate) fn pointer_cursor(
        &self,
    ) -> Option<((f64, f64), smithay::input::pointer::CursorImageStatus)> {
        if self.locked() || self.gravity.is_some() {
            return Some(((0., 0.), smithay::input::pointer::CursorImageStatus::Hidden));
        }
        let location = self.pointer_location?;
        // A client may have hidden the mouse or supplied a custom cursor at
        // its old position. Touch has its own focus and never enters that surface.
        let image = if self.touchscreen.cursor_active {
            smithay::input::pointer::CursorImageStatus::default_named()
        } else if let Some(viewer) = &self.viewer {
            viewer.cursor.clone()
        } else if let Some(icon) = self.cast.picker_cursor() {
            smithay::input::pointer::CursorImageStatus::Named(icon)
        } else if let Some(selection) = &self.space.snapshots {
            use smithay::input::pointer::{CursorIcon, CursorImageStatus};
            CursorImageStatus::Named(if selection.selecting() {
                CursorIcon::Crosshair
            } else {
                CursorIcon::Default
            })
        } else if self.split_stroke.is_some()
            || matches!(self.space.drag, Some(space::Drag::Marquee { .. }))
        {
            smithay::input::pointer::CursorImageStatus::Named(
                smithay::input::pointer::CursorIcon::Crosshair,
            )
        } else if self.over_minimap(location) {
            use smithay::input::pointer::{CursorIcon, CursorImageStatus};
            CursorImageStatus::Named(if self.overlay_pointer_buttons.contains(&0x110) {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            })
        } else if self.dragging_file() {
            smithay::input::pointer::CursorImageStatus::Named(
                smithay::input::pointer::CursorIcon::Copy,
            )
        } else if self.space_resize_cursor() {
            smithay::input::pointer::CursorImageStatus::Named(
                smithay::input::pointer::CursorIcon::NwseResize,
            )
        } else if self.surface_at_pointer(location).is_some()
            || self
                .seat
                .get_pointer()
                .is_some_and(|pointer| pointer.is_grabbed() && pointer.current_focus().is_some())
        {
            self.cursor_image.clone()
        } else if self.hovered_terminal.is_some() && self.link_modifier() {
            smithay::input::pointer::CursorImageStatus::Named(
                smithay::input::pointer::CursorIcon::Pointer,
            )
        } else {
            smithay::input::pointer::CursorImageStatus::default_named()
        };
        Some((location, image))
    }

    fn set_pointer_location(&mut self, location: (f64, f64)) -> (f64, f64) {
        let old = self.pointer_location.replace(location);
        self.update_bar_edge(location.1);
        if old != Some(location)
            && (self.tty_pointer.is_some()
                || self.touchscreen.cursor_active && self.viewer.is_some()
                || (self.cast.active() && self.cast.cursor_moved())
                || matches!(
                    self.cursor_image,
                    smithay::input::pointer::CursorImageStatus::Surface(_)
                ))
        {
            self.request_redraw();
        }
        location
    }

    fn empty_tab_sky(&self) -> bool {
        !self.space.visible
            && self.splash.is_none()
            && self.wallpapers.multiplexer.image.is_none()
            && self
                .multiplexer
                .as_ref()
                .is_some_and(Multiplexer::active_tab_empty)
    }

    fn space_sky(&self) -> bool {
        self.space.visible && self.wallpapers.space.image.is_none()
    }

    pub(crate) fn wallpaper(&self) -> Option<&crate::output::wallpaper::WallpaperImage> {
        match (self.space.visible, self.fullscreen.is_some()) {
            (false, _) => self.wallpapers.multiplexer.image.as_ref(),
            (true, false) => self.wallpapers.space.image.as_ref(),
            (true, true) => None,
        }
    }

    /// Returns the terminal's Smithay memory buffer when terminal rendering is ready.
    pub(crate) fn terminal_pixels(&self) -> Option<&MemoryRenderBuffer> {
        if let Some(viewer) = &self.viewer {
            return match viewer.frame.as_ref()? {
                crate::output::shared::ViewFrame::Memory(frame) => Some(&frame.pixels),
                _ => None,
            };
        }
        self.terminal_renderer
            .as_ref()
            .map(TerminalRenderer::pixels)
    }

    /// Start the splash after the shell is ready, without delaying its startup.
    pub(in crate::compositor) fn start_splash(&mut self) -> Result<()> {
        if self.detached() {
            return Ok(());
        }
        let idle = self
            .multiplexer
            .as_ref()
            .is_some_and(Multiplexer::all_panes_closed);
        if !self.animations.enabled && !idle {
            return Ok(());
        }
        let renderer = self
            .terminal_renderer
            .as_mut()
            .context("terminal renderer not initialized")?;
        let logo_step = intro::step(Duration::ZERO, self.animations.startup);
        renderer.start_splash(self.output_size.0, self.output_size.1, logo_step, 0)?;
        let now = Instant::now();
        self.splash = Some(Splash {
            idle,
            started: now,
            last_frame: now,
            logo_step,
            star_tick: 0,
        });
        self.request_redraw();
        Ok(())
    }

    fn idle(&self) -> bool {
        if self.detached() {
            return self
                .multiplexer
                .as_ref()
                .is_some_and(Multiplexer::all_panes_closed);
        }
        self.splash.as_ref().is_some_and(|s| s.idle)
    }

    fn return_to_splash(&mut self) -> Result<()> {
        self.jump = None;
        self.cancel_dictation();
        self.fullscreen = None;
        self.set_app_focus(None);
        self.shell_key_repeat = None;
        self.pane_mode = None;
        self.notice = None;
        self.set_leader_down(false);
        self.bar_key = None;
        self.pane_repeat = None;
        self.tab_transition = None;
        self.fullscreen_zoom = None;
        self.pane_animations.clear();
        self.pending_pane_geometry = None;
        self.window_fade = None;
        if self.space.visible
            && let Some(renderer) = self.terminal_renderer.as_mut()
        {
            renderer.set_font_size(self.space.mux_font_size)?;
        }
        let bookmarks = std::mem::take(&mut self.space.bookmarks);
        self.space = Default::default();
        self.space.bookmarks = bookmarks;
        self.start_splash()
    }

    fn splash_key_at(&self, point: (f64, f64)) -> Option<crossterm::event::KeyCode> {
        let scale = self
            .output
            .as_ref()
            .map_or(1., |o| o.current_scale().fractional_scale());
        self.terminal_renderer
            .as_ref()?
            .splash_key_at(point.0 * scale, point.1 * scale)
    }

    pub(super) fn dismiss_splash(&mut self) {
        if self.splash.take().is_some() {
            if let Some(renderer) = &mut self.terminal_renderer {
                renderer.end_splash();
            }
            self.request_redraw();
        }
    }

    pub(in crate::compositor) fn animate_splash(&mut self) -> Result<()> {
        let Some(splash) = &mut self.splash else {
            return Ok(());
        };
        let now = Instant::now();
        let elapsed = now.duration_since(splash.started);
        if !splash.idle && (!self.animations.enabled || elapsed >= SPLASH_DURATION) {
            self.dismiss_splash();
            return Ok(());
        }
        let (step, star_tick) = if self.animations.enabled {
            let step = intro::step(elapsed, self.animations.startup);
            let tick = self.star_interval.map_or(0, |interval| {
                (elapsed.as_millis() / interval.as_millis()).wrapping_mul(2) as u8
            });
            (step, tick)
        } else {
            (intro::END, 0)
        };
        if step != splash.logo_step || star_tick != splash.star_tick {
            splash.logo_step = step;
            splash.star_tick = star_tick;
            self.terminal_renderer
                .as_mut()
                .context("terminal renderer not initialized")?
                .draw_splash(step, star_tick)?;
            splash.last_frame = now;
            self.request_redraw();
        } else if !splash.idle
            && elapsed >= SPLASH_DURATION - SPLASH_FADE_DURATION
            && now.duration_since(splash.last_frame) >= Duration::from_millis(16)
        {
            splash.last_frame = now;
            self.request_redraw();
        }
        Ok(())
    }

    pub(crate) fn splash_overlay(&self) -> Option<(&MemoryRenderBuffer, (f64, f64), f32)> {
        let elapsed = self.splash.as_ref()?.started.elapsed();
        let opacity = if self.idle() {
            1.0
        } else {
            (SPLASH_DURATION.saturating_sub(elapsed).as_secs_f32()
                / SPLASH_FADE_DURATION.as_secs_f32())
            .clamp(0.0, 1.0)
        };
        let pixels = self.terminal_renderer.as_ref()?.splash_pixels()?;
        Some((
            pixels,
            (f64::from(self.output_size.0), f64::from(self.output_size.1)),
            opacity,
        ))
    }

    pub(crate) fn gpu_frame(&self) -> Option<&crate::output::shared::gpu::GpuFrame> {
        match self.viewer.as_ref()?.frame.as_ref()? {
            crate::output::shared::ViewFrame::Gpu(frame) => Some(frame),
            _ => None,
        }
    }

    /// Pixel area occupied by the terminal grid before mapping it to the output.
    pub(crate) fn terminal_source_size(&self) -> (f64, f64) {
        if let Some(frame) = self.viewer.as_ref().and_then(|v| v.frame.as_ref()) {
            let size = match frame {
                crate::output::shared::ViewFrame::Memory(frame) => frame.size,
                crate::output::shared::ViewFrame::Gpu(frame) => frame.size,
            };
            return (f64::from(size.0), f64::from(size.1));
        }
        if self.space.visible && self.fullscreen.is_none() {
            return (f64::from(self.output_size.0), f64::from(self.output_size.1));
        }
        let Some(renderer) = self.terminal_renderer.as_ref() else {
            return (f64::from(self.output_size.0), f64::from(self.output_size.1));
        };
        let (cols, rows) = renderer.cell_size();
        let (width, height) = renderer.cell_pixel_size();
        (
            (usize::from(cols) * width).min(self.output_size.0 as usize) as f64,
            (usize::from(rows) * height).min(self.output_size.1 as usize) as f64,
        )
    }

    /// Vertical origin of a bar element in physical output pixels.
    pub(crate) fn bar_y(&self, height: usize) -> f64 {
        match self.bar.position {
            BarPosition::Top => 0.0,
            BarPosition::Bottom => (f64::from(self.output_size.1) - height as f64).max(0.0),
        }
    }

    /// The workspace overlay, its physical size, and fade-in opacity.
    pub(crate) fn tab_overlay(&self) -> Option<(&MemoryRenderBuffer, (usize, usize), f32)> {
        if self.bar.layer() || self.bar.visibility == crate::config::BarVisibility::Hidden {
            return None;
        }
        let opacity = self.bar_opacities_at(Instant::now()).0;
        let renderer = self.terminal_renderer.as_ref()?;
        let (buffer, size) = renderer.tab_pixels();
        (size.0 > 0 && opacity > 0.0).then_some((buffer, size, opacity))
    }

    /// Notice buffer, physical size, horizontal source offset, and opacity.
    pub(crate) fn notice_overlay(
        &self,
    ) -> Option<(&MemoryRenderBuffer, (usize, usize), usize, f32)> {
        if self.integrated_panel() && self.link_hint().is_none() {
            return None;
        }
        let (buffer, size, offset) = self.terminal_renderer.as_ref()?.notice_pixels();
        if self.space.snapshots.is_some() || self.link_hint().is_some() {
            return (size.0 > 0).then_some((buffer, size, offset, 1.0));
        }
        let (started, _) = self.notice?;
        let now = Instant::now();
        let tabs = self.notice_visibility(now);
        let opacity = if self.animations.enabled {
            notice_overlay_opacity(started, now, self.pane_mode.is_some(), tabs)
        } else if self.pane_mode.is_some() {
            1.0
        } else {
            tabs
        };
        (size.0 > 0 && opacity > 0.0).then_some((buffer, size, offset, opacity))
    }

    /// Status blocks fade in while the configured gesture is held.
    pub(crate) fn status_overlay(
        &self,
    ) -> Option<(&MemoryRenderBuffer, (usize, usize), usize, f32)> {
        let opacity = self.bar_opacities_at(Instant::now()).1;
        let (buffer, size, offset) = self.terminal_renderer.as_ref()?.status_pixels();
        (size.0 > 0 && opacity > 0.0).then_some((buffer, size, offset, opacity))
    }

    /// Returns the logical size of an output mapped into the compositor space.
    pub(crate) fn output_geometry_size(&self, output: &Output) -> Option<Size<i32, Logical>> {
        self.desktop
            .output_geometry(output)
            .map(|geometry| geometry.size)
    }

    /// Completes frame callbacks and flushes Wayland clients after presenting output.
    pub(crate) fn send_frame_callbacks(&mut self, output: &Output) {
        {
            let map = smithay::desktop::layer_map_for_output(output);
            for layer in map.layers().filter(|layer| self.layer_visible(layer)) {
                layer.send_frame(
                    output,
                    self.start_time.elapsed(),
                    Some(Duration::ZERO),
                    |_, _| Some(output.clone()),
                );
            }
        }
        for window in self.desktop.elements() {
            if let Some(top) = window.toplevel()
                && !self.window_needs_frame(top.wl_surface(), output)
            {
                continue;
            }
            window.send_frame(
                output,
                self.start_time.elapsed(),
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
        if let smithay::input::pointer::CursorImageStatus::Surface(surface) = &self.cursor_image {
            smithay::desktop::utils::send_frames_surface_tree(
                surface,
                output,
                self.start_time.elapsed(),
                Some(std::time::Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
        self.desktop.refresh();
        self.popups.cleanup();
        if self
            .popup_grab
            .as_ref()
            .is_some_and(|grab| grab.has_ended())
        {
            self.release_popup_grab(None);
            if let Some(keyboard) = self.seat.get_keyboard() {
                let focus = self.layer_focus.clone().or_else(|| self.app_focus.clone());
                keyboard.set_focus(self, focus, smithay::utils::SERIAL_COUNTER.next_serial());
            }
        }
        let _ = self.display_handle.flush_clients();
    }

    /// Stops the compositor event loop when the host output closes.
    pub(crate) fn stop(&mut self) {
        self.stopped = true;
    }
}
