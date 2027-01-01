//! Own the network lifecycle off the compositor thread. Each received delta
//! waits for its consumer. Input never queues across a reconnect.
mod saved;
pub(crate) mod selection;
use crate::api::server::Dispatch;
use anyhow::{Context, Result, bail, ensure};
use ratspace_client::{Change, Client, Sender, Target, model::Workspace};
pub(crate) use saved::SavedImport;
use smithay::reexports::calloop::channel;
use std::{
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

fn is_paired(key: &str) -> Result<bool> {
    let target: Target = key.parse()?;
    #[cfg(feature = "p2p")]
    return crate::p2p::paired(&target.host);
    #[cfg(not(feature = "p2p"))]
    {
        let _ = target;
        Ok(false)
    }
}

pub(crate) fn terminal(key: &str, leader: &str) -> Result<()> {
    let paired = is_paired(key)?;
    let target = key.to_owned();
    ratspace_tui::run_reconnecting(leader, move || {
        let client = dial(&target, paired)?;
        if !target.starts_with("local:") {
            client.monitor()?;
        }
        Ok(client)
    })
}

fn dial(key: &str, _paired: bool) -> Result<Client> {
    let target: Target = key.parse()?;
    #[cfg(feature = "p2p")]
    if _paired {
        return crate::p2p::connect(&target)
            .and_then(Client::connect)
            .with_context(|| format!("P2P connection to {key} failed"));
    }
    #[cfg(not(feature = "p2p"))]
    ensure!(!_paired, "P2P support is disabled");
    if target.host == "local" {
        let name = target.session.parse().map_err(anyhow::Error::msg)?;
        let socket = ratspace_client::local(
            &super::lookup(&name)?
                .context("local session not found")?
                .socket,
        )?;
        return Client::connect(socket);
    }
    Client::connect_ssh(&target).map_err(|error| {
        if !error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotConnected)
        {
            return error.context(format!("SSH connection to {key} failed"));
        }
        let reason = error.to_string();
        let reason = reason.trim_end_matches('.');
        if cfg!(feature = "p2p") {
            anyhow::anyhow!(
                "{host} isn't paired for P2P. SSH connection to {key} failed: {reason}. \
                 Run `ratspace pair` on {host} and paste the join command here, or set up passwordless SSH.",
                host = target.host
            )
        } else {
            anyhow::anyhow!(
                "SSH connection to {key} failed: {reason}. Check that SSH works without a password prompt."
            )
        }
    })
}

/// Pin an explicit retry to the offline connection observed before dialing.
pub(crate) struct Retry {
    pub key: String,
    pub epoch: u64,
    pub paired: bool,
}

pub(crate) struct Opened {
    pub key: String,
    pub meta: Workspace,
    pub client: Client,
    paired: bool,
}

impl Opened {
    pub fn new(key: &str) -> Result<Self> {
        Self::with_transport(key, is_paired(key)?)
    }

    pub(crate) fn with_transport(key: &str, paired: bool) -> Result<Self> {
        let mut client = dial(key, paired)?;
        client
            .socket()
            .set_read_timeout(Some(Duration::from_secs(5)))?;
        let Change::Workspace(meta) = client.receive()? else {
            bail!("missing remote workspace")
        };
        client.socket().set_read_timeout(None)?;
        if !key.starts_with("local:") {
            client.monitor()?;
        }
        ensure!(
            !meta.generation.is_empty(),
            "missing remote session identity"
        );
        Ok(Self {
            key: key.into(),
            meta,
            client,
            paired,
        })
    }
}

#[derive(PartialEq)]
pub(crate) struct LayoutStamp {
    pub layout: String,
    pub tiles: Vec<Tile>,
}

#[derive(PartialEq)]
pub(crate) struct Tile {
    pub id: u64,
    pub area: ratspace_client::model::Area,
    pub floating: bool,
}

pub(crate) struct Launch {
    pub token: u64,
    pub kind: LaunchKind,
    pub request: serde_json::Value,
    pub reply: Option<mpsc::SyncSender<crate::api::Response>>,
    pub deadline: std::time::Instant,
}

pub(crate) enum LaunchKind {
    Shell,
    Component(ComponentLaunch),
}

pub(crate) struct ComponentLaunch {
    pub name: String,
    pub source: crate::multiplexer::PaneId,
    pub picker: Option<crate::multiplexer::PaneId>,
    pub popup: Option<bool>,
}

impl Launch {
    pub fn next_token() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
}

pub(crate) enum Follow {
    Focus,
    Place(f64, f64),
}

pub(crate) struct Connection {
    pub capabilities: u32,
    pub launches: Vec<Launch>,
    pub reads: crate::api::server::source::PendingReads,
    socket: Arc<Mutex<Option<UnixStream>>>,
    pub sender: Option<Sender>,
    pub refreshing: bool,
    wake_probe: Option<(u64, std::time::Instant)>,
    pub generation: String,
    pub visible: Vec<u64>,
    pub focus: Option<u64>,
    pub clipboard: bool,
    pub desktop: bool,
    pub follow_new: Option<Follow>,
    pub layouts: rustc_hash::FxHashMap<String, LayoutStamp>,
    pub paired: bool,
    pub forwards: std::collections::BTreeMap<u16, super::forward::Forward>,
    pub ports: rustc_hash::FxHashMap<u64, Vec<String>>,
    pub check: std::time::Instant,
    pub selection: selection::Selection,
    pub latest: Arc<Workspace>,
    pub catalog_revision: u64,
    pub epoch: u64,
    stop: mpsc::SyncSender<bool>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.stop.try_send(false);
        self.interrupt();
    }
}

impl Connection {
    pub fn interrupt(&self) {
        if let Ok(socket) = self.socket.lock()
            && let Some(s) = socket.as_ref()
        {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

pub(crate) struct Event {
    pub key: String,
    pub epoch: u64,
    pub message: Message,
    pub done: mpsc::SyncSender<()>,
}

pub(crate) enum Message {
    Update(Change),
    Offline,
    Resumed(Sender, Workspace, u32),
    Replaced,
}

impl Connection {
    /// Legacy hosts require a subscribed pane for a new tab. Subscribe before
    /// sending the action, even when the viewer currently shows an empty tab.
    pub fn desktop_action(
        &mut self,
        pane: Option<u64>,
        number: usize,
        command: &str,
    ) -> Result<()> {
        use ratspace_protocol::{Kind, NUMBERED_TABS};
        let tx = self.sender.as_ref().context("Waiting for reconnection")?;
        if pane.is_none() && self.capabilities & NUMBERED_TABS != 0 {
            let prefix = match command {
                "picker" => "tab-picker",
                "clipboard" => "tab-clipboard",
                _ => "tab",
            };
            tx.send(Kind::Action, 0, &format!("{prefix}-{number}"))?;
        } else {
            ensure!(
                pane.is_some() || !matches!(command, "picker" | "clipboard"),
                "Open a terminal first on this version of the server"
            );
            let id = pane
                .or_else(|| self.latest.panes.first().map(|p| p.id))
                .unwrap_or(0);
            if id != 0 && !self.visible.contains(&id) {
                let mut ids = self.visible.clone();
                ensure!(ids.len() < 128, "Too many visible panes");
                ids.push(id);
                tx.subscribe(ids.clone(), 1600, 960)?;
                self.visible = ids;
            }
            tx.send(
                Kind::Action,
                id,
                if pane.is_none() { "tab" } else { command },
            )?;
        }
        if command != "layout" {
            self.follow_new = Some(Follow::Focus);
        }
        Ok(())
    }

    /// Give a surviving SSH connection or a migrating QUIC path one round trip.
    /// No new timer thread, and no repeated work on a healthy desktop.
    pub fn check_path(&mut self, resumed: bool) {
        if resumed {
            if let Some(tx) = &self.sender
                && self.capabilities & ratspace_protocol::LATENCY != 0
                && let Ok(stamp) = tx.probe_path()
            {
                let ms = (tx.latency_ms().unwrap_or(0).saturating_mul(4)).clamp(650, 2000);
                self.wake_probe =
                    Some((stamp, std::time::Instant::now() + Duration::from_millis(ms)));
            } else {
                let _ = self.refresh();
            }
        } else if let Some((stamp, deadline)) = self.wake_probe {
            if self
                .sender
                .as_ref()
                .is_none_or(|tx| tx.path_confirmed(stamp))
            {
                self.wake_probe = None;
            } else if std::time::Instant::now() >= deadline {
                let _ = self.refresh();
            }
        }
    }

    pub fn reconnect(&self) -> Result<()> {
        ensure!(self.sender.is_none(), "already connected");
        self.wake_reader()
    }

    fn wake_reader(&self) -> Result<()> {
        match self.stop.try_send(true) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => bail!("Retry the session in Remotes"),
        }
    }

    /// A transport can look connected long after the network disappeared.
    /// Wake the existing reader, keeping its transport and session identity pinned.
    pub fn refresh(&mut self) -> Result<()> {
        self.wake_probe = None;
        self.wake_reader()?;
        if self.sender.is_some() {
            self.refreshing = true;
            self.interrupt();
        }
        Ok(())
    }

    pub fn start(opened: Opened, tx: channel::Sender<Dispatch>) -> Result<Self> {
        let Opened {
            key,
            meta,
            client,
            paired,
        } = opened;
        Self::reader(key, meta, paired, Some(client), tx)
    }

    pub fn resume(
        key: String,
        generation: String,
        paired: bool,
        tx: channel::Sender<Dispatch>,
    ) -> Result<Self> {
        let target: Target = key.parse()?;
        let meta = Workspace {
            host: target.host,
            session: target.session,
            generation,
            tabs: vec![],
            panes: vec![],
        };
        Self::reader(key, meta, paired, None, tx)
    }

    fn reader(
        key: String,
        meta: Workspace,
        paired: bool,
        mut client: Option<Client>,
        tx: channel::Sender<Dispatch>,
    ) -> Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let epoch = NEXT.fetch_add(1, Ordering::Relaxed);
        let (stop, rx) = mpsc::sync_channel(1);
        let socket = Arc::new(Mutex::new(
            client
                .as_ref()
                .map(|c| c.socket().try_clone())
                .transpose()?,
        ));
        let generation = meta.generation.clone();
        let reads = crate::api::server::source::PendingReads::default();
        let connection = Self {
            capabilities: client.as_ref().map_or(0, |c| c.capabilities),
            launches: Vec::new(),
            reads: reads.clone(),
            socket: socket.clone(),
            sender: client.as_ref().map(|c| c.sender.clone()),
            refreshing: false,
            wake_probe: None,
            generation: meta.generation.clone(),
            visible: vec![],
            focus: None,
            clipboard: false,
            desktop: false,
            follow_new: None,
            layouts: Default::default(),
            paired,
            forwards: Default::default(),
            ports: Default::default(),
            check: std::time::Instant::now(),
            selection: Default::default(),
            latest: Arc::new(meta),
            catalog_revision: 1,
            epoch,
            stop,
        };
        thread::Builder::new()
            .name("workspace-reader".into())
            .spawn(move || {
                let send = |message| {
                    let (done, wait) = mpsc::sync_channel(1);
                    tx.send(Dispatch::Import(Box::new(Event {
                        key: key.clone(),
                        epoch,
                        message,
                        done,
                    })))
                    .is_ok()
                        && wait.recv_timeout(Duration::from_secs(10)).is_ok()
                };
                loop {
                    let mut delay = Duration::ZERO;
                    if let Some(mut active) = client.take() {
                        while let Ok(change) = active.receive() {
                            let change = match change {
                                // The client has already updated the latency sample.
                                // An idle desktop doesn't need a compositor wakeup.
                                Change::Other(packet)
                                    if packet.kind == ratspace_protocol::Kind::Ping =>
                                {
                                    continue;
                                }
                                Change::Other(packet)
                                    if packet.kind == ratspace_protocol::Kind::SourceReply =>
                                {
                                    reads.deliver(packet);
                                    continue;
                                }
                                other => other,
                            };
                            if !send(Message::Update(change)) {
                                return;
                            }
                        }
                        drop(active);
                        if !send(Message::Offline) {
                            return;
                        }
                        delay = Duration::from_millis(150);
                    }
                    loop {
                        match rx.recv_timeout(delay) {
                            Ok(true) => delay = Duration::ZERO,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            _ => return,
                        }
                        delay =
                            (delay * 2).clamp(Duration::from_millis(150), Duration::from_secs(5));
                        let Ok(next) = Opened::with_transport(&key, paired) else {
                            continue;
                        };
                        // A retry requested during a successful dial is already satisfied.
                        match rx.try_recv() {
                            Ok(true) | Err(mpsc::TryRecvError::Empty) => {}
                            _ => return,
                        }
                        if next.meta.generation != generation {
                            send(Message::Replaced);
                            return;
                        }
                        let next_client = next.client;
                        let Ok(handle) = next_client.socket().try_clone() else {
                            return;
                        };
                        *socket.lock().unwrap() = Some(handle);
                        if !send(Message::Resumed(
                            next_client.sender.clone(),
                            next.meta,
                            next_client.capabilities,
                        )) {
                            return;
                        }
                        client = Some(next_client);
                        break;
                    }
                }
            })?;
        Ok(connection)
    }
}
