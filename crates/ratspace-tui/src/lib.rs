//! An ordinary terminal is a viewer. The host owns PTYs and component processes.
mod graphics;
mod help;
mod input;
mod layout;
mod reconnect;
mod render;

use anyhow::{Result, bail};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyModifiers,
    },
    execute,
};
use ratatui::{buffer::Buffer, layout::Rect};
use ratatui_image::protocol::Protocol;
use ratspace_client::{Change, Client, Image, Sender, model::Workspace};
use rustc_hash::FxHashMap;
use std::{
    io::stdout,
    net::Shutdown,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

enum Message {
    Input(Event),
    Update(Change),
    Closed(anyhow::Error),
    Offline,
    Resumed(Sender, std::os::unix::net::UnixStream, Workspace),
}

#[derive(Default)]
struct Surface {
    grid: Option<Buffer>,
    viewport: Option<(u16, u16)>,
    image: Option<Image>,
    encoded: Option<Protocol>,
    changed: Option<Instant>,
}

#[derive(Default)]
struct View {
    meta: Option<Workspace>,
    pane_index: FxHashMap<u64, usize>,
    active: u64,
    tab: usize,
    space: bool,
    animating_connector: bool,
    frames: FxHashMap<u64, Surface>,
    camera: layout::Camera,
    last: (f64, f64),
    drag: Option<input::Drag>,
    help_offset: Option<usize>,
    mode: Option<char>,
    kitty: bool,
    notice: Option<(String, Instant)>,
    follow_new: bool,
    focus: Option<u64>,
    blurred: bool,
    latency: Option<u64>,
    offline: bool,
    subscribed: Option<(Vec<u64>, u16, u16)>,
    regions: Vec<layout::Region>,
    bounds: Rect,
    leader: Option<KeyModifiers>,
}

struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(
            stdout(),
            event::PopKeyboardEnhancementFlags,
            event::DisableFocusChange,
            DisableMouseCapture,
            DisableBracketedPaste
        );
        ratatui::restore();
    }
}

pub fn run(client: Client, leader: &str) -> Result<()> {
    run_inner(client, leader, None)
}

/// Dial on the reader thread, keeping the terminal usable during outages.
pub fn run_reconnecting(
    leader: &str,
    dial: impl Fn() -> Result<Client> + Send + 'static,
) -> Result<()> {
    run_inner(dial()?, leader, Some(Box::new(dial)))
}

fn run_inner(client: Client, leader: &str, dial: Option<reconnect::Dial>) -> Result<()> {
    let reconnecting = dial.is_some();
    let leader = match leader.to_ascii_lowercase().as_str() {
        "alt" => KeyModifiers::ALT,
        "ctrl" | "control" => KeyModifiers::CONTROL,
        "super" => KeyModifiers::SUPER,
        _ => bail!("TUI leader must be alt, ctrl or super"),
    };
    let mut sender = client.sender.clone();
    let mut socket = client.socket().try_clone()?;
    let (tx, rx) = mpsc::sync_channel(16);
    let inputs = tx.clone();
    let mut term = ratatui::try_init()?;
    let _restore = Restore;
    // Keep Shift+Enter distinct from Enter. The host encodes each key for the
    // focused program's keyboard mode, even when it uses legacy input.
    execute!(
        stdout(),
        event::PushKeyboardEnhancementFlags(
            event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        ),
        event::EnableFocusChange,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    let (cancel, stopped_network) = mpsc::channel();
    thread::spawn(move || {
        if let Err(e) = reconnect::read(client, dial, &tx, stopped_network) {
            let _ = tx.send(Message::Closed(e));
        }
    });
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    let reader = thread::spawn(move || {
        while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
            let result = event::poll(Duration::from_millis(100)).and_then(|ready| {
                if ready {
                    event::read().map(Some)
                } else {
                    Ok(None)
                }
            });
            match result {
                Ok(Some(e)) => {
                    if inputs.send(Message::Input(e)).is_err() {
                        break;
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = inputs.send(Message::Closed(e.into()));
                    break;
                }
            }
        }
    });
    let result = (|| -> Result<()> {
        let mut view = View {
            kitty: std::env::var("RATSPACE_TUI_GRAPHICS").is_ok_and(|s| s == "kitty"),
            leader: Some(leader),
            ..View::default()
        };
        loop {
            let first = if view.animating_connector {
                rx.recv_timeout(Duration::from_millis(40)).ok()
            } else if let Some((_, time)) = &view.notice {
                rx.recv_timeout(Duration::from_secs(3).saturating_sub(time.elapsed()))
                    .ok()
            } else {
                Some(rx.recv()?)
            };
            for msg in first.into_iter().chain(rx.try_iter().take(31)) {
                match msg {
                    Message::Closed(e) => return Err(e),
                    Message::Offline => {
                        view.offline = true;
                        view.mode = None;
                        view.drag = None;
                        view.help_offset = None;
                        view.follow_new = false;
                    }
                    Message::Resumed(next, handle, meta) => {
                        sender = next;
                        socket = handle;
                        view.frames.clear();
                        view.focus = None;
                        view.subscribed = None;
                        view.offline = false;
                        view.notice = Some(("Reconnected".into(), Instant::now()));
                        view.update(&sender, Change::Workspace(meta))?;
                    }
                    Message::Input(Event::FocusGained) => view.blurred = false,
                    Message::Input(Event::FocusLost) => view.blurred = true,
                    Message::Input(event) => {
                        if !view
                            .input(&sender, event)
                            .or_else(|e| disconnected(e, reconnecting).map(|_| true))?
                        {
                            return Ok(());
                        }
                    }
                    Message::Update(change) => view
                        .update(&sender, change)
                        .or_else(|e| disconnected(e, reconnecting))?,
                }
            }
            if view
                .notice
                .as_ref()
                .is_some_and(|(_, t)| t.elapsed() >= Duration::from_secs(3))
            {
                view.notice = None;
            }
            term.draw(|frame| {
                let bounds = frame.area();
                view.arrange(bounds);
                view.draw(frame.buffer_mut());
            })?;
            if !view.offline {
                view.subscribe(&sender)
                    .or_else(|e| disconnected(e, reconnecting))?;
            }
        }
    })();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    drop(rx);
    drop(cancel);
    let _ = socket.shutdown(Shutdown::Both);
    let _ = reader.join();
    result
}

// A send may notice EOF just before the network reader reports it.
fn disconnected(error: anyhow::Error, reconnecting: bool) -> Result<()> {
    if reconnecting
        && error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotConnected)
    {
        Ok(())
    } else {
        Err(error)
    }
}

impl View {
    fn update_workspace(&mut self, meta: Workspace) {
        let new = if self.follow_new && self.meta.is_some() {
            meta.panes
                .iter()
                .find(|p| !self.pane_index.contains_key(&p.id))
                .map(|p| p.id)
        } else {
            None
        };
        self.pane_index.clear();
        self.pane_index
            .extend(meta.panes.iter().enumerate().map(|(i, p)| (p.id, i)));
        self.camera
            .positions
            .retain(|id, _| self.pane_index.contains_key(id));
        self.frames.retain(|id, _| self.pane_index.contains_key(id));

        // Another viewer may reorder tabs or move a pane while we reconnect.
        // Prefer the same tab for a pinned pane, then follow the live shell.
        let previous = self
            .meta
            .as_ref()
            .and_then(|m| m.tabs.get(self.tab))
            .and_then(|old| meta.tabs.iter().position(|t| t.id == old.id));
        self.tab = previous
            .filter(|&i| meta.tabs[i].panes.contains(&self.active))
            .or_else(|| {
                meta.tabs
                    .iter()
                    .position(|t| t.panes.contains(&self.active))
            })
            .or(previous)
            .unwrap_or_else(|| self.tab.min(meta.tabs.len().saturating_sub(1)));
        let tab = meta.tabs.get(self.tab);
        if !tab.is_some_and(|t| t.panes.contains(&self.active)) {
            self.active = tab
                .and_then(|t| t.panes.first())
                .copied()
                .unwrap_or_default();
            self.mode = None;
            self.drag = None;
        }
        if meta.panes.is_empty() {
            self.camera.zoom = 0.;
        }
        self.meta = Some(meta);
        if let Some(id) = new {
            self.select(id);
            self.follow_new = false;
        }
    }

    fn update(&mut self, tx: &Sender, change: Change) -> Result<()> {
        self.latency = tx.latency_ms();
        match change {
            Change::Workspace(meta) => self.update_workspace(meta),
            Change::Grid(id, mut update) => {
                if self.pane_index.contains_key(&id) {
                    let s = self.frames.entry(id).or_default();
                    if let Some(image) = update.image.take() {
                        s.image = image;
                        s.encoded = None;
                    }
                    update.apply(&mut s.grid)?;
                    s.changed = Some(Instant::now());
                }
                tx.ack(id)?;
            }
            Change::Other(p) if p.kind == ratspace_protocol::Kind::Notice => {
                if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&p.bytes)
                    && value["withdrawn"] != true
                    && value["expired"] != true
                    && let Some(s) = value["summary"].as_str()
                {
                    self.notice = Some((s.chars().take(128).collect(), Instant::now()));
                }
            }
            Change::Other(_) => {}
        }
        Ok(())
    }

    fn subscribe(&mut self, tx: &Sender) -> Result<()> {
        // Layout puts the focused pane last. Keep the topmost panes when
        // the number visible in Space exceeds the protocol limit.
        let visible = &self.regions[self.regions.len().saturating_sub(128)..];
        let ids = visible.iter().map(|r| r.id).collect::<Vec<_>>();
        let w = visible.iter().map(|r| r.area.width).max().unwrap_or(1);
        let h = visible
            .iter()
            .map(|r| r.area.height)
            .max()
            .unwrap_or(1)
            .saturating_mul(2);
        let (w, h) = if self.kitty_pane().is_some() {
            (w.saturating_mul(8).min(800), h.saturating_mul(8).min(480))
        } else {
            (w, h)
        };
        let next = (ids, w, h);
        if self.subscribed.as_ref() != Some(&next) {
            tx.subscribe(next.0.clone(), w, h)?;
            // Hidden panes need only their original pixels for the next visit.
            for (id, frame) in &mut self.frames {
                if !next.0.contains(id) {
                    frame.encoded = None;
                    frame.viewport = None;
                }
            }
            self.focus = self.focus.filter(|n| next.0.contains(n));
            self.subscribed = Some(next);
        }
        // The layout can change without changing the subscription's maximum
        // image size. Only send the new inner dimensions of affected panes.
        for region in visible {
            let frame = self.frames.entry(region.id).or_default();
            if frame.viewport != region.viewport {
                if let Some((cols, rows)) = region.viewport {
                    tx.input(region.id, &Event::Resize(cols, rows))?;
                }
                frame.viewport = region.viewport;
            }
        }
        let focus = (!self.blurred && self.regions.iter().any(|r| r.id == self.active))
            .then_some(self.active);
        if focus != self.focus {
            if let Some(id) = focus {
                tx.input(id, &Event::FocusGained)?;
            } else if let Some(id) = self.focus {
                tx.input(id, &Event::FocusLost)?;
            }
            self.focus = focus;
        }
        Ok(())
    }
}

#[cfg(test)]
mod demo;

#[test]
fn report_inner_sizes_on_subscribe_resize_and_return() {
    use ratspace_protocol::{self as wire, Kind, Packet};
    use std::os::unix::net::UnixStream;
    let (mut host, socket) = UnixStream::pair().unwrap();
    host.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    wire::hello(&mut host, wire::CAPABILITIES).unwrap();
    let client = Client::connect(socket).unwrap();
    wire::negotiate(&mut host, wire::CAPABILITIES).unwrap();
    let mut view = View::default();
    view.update_workspace(
        serde_json::from_value(serde_json::json!({
            "host":"server","session":"work","generation":"test",
            "tabs":[{"id":"tab-1","number":"1","layout":"split","panes":[1]}],
            "panes":[{"id":1,"title":"Costs","component":"costs","graphical":false,
                "sources":[],"floating":false,"statuses":"",
                "area":{"x":0,"y":0,"width":80,"height":24}}]
        }))
        .unwrap(),
    );
    view.blurred = true;
    for width in [120, 160, 1, 160] {
        view.arrange(Rect::new(0, 0, width, 45));
        view.subscribe(&client.sender).unwrap();
        view.subscribe(&client.sender).unwrap(); // An identical frame sends nothing.
        assert_eq!(Packet::read(&mut host).unwrap().kind, Kind::Subscribe);
        if width > 1 {
            let input = Packet::read(&mut host).unwrap();
            assert_eq!((input.kind, input.pane), (Kind::Input, 1));
            assert_eq!(
                serde_json::from_slice::<Event>(&input.bytes).unwrap(),
                Event::Resize(width - 2, 42)
            );
        }
    }
}

#[test]
fn workspace_updates_preserve_the_shell_and_discard_closed_panes() {
    use serde_json::json;
    let workspace = |tabs: &[(u64, u64)]| {
        let tabs_json = tabs.iter().map(|(tab,id)| json!({
            "id":format!("tab-{tab}"), "number":tab.to_string(),"layout":"split","panes":[id]
        })).collect::<Vec<_>>();
        let panes = tabs.iter().map(|(_,id)| json!({
            "id":id,"title":"sh","graphical":false,"sources":[],"floating":false,"statuses":"",
            "area":{"x":0,"y":0,"width":80,"height":24}
        })).collect::<Vec<_>>();
        serde_json::from_value(json!({"host":"server","session":"work","generation":"test",
            "tabs":tabs_json,"panes":panes}))
        .unwrap()
    };
    let mut view = View::default();
    view.update_workspace(workspace(&[(1, 1), (2, 2), (3, 3)]));
    view.select(2);
    view.frames.insert(1, Surface::default());
    view.update_workspace(workspace(&[(2, 2), (3, 3)]));
    assert_eq!((view.tab, view.active), (0, 2));
    assert!(!view.frames.contains_key(&1));
    view.update_workspace(workspace(&[(2, 4), (3, 2)]));
    assert_eq!((view.tab, view.active), (1, 2));
    view.mode = Some('r');
    view.update_workspace(workspace(&[(3, 5), (2, 4)]));
    assert_eq!((view.tab, view.active, view.mode), (0, 5, None));
    view.update_workspace(workspace(&[]));
    assert_eq!((view.tab, view.active), (0, 0));
}
