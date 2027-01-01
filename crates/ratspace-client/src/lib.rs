//! One connection per workspace. The display never waits for a network write.
use anyhow::{Result, ensure};
use crossterm::event::Event;
pub use ratspace_component::protocol::{Image, Update};
pub use ratspace_protocol::model;
use ratspace_protocol::{self as wire, Kind, Packet, Subscription, model::Workspace};
use std::{
    io::{BufWriter, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

mod latency;
mod ssh;
pub use ssh::{SSH_RATSPACE, Target, pairing_command, ssh, ssh_command};

/// Upgrade only a local, owner-private socket. SSH and P2P use a restricted
/// session bridge, never an unrestricted proxy to the local JSON API.
pub fn local(path: &Path) -> Result<UnixStream> {
    let mut socket = UnixStream::connect(path)?;
    socket.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"session.stream\",\"id\":1}\n")?;
    Ok(socket)
}

#[derive(Clone)]
pub struct Sender(mpsc::SyncSender<Packet>, Arc<latency::Probe>);

impl Sender {
    /// Round trip on this connection, including time queued at the host.
    pub fn latency_ms(&self) -> Option<u64> {
        self.1.milliseconds()
    }

    /// Check a surviving transport after suspend, even with an older ping in flight.
    pub fn probe_path(&self) -> Result<u64> {
        let stamp = self.1.fresh_stamp();
        self.packet(Packet::new(Kind::Ping, stamp, vec![]))?;
        Ok(stamp)
    }

    pub fn path_confirmed(&self, stamp: u64) -> bool {
        self.1.confirmed(stamp)
    }

    pub fn packet(&self, packet: Packet) -> Result<()> {
        // Reject malformed/oversized packets before they reach the writer.
        // A failed paste must never tear down the rest of the session.
        ensure!(
            packet.bytes.len() <= packet.kind.limit(),
            "session packet too large"
        );
        self.0.try_send(packet).map_err(|error| match error {
            mpsc::TrySendError::Disconnected(_) => {
                std::io::Error::from(std::io::ErrorKind::NotConnected).into()
            }
            mpsc::TrySendError::Full(_) => anyhow::anyhow!("session input queue full"),
        })
    }

    pub fn send(
        &self,
        kind: Kind,
        id: u64,
        value: &(impl serde::Serialize + ?Sized),
    ) -> Result<()> {
        self.packet(Packet::new(kind, id, serde_json::to_vec(value)?))
    }

    pub fn input(&self, id: u64, event: &Event) -> Result<()> {
        self.send(Kind::Input, id, event)
    }

    pub fn subscribe(&self, panes: Vec<u64>, max_width: u16, max_height: u16) -> Result<()> {
        self.send(
            Kind::Subscribe,
            0,
            &Subscription {
                panes,
                max_width,
                max_height,
            },
        )
    }

    pub fn close(&self, id: u64) -> Result<()> {
        self.packet(Packet::new(Kind::Close, id, vec![]))
    }

    pub fn ack(&self, id: u64) -> Result<()> {
        self.packet(Packet::new(Kind::Ack, id, vec![]))
    }
}

pub struct Client {
    stream: UnixStream,
    scratch: Vec<u8>,
    pub sender: Sender,
    pub capabilities: u32,
}

pub enum Change {
    Workspace(Workspace),
    Grid(u64, Update),
    Other(Packet),
}

fn handshake_error(error: std::io::Error) -> std::io::Error {
    use std::io::ErrorKind::*;
    let message = match error.kind() {
        UnexpectedEof | BrokenPipe | ConnectionReset => {
            "the connection closed before the session handshake finished"
        }
        TimedOut | WouldBlock => "the session handshake timed out",
        _ => return error,
    };
    std::io::Error::new(error.kind(), message)
}

impl Client {
    pub fn connect(mut stream: UnixStream) -> Result<Self> {
        stream.set_read_timeout(Some(Duration::from_secs(20)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let capabilities =
            wire::negotiate(&mut stream, wire::CAPABILITIES).map_err(handshake_error)?;
        wire::hello(&mut stream, capabilities).map_err(handshake_error)?;
        stream.set_read_timeout(None)?;
        let (tx, rx) = mpsc::sync_channel::<Packet>(256);
        let probe = Arc::new(latency::Probe::new());
        let monitor = probe.clone();
        let mut writer = BufWriter::new(stream.try_clone()?);
        thread::Builder::new()
            .name("session-input".into())
            .spawn(move || {
                let _ = monitor.write(rx, &mut writer);
                let _ = writer.get_ref().shutdown(Shutdown::Both);
            })?;
        Ok(Self {
            stream,
            scratch: vec![],
            sender: Sender(tx, probe),
            capabilities,
        })
    }

    /// Enable round-trip measurements and detect stalled transports.
    pub fn monitor(&self) -> Result<()> {
        if self.capabilities & wire::LATENCY != 0 {
            self.sender.packet(Packet::new(Kind::Ping, 0, vec![]))?;
        }
        Ok(())
    }

    pub fn socket(&self) -> &UnixStream {
        &self.stream
    }

    /// Acknowledge grids only after the UI consumes them.
    pub fn receive(&mut self) -> Result<Change> {
        let packet = Packet::read(&mut self.stream)?;
        if packet.kind == Kind::Ping {
            self.sender.1.reply(packet.pane);
        }
        Ok(match packet.kind {
            Kind::Workspace => {
                let workspace: Workspace = serde_json::from_slice(&packet.bytes)?;
                ensure!(
                    workspace.panes.len() <= 4096 && workspace.tabs.len() <= 4096,
                    "workspace too large"
                );
                Change::Workspace(workspace)
            }
            Kind::Grid => {
                let mut bytes = packet.bytes.as_slice();
                let update =
                    ratspace_component::protocol::read_frame(&mut bytes, &mut self.scratch)?;
                ensure!(bytes.is_empty(), "unexpected trailing cells");
                Change::Grid(packet.pane, update)
            }
            _ => Change::Other(packet),
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

#[test]
fn partial_hello_reports_a_closed_handshake() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(b"RSPC").unwrap();
    drop(peer);
    let error = Client::connect(stream).err().unwrap().to_string();
    assert!(
        error.contains("closed before the session handshake"),
        "{error}"
    );
}

#[test]
fn oversized_input_does_not_break_subsequent_keys() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    wire::hello(&mut peer, wire::CAPABILITIES).unwrap();
    let client = Client::connect(stream).unwrap();
    wire::negotiate(&mut peer, wire::CAPABILITIES).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let paste = Event::Paste("x".repeat(wire::MAX_CONTROL));
    assert!(client.sender.input(1, &paste).is_err());
    client.sender.input(1, &Event::Paste("ok".into())).unwrap();
    let packet = Packet::read(&mut peer).unwrap();
    assert_eq!(packet.kind, Kind::Input);
    assert_eq!(
        packet.bytes,
        serde_json::to_vec(&Event::Paste("ok".into())).unwrap()
    );
}
