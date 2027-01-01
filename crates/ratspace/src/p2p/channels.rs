//! Input and the handshake use the original bidirectional stream. Three
//! independent ordered streams carry terminal/control, component and app
//! frames. The host allows one outstanding update per pane across all lanes.
use anyhow::{Context, Result};
use iroh::endpoint::{Connection, RecvStream, SendStream};
use ratspace_protocol::{Kind, Packet, model::Workspace};
use std::io::Cursor;
use tokio::{io::AsyncReadExt, net::UnixStream, sync::mpsc};

use ratspace_client::peer::frame;

pub(super) async fn publish(
    socket: UnixStream,
    conn: &Connection,
    mut tx: SendStream,
    mut rx: RecvStream,
) -> Result<()> {
    let (mut output, mut input) = socket.into_split();
    let mut header = [0; 10];
    output.read_exact(&mut header).await?;
    tx.write_all(&header).await?;
    let outgoing = async {
        let mut lanes = Vec::new();
        let mut tasks = tokio::task::JoinSet::new();
        for priority in [2, 1, 0] {
            let mut channel = conn.open_uni().await?;
            channel.set_priority(priority)?;
            let (sender, mut frames) = mpsc::channel::<Vec<u8>>(2);
            tasks.spawn(async move {
                while let Some(bytes) = frames.recv().await {
                    if channel.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            });
            lanes.push(sender);
        }
        let mut workspace = None;
        loop {
            let data = frame(&mut output).await?;
            let mut lane = 0;
            if data[0] == Kind::Workspace as u8 {
                let packet = Packet::read(&mut Cursor::new(&data))?;
                workspace = Some(serde_json::from_slice::<Workspace>(&packet.bytes)?);
            } else if data[0] == Kind::SourceReply as u8 {
                // A large file read should yield to terminal and control traffic.
                lane = 1;
            } else if data[0] == Kind::Picture as u8 {
                lane = 2;
            } else if data[0] == Kind::Grid as u8 {
                let id = u64::from_le_bytes(data[1..9].try_into().unwrap());
                if let Some(pane) = workspace
                    .as_ref()
                    .and_then(|w| w.panes.iter().find(|p| p.id == id))
                {
                    lane = if pane.graphical {
                        2
                    } else if pane.component.is_some() {
                        1
                    } else {
                        0
                    };
                }
            }
            lanes[lane].send(data).await.context("peer stream ended")?;
        }
    };
    tokio::select! {r=outgoing=>r,r=tokio::io::copy(&mut rx,&mut input)=>{r?;Ok(())}}
}
