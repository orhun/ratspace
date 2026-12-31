//! Standalone ext-session-lock-v1 client. No fallback to a regular window.
use anyhow::{Context, Result, bail};
use clap::Parser;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    output::{OutputHandler, OutputState},
    reexports::{calloop::EventLoop, calloop_wayland_source::WaylandSource},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
        SessionLockSurfaceConfigure,
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use spacelock::{Animation, Config, Lock, Position, Scene, Shader};
use std::time::Instant;
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{
        wl_keyboard::WlKeyboard, wl_output::WlOutput, wl_seat::WlSeat, wl_shm,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use zeroize::Zeroize;

#[derive(Parser)]
#[command(version, about)]
struct Options {
    /// Browse effects in this terminal without locking the screen.
    #[arg(long)]
    preview: bool,
    #[arg(long, value_enum, default_value = "random")]
    animation: Animation,
    /// Animated colour effect applied to the ratspace lettering.
    #[arg(long, value_enum, default_value = "random")]
    shader: Shader,
    /// Position of the ASCII wordmark.
    #[arg(long, value_enum, default_value = "center")]
    position: Position,
}

struct Screen {
    output: WlOutput,
    surface: SessionLockSurface,
    viewport: Option<WpViewport>,
    size: (i32, i32),
    image: Option<Scene>,
    ready: bool,
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
    }
}

impl Screen {
    fn paint(&mut self, qh: &QueueHandle<App>, lock: &Lock, pool: &mut SlotPool) -> Result<()> {
        let Some(scene) = self.image.as_mut().filter(|_| self.ready) else {
            return Ok(());
        };
        let surface = self.surface.wl_surface();
        let (w, h) = if let Some(viewport) = &self.viewport {
            viewport.set_destination(self.size.0, self.size.1);
            scene.size()
        } else {
            self.size
        };
        let (buffer, canvas) = pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888)?;
        lock.draw(scene);
        if self.viewport.is_some() {
            canvas.copy_from_slice(scene.bytes());
        } else {
            let (sw, sh) = scene.size();
            for (n, pixel) in canvas.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = (n % w as usize) * sw as usize / w as usize;
                let y = (n / w as usize) * sh as usize / h as usize;
                pixel.copy_from_slice(&scene.pixels()[y * sw as usize + x].to_ne_bytes());
            }
        }
        surface.damage(0, 0, i32::MAX, i32::MAX);
        surface.frame(qh, surface.clone());
        buffer.attach_to(surface)?;
        surface.commit();
        self.ready = false;
        Ok(())
    }
}

struct App {
    registry: RegistryState,
    compositor: CompositorState,
    outputs: OutputState,
    seats: SeatState,
    keyboards: Vec<(WlSeat, WlKeyboard)>,
    shm: Shm,
    viewporter: Option<WpViewporter>,
    session: SessionLock,
    screens: Vec<Screen>,
    lock: Lock,
    finished: bool,
}

fn main() -> Result<()> {
    let opts = Options::parse();
    if opts.preview {
        return Ok(spacelock::preview_at(
            opts.animation,
            opts.shader,
            opts.position,
        )?);
    }
    let conn = Connection::connect_to_env().context("connect to the Wayland compositor")?;
    let (globals, queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let mut event_loop = EventLoop::<App>::try_new()?;
    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|_| anyhow::anyhow!("register Wayland connection"))?;
    let shm = Shm::bind(&globals, &qh)?;
    let mut pool = SlotPool::new(720 * 480 * 4, &shm)?;
    let mut app = App {
        registry: RegistryState::new(&globals),
        compositor: CompositorState::bind(&globals, &qh)?,
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        keyboards: vec![],
        shm,
        viewporter: globals.bind(&qh, 1..=1, ()).ok(),
        session: SessionLockState::new(&globals, &qh)
            .lock(&qh)
            .context("this compositor does not support ext-session-lock-v1")?,
        screens: vec![],
        lock: Lock::from_config(&Config {
            animation: vec![opts.animation],
            shader: vec![opts.shader],
            position: opts.position,
            ..Config::default()
        }),
        finished: false,
    };
    for output in app.outputs.outputs().collect::<Vec<_>>() {
        app.new_output(&conn, &qh, output);
    }
    let mut next = Instant::now();
    loop {
        event_loop.dispatch(next.saturating_duration_since(Instant::now()), &mut app)?;
        if app.finished {
            bail!("compositor refused or ended the session lock");
        }
        if Instant::now() < next {
            continue;
        }
        if app.session.is_locked() && app.lock.poll() {
            app.session.unlock();
            conn.roundtrip()?;
            return Ok(());
        }
        next = Instant::now() + app.lock.frame_interval();
        for screen in &mut app.screens {
            screen.paint(&qh, &app.lock, &mut pool)?;
        }
        conn.flush()?;
    }
}

impl SessionLockHandler for App {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {}

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.finished = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        config: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        if let Some(screen) = self
            .screens
            .iter_mut()
            .find(|s| s.surface.wl_surface() == surface.wl_surface())
        {
            let (w, h) = config.new_size;
            if w == 0 || h == 0 || w > 65536 || h > 65536 {
                return;
            }
            screen.size = (w as i32, h as i32);
            if let Some(image) = &mut screen.image {
                image.resize(w as i32, h as i32);
            } else {
                screen.image = Some(Scene::new(w as i32, h as i32));
            }
            screen.ready = true;
        }
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wayland_client::protocol::wl_output::Transform,
    ) {
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &WlSurface, _: u32) {
        if let Some(screen) = self
            .screens
            .iter_mut()
            .find(|s| s.surface.wl_surface() == surface)
        {
            screen.ready = true;
        }
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: WlOutput) {
        if self.screens.iter().any(|s| s.output == output) {
            return;
        }
        let surface =
            self.session
                .create_lock_surface(self.compositor.create_surface(qh), &output, qh);
        let viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(surface.wl_surface(), qh, ()));
        self.screens.push(Screen {
            output,
            surface,
            viewport,
            size: (0, 0),
            image: None,
            ready: false,
        });
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.screens.retain(|s| s.output != output);
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard
            && let Ok(keyboard) = self.seats.get_keyboard(qh, &seat, None)
        {
            self.keyboards.push((seat, keyboard));
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Keyboard
            && let Some(i) = self.keyboards.iter().position(|(s, _)| *s == seat)
        {
            use wayland_client::Proxy;
            let (_, kb) = self.keyboards.swap_remove(i);
            if kb.version() >= 3 {
                kb.release();
            }
            self.lock.clear();
        }
    }

    fn remove_seat(&mut self, c: &Connection, q: &QueueHandle<Self>, s: WlSeat) {
        self.remove_capability(c, q, s, Capability::Keyboard);
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
        self.lock.clear();
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        mut event: KeyEvent,
    ) {
        if self.session.is_locked() {
            self.lock.press(event.keysym, event.utf8.as_deref());
        }
        event.utf8.zeroize();
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        mut event: KeyEvent,
    ) {
        event.utf8.zeroize();
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        mut event: KeyEvent,
    ) {
        event.utf8.zeroize();
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState,];
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

wayland_client::delegate_noop!(App: ignore WpViewporter);
wayland_client::delegate_noop!(App: ignore WpViewport);
smithay_client_toolkit::delegate_compositor!(App);
smithay_client_toolkit::delegate_output!(App);
smithay_client_toolkit::delegate_session_lock!(App);
smithay_client_toolkit::delegate_shm!(App);
smithay_client_toolkit::delegate_registry!(App);
smithay_client_toolkit::delegate_seat!(App);
smithay_client_toolkit::delegate_keyboard!(App);
