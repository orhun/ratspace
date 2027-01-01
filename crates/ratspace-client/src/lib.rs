//! Portable session model, frame decoder and transport adapters.
//! Disable default features for a client without Unix sockets or Crossterm.
use anyhow::{Result, ensure};
pub use ratspace_component::protocol::{Image, Update};
pub use ratspace_protocol::{self as wire, model};
use wire::{Kind, Packet, model::Workspace};

#[cfg(feature = "p2p")]
pub mod peer;
mod target;
pub use target::Target;
#[cfg(all(unix, feature = "desktop"))]
mod desktop;
#[cfg(all(unix, feature = "desktop"))]
mod latency;
#[cfg(all(unix, feature = "desktop"))]
mod ssh;
#[cfg(all(unix, feature = "desktop"))]
pub use desktop::{Client, Sender, local};
#[cfg(all(unix, feature = "desktop"))]
pub use ssh::{SSH_RATSPACE, pairing_command, ssh, ssh_command};

pub enum Change {
    Workspace(Workspace),
    Grid(u64, Update),
    Other(Packet),
}

/// One decoder per connection. Reuse its scratch allocation across panes.
#[derive(Default)]
pub struct Decoder {
    scratch: Vec<u8>,
    picture: Option<(u64, Image)>,
}

impl Decoder {
    pub fn decode(&mut self, packet: Packet) -> Result<Change> {
        Ok(match packet.kind {
            Kind::Workspace => {
                let workspace: Workspace = serde_json::from_slice(&packet.bytes)?;
                ensure!(
                    workspace.panes.len() <= 4096 && workspace.tabs.len() <= 4096,
                    "workspace too large"
                );
                Change::Workspace(workspace)
            }
            Kind::Picture | Kind::Grid => {
                let mut bytes = packet.bytes.as_slice();
                let update = if packet.kind == Kind::Picture {
                    let base = self
                        .picture
                        .as_ref()
                        .filter(|(p, _)| *p == packet.pane)
                        .map(|(_, i)| i);
                    let update = ratspace_component::protocol::read_picture(
                        &mut bytes,
                        &mut self.scratch,
                        base,
                    )?;
                    self.picture = update
                        .image
                        .as_ref()
                        .and_then(|i| i.clone())
                        .map(|im| (packet.pane, im));
                    update
                } else {
                    ratspace_component::protocol::read_frame(&mut bytes, &mut self.scratch)?
                };
                ensure!(bytes.is_empty(), "unexpected trailing cells");
                Change::Grid(packet.pane, update)
            }
            _ => Change::Other(packet),
        })
    }
}

#[test]
fn rejects_partial_frames_without_poisoning_the_next_packet() {
    let mut decoder = Decoder::default();
    assert!(decoder.decode(Packet::new(Kind::Grid, 1, vec![0])).is_err());
    assert!(matches!(
        decoder.decode(Packet::new(Kind::Ping, 0, vec![])),
        Ok(Change::Other(_))
    ));
}
