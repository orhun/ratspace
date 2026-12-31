//! A single layer-shell surface with a non-interactive preview subsurface.
mod hover;
mod notice;
use super::{
    Action, Item, Model, Position, Settings, Tone, Update, draw::Painter, i3bar, system, workspace,
};
use anyhow::{Context, Result, ensure};
use chrono::Datelike;
use notice::Fade;
use serde_json::json;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_layer, delegate_output, delegate_pointer, delegate_registry,
    delegate_seat, delegate_shm, delegate_subcompositor,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{EventLoop, channel},
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{
            CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
    subcompositor::SubcompositorState,
};
use std::{
    io::BufRead,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

struct Panel {
    settings: Settings,
    model: Model,
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    pointer: Option<ThemedPointer>,
    layer: LayerSurface,
    shm: Shm,
    pool: SlotPool,
    width: u32,
    height: u32,
    scale: i32,
    painter: Option<Painter>,
    hover: hover::Hover,
    dirty: bool,
    pending: bool,
    twinkle: Option<Instant>,
    notice: Option<Fade>,
    tick: u32,
    exit: bool,
    actions: mpsc::SyncSender<Action>,
    provider: Option<i3bar::Provider>,
    blocks: Vec<i3bar::Block>,
    pressed: Option<Action>,
    scroll: f64,
    cursor: Option<CursorIcon>,
}

pub(super) fn run(
    mut settings: Settings,
    exclusive: bool,
    provider: Option<super::SummaryProvider>,
) -> Result<()> {
    let conn = Connection::connect_to_env().context("connect to a Wayland display")?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let mut event_loop = EventLoop::<Panel>::try_new()?;
    let handle = event_loop.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let subs = SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh).ok();
    let shell =
        LayerShell::bind(&globals, &qh).context("this compositor needs wlr-layer-shell support")?;
    let shm = Shm::bind(&globals, &qh)?;
    let layer = shell.create_layer_surface(
        &qh,
        compositor.create_surface(&qh),
        Layer::Top,
        Some("spacebar"),
        None,
    );
    let anchor = match settings.position {
        Position::Top => Anchor::TOP,
        Position::Bottom => Anchor::BOTTOM,
    };
    layer.set_anchor(Anchor::LEFT | Anchor::RIGHT | anchor);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    let height = settings.theme.height;
    layer.set_size(0, height);
    layer.set_exclusive_zone(if exclusive { height as i32 } else { 0 });
    layer.commit();
    let pool = SlotPool::new(4096, &shm)?;
    let (tx, rx) = channel::sync_channel(32);
    let socket = std::env::var_os("RATSPACE_SOCKET")
        .filter(|_| settings.integration)
        .map(PathBuf::from);
    if socket.is_none() {
        settings.on_click.clear();
    }
    if let Some(path) = &socket
        && settings.modules().any(|name| {
            matches!(
                name,
                "tabs"
                    | "session"
                    | "remotes"
                    | "mode"
                    | "layout"
                    | "activity"
                    | "attention"
                    | "components"
                    | "pane"
                    | "panes"
                    | "live"
            ) || super::config::component_label(name).is_some()
        })
    {
        workspace::subscribe(path, tx.clone())?;
    }
    if provider.is_some() {
        let control = tx.clone();
        thread::Builder::new()
            .name("spacebar-control".into())
            .spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    let Ok(state) = serde_json::from_str(&line) else {
                        break;
                    };
                    if control.send(Update::Panel(state)).is_err() {
                        return;
                    }
                }
                let _ = control.send(Update::Exit);
            })?;
    }
    let report = provider.is_some() && settings.integration;
    let mut previous = Vec::new();
    system::start(&settings, socket.clone(), tx.clone(), provider)?;
    let integrated = socket.is_some();
    let (actions, commands) = mpsc::sync_channel(8);
    thread::Builder::new()
        .name("spacebar-clicks".into())
        .spawn(move || {
            for action in commands {
                match action {
                    Action::Api(method, params) => {
                        if let Some(path) = &socket
                            && let Err(error) = workspace::call(path, method, params)
                        {
                            eprintln!("spacebar: {method}: {error}");
                        }
                    }
                    Action::ReadLatency => {
                        if let Some(path) = &socket {
                            let rows = workspace::call(path, "workspace.imports", json!({}))
                                .map(|v| workspace::latencies(&v))
                                .unwrap_or_default();
                            if tx.send(Update::Latencies(rows)).is_err() {
                                break;
                            }
                        }
                    }
                    Action::Command(cmd) => {
                        let _ = std::process::Command::new("sh")
                            .args(["-c", &cmd])
                            .stdout(std::process::Stdio::null())
                            .stdin(std::process::Stdio::null())
                            .status();
                    }
                    _ => {}
                }
            }
        })?;
    let provider = if settings.has("i3status") {
        let source = i3bar::Provider::spawn(&settings.i3status.command).unwrap_or_else(|error| {
            eprintln!("spacebar: {error:#}");
            None
        });
        if let Some((provider, events)) = source {
            handle
                .insert_source(events, |ev, _, panel| {
                    if let channel::Event::Msg(ev) = ev {
                        panel.status(ev);
                    }
                })
                .map_err(|e| e.error)?;
            Some(provider)
        } else {
            None
        }
    } else {
        None
    };
    let mut panel = Panel {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        layer,
        pool,
        settings,
        compositor,
        width: 0,
        height,
        scale: 1,
        model: Model::default(),
        actions,
        provider,
        blocks: vec![],
        pointer: None,
        painter: None,
        hover: hover::Hover::new(subs),
        pressed: None,
        scroll: 0.,
        cursor: None,
        dirty: true,
        pending: false,
        twinkle: None,
        notice: None,
        tick: 0,
        exit: false,
    };
    handle
        .insert_source(rx, |ev, _, panel| {
            if let channel::Event::Msg(mut msg) = ev {
                if matches!(msg, Update::Exit) {
                    panel.exit = true;
                    return;
                }
                if let Update::Latencies(rows) = &msg {
                    if panel.hover.latency_due.is_some() && *rows != panel.model.latencies {
                        panel.model.update(msg, &panel.settings);
                        panel.hover.refresh();
                    }
                    return;
                }
                if panel.settings.theme.animate_notices
                    && let Update::Panel(state) = &mut msg
                {
                    Fade::change(
                        &mut panel.notice,
                        &panel.model.panel.notice,
                        &mut state.notice,
                        Instant::now(),
                    );
                }
                panel.dirty |= panel.model.update(msg, &panel.settings);
            }
        })
        .map_err(|e| e.error)?;
    WaylandSource::new(conn, queue)
        .insert(handle)
        .map_err(|e| e.error)?;
    let mut clock = panel.settings.has("clock").then(Instant::now);
    while !panel.exit {
        let now = Instant::now();
        if clock.is_some_and(|t| t <= now) {
            let fmt = &panel.settings.clock.format;
            let time = chrono::Local::now();
            let text = time.format(fmt).to_string();
            let mut item = Item::new(text, Tone::Normal);
            if let Ok(date) = time::Date::from_ordinal_date(time.year(), time.ordinal() as u16) {
                item = item.preview(super::preview::Preview::Calendar(date));
            }
            panel.dirty |= panel
                .model
                .update(Update::Module("clock".into(), Some(item)), &panel.settings);
            let period = if matches!(fmt.as_str(), "%H:%M" | "%a %d %b  %H:%M") {
                60000
            } else {
                1000
            };
            clock = Some(
                now + Duration::from_millis(
                    (period - time.timestamp_millis().rem_euclid(period)) as u64,
                ),
            );
        }
        let twinkle = panel.twinkle.is_some_and(|t| t <= now);
        let changed = panel.dirty;
        if (panel.dirty
            || twinkle
            || panel.notice.is_some()
            || panel.painter.as_ref().is_some_and(Painter::animating))
            && panel.width != 0
            && !panel.pending
        {
            let opacity = Fade::frame(&mut panel.notice, now);
            if opacity == Some(0) && panel.notice.is_none() {
                panel.model.panel.notice = None;
                panel.dirty = true;
            }
            panel.draw(&qh, twinkle, opacity)?;
            panel.dirty = false;
            panel.sync_hover(now);
        }
        if report && changed {
            let outputs = panel.model.outputs(&panel.settings, panel.painter.as_ref());
            if outputs != previous {
                use std::io::Write;
                let mut out = std::io::stdout().lock();
                serde_json::to_writer(&mut out, &outputs)?;
                writeln!(out)?;
                previous = outputs;
            }
        }
        if !panel.pending && panel.hover.due(now) {
            panel.draw_hover(&qh, now)?;
        }
        if panel.hover.latency_due.is_none() {
            panel.model.latencies.clear();
        } else if integrated && panel.hover.latency_due.is_some_and(|at| at <= now) {
            let _ = panel.actions.try_send(Action::ReadLatency);
            panel.hover.latency_due = Some(now + Duration::from_secs(5));
        }
        let wait = clock
            .into_iter()
            .chain(panel.hover.latency_due.filter(|_| integrated))
            .chain(panel.hover.next.filter(|_| !panel.pending))
            .chain(panel.twinkle.filter(|_| !panel.pending))
            .min()
            .map(|t| t.saturating_duration_since(Instant::now()));
        event_loop.dispatch(wait, &mut panel)?;
    }
    Ok(())
}

impl Panel {
    fn draw(&mut self, qh: &QueueHandle<Self>, twinkle: bool, opacity: Option<u8>) -> Result<()> {
        let scale = self.scale;
        let w = self.width.saturating_mul(scale as u32);
        let h = self.height.saturating_mul(scale as u32);
        ensure!(
            w <= 32768 && h <= 2048 && w * h <= 8 * 1024 * 1024,
            "invalid panel dimensions"
        );
        let fresh = self
            .painter
            .as_ref()
            .is_none_or(|p| !p.matches(w, h, scale));
        if fresh {
            self.painter = Some(Painter::new(&self.settings, w, h, scale)?);
        }
        let painter = self.painter.as_mut().unwrap();
        // A star-only frame reuses the rendered text, including its hit targets.
        let damage = if fresh || self.dirty {
            painter.update(&self.settings, &self.model)?
        } else {
            None
        };
        if !fresh && !twinkle && damage.is_none() && opacity.is_none() && !painter.animating() {
            return Ok(());
        }
        if twinkle {
            self.tick = self.tick.wrapping_add(1);
        }
        let (buffer, canvas) =
            self.pool
                .create_buffer(w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888)?;
        let animated = painter.paint(canvas, self.tick);
        let particles = painter.paint_particles(canvas);
        let notice = opacity.and_then(|a| painter.fade_notice(canvas, a));
        if animated.is_none() || !self.settings.theme.twinkle {
            self.twinkle = None;
        } else if twinkle || self.twinkle.is_none() {
            self.twinkle = Some(Instant::now() + Duration::from_millis(250));
        }
        let surface = self.layer.wl_surface();
        surface.set_buffer_scale(scale);
        if fresh {
            surface.damage_buffer(0, 0, w as i32, h as i32);
        } else {
            for (x, width) in damage
                .into_iter()
                .chain(notice)
                .chain(particles)
                .chain(animated.filter(|_| twinkle))
            {
                surface.damage_buffer(x, 0, width, h as i32);
            }
        }
        surface.frame(qh, surface.clone());
        buffer.attach_to(surface)?;
        self.layer.commit();
        self.pending = true;
        Ok(())
    }

    fn status(&mut self, event: i3bar::Event) {
        match event {
            i3bar::Event::Header(clicks) => {
                if let Some(provider) = self.provider.as_mut() {
                    provider.enable_clicks(clicks)
                }
            }
            i3bar::Event::Blocks(blocks) => {
                let items = blocks
                    .iter()
                    .enumerate()
                    .map(|(i, b)| {
                        let color = b
                            .color
                            .as_deref()
                            .and_then(|c| super::config::rgb(c).ok())
                            .map_or(Tone::Normal, Tone::Color);
                        let mut item =
                            Item::new(&b.full_text, if b.urgent { Tone::Warning } else { color })
                                .click(Action::Status(i));
                        item.identify("i3status", i);
                        item
                    })
                    .collect();
                self.blocks = blocks;
                self.model.modules.insert("i3status".into(), items);
                self.dirty = true;
            }
            i3bar::Event::End(error) => {
                eprintln!("spacebar: {error}");
                self.model.modules.remove("i3status");
                self.provider = None;
                self.dirty = true;
            }
        }
    }

    fn click(&mut self, action: Action, button: u32, at: (f64, f64)) {
        if let Action::Status(index) = action {
            if let Some(block) = self.blocks.get(index)
                && let Some(provider) = &mut self.provider
            {
                provider.click(&json!({"button":button,"name":block.name,"instance":block.instance,"x":at.0 as i32,"y":at.1 as i32,"modifiers":[]}));
            }
        } else if matches!(button, 4 | 5) && matches!(action, Action::Api("tab.focus", _)) {
            if let Some(tabs) = self.model.workspace.modules.get("tabs")
                && let Some(i) = tabs.iter().position(|tab| tab.selected)
            {
                let next = if button == 4 {
                    i + tabs.len() - 1
                } else {
                    i + 1
                };
                let _ = self
                    .actions
                    .try_send(tabs[next % tabs.len()].action.clone());
            }
        } else if button == 1 && action != Action::None {
            let _ = self.actions.try_send(action);
        }
    }
}

impl PointerHandler for Panel {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if event.surface != *self.layer.wl_surface() {
                continue;
            }
            let action = self
                .painter
                .as_ref()
                .map_or(Action::None, |p| p.hit(event.position.0));
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.hover.pointer = Some(event.position.0);
                    self.sync_hover(Instant::now());
                    let icon = if action == Action::None {
                        CursorIcon::Default
                    } else {
                        CursorIcon::Pointer
                    };
                    if self.cursor != Some(icon)
                        && let Some(pointer) = &self.pointer
                        && pointer.set_cursor(conn, icon).is_ok()
                    {
                        self.cursor = Some(icon);
                    }
                }
                PointerEventKind::Press { button, .. } => {
                    self.hover.leave();
                    let button = match button {
                        272 => 1,
                        273 => 3,
                        274 => 2,
                        _ => continue,
                    };
                    // Focus changes are blocked while the compositor has a pointer grab.
                    if button == 1 && matches!(action, Action::Api(..)) {
                        self.pressed = Some(action);
                    } else {
                        self.click(action, button, event.position);
                    }
                }
                PointerEventKind::Axis { vertical, .. } => {
                    self.scroll += if vertical.value120 != 0 {
                        vertical.value120 as f64 / 120.
                    } else if vertical.discrete != 0 {
                        vertical.discrete as f64
                    } else {
                        vertical.absolute / 24.
                    };
                    if self.scroll.abs() >= 1. {
                        self.click(action, if self.scroll < 0. { 4 } else { 5 }, event.position);
                        self.scroll = 0.;
                    }
                    if vertical.stop {
                        self.scroll = 0.;
                    }
                }
                PointerEventKind::Leave { .. } => {
                    self.hover.leave();
                    self.scroll = 0.;
                    self.cursor = None;
                    self.pressed = None;
                }
                PointerEventKind::Release { button: 272, .. } => {
                    if self.pressed.take().as_ref() == Some(&action) {
                        self.click(action, 1, event.position);
                    }
                }
                PointerEventKind::Release { .. } => {}
            }
        }
    }
}

impl CompositorHandler for Panel {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if surface == self.layer.wl_surface() {
            self.hover.leave();
            self.scale = factor.clamp(1, 8);
            self.dirty = true;
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.pending = false;
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Panel {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for Panel {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if configure.new_size.0 > 0 {
            self.width = configure.new_size.0;
        }
        if configure.new_size.1 > 0 {
            self.height = configure.new_size.1;
        }
        self.dirty = true;
    }
}

impl SeatHandler for Panel {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self
                .seats
                .get_pointer_with_theme(
                    qh,
                    &seat,
                    self.shm.wl_shm(),
                    self.compositor.create_surface(qh),
                    ThemeSpec::System,
                )
                .ok();
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        cap: Capability,
    ) {
        if cap == Capability::Pointer {
            self.hover.leave();
            self.pointer = None;
            self.cursor = None;
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl ShmHandler for Panel {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_compositor!(Panel);
delegate_subcompositor!(Panel);
delegate_output!(Panel);
delegate_shm!(Panel);
delegate_seat!(Panel);
delegate_pointer!(Panel);
delegate_layer!(Panel);
delegate_registry!(Panel);
impl ProvidesRegistryState for Panel {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}
