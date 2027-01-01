//! P2P viewer transport. The platform owns key storage, trust decisions and timeouts.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use iroh::{
    Endpoint, EndpointAddr, EndpointId,
    endpoint::{Connection, RecvStream, SendStream},
};
use ratspace_protocol::MAX_FRAME;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
};
pub const ALPN: &[u8] = b"ratspace/workspace/1";

#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub addr: EndpointAddr,
}

impl Device {
    pub fn validate(&self, key: EndpointId) -> Result<()> {
        ensure!(
            self.addr.id == key
                && self.name != "local"
                && !self.name.contains('@')
                && format!("{}:test", self.name)
                    .parse::<crate::Target>()
                    .is_ok(),
            "invalid device name or identity"
        );
        Ok(())
    }
}

/// Validate an invitation before displaying the device for confirmation.
pub fn invitation(ticket: &str, local: EndpointId) -> Result<(Device, String)> {
    ensure!(ticket.len() <= 65536, "invitation too large");
    let ticket = ticket.strip_prefix("rs1-").context("invalid invitation")?;
    let (device, token): (Device, String) = serde_json::from_slice(&B64.decode(ticket)?)?;
    device.validate(device.addr.id)?;
    ensure!(device.addr.id != local, "cannot pair with this device");
    Ok((device, token))
}

/// Connect to the identity pinned by the invitation or saved device record.
pub async fn request(
    endpoint: &Endpoint,
    addr: EndpointAddr,
    request: &Value,
) -> Result<(Connection, SendStream, RecvStream, Value)> {
    let conn = endpoint
        .connect(addr, ALPN)
        .await
        .context("could not connect to peer")?;
    let (mut tx, mut rx) = conn.open_bi().await?;
    send(&mut tx, request).await?;
    let reply = read(&mut rx).await.context(if request["cmd"] == "join" {
        "P2P invitation expired or was rejected"
    } else {
        "the peer closed the connection before replying"
    })?;
    Ok((conn, tx, rx, reply))
}

pub async fn send(stream: &mut (impl AsyncWrite + Unpin), value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= 65536, "message too large");
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    Ok(())
}

pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Result<Value> {
    let n = stream.read_u32().await? as usize;
    ensure!(n <= 65536, "invalid P2P message");
    let mut bytes = vec![0; n];
    stream.read_exact(&mut bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub async fn frame(source: &mut (impl AsyncRead + Unpin)) -> Result<Vec<u8>> {
    let mut h = [0; 17];
    source.read_exact(&mut h).await?;
    let size = u32::from_le_bytes(h[9..13].try_into().unwrap()) as usize;
    ensure!(size <= MAX_FRAME, "oversize P2P frame");
    let mut bytes = Vec::with_capacity(size + 17);
    bytes.extend_from_slice(&h);
    bytes.resize(17 + size, 0);
    source.read_exact(&mut bytes[17..]).await?;
    Ok(bytes)
}

pub async fn receive(
    socket: impl AsyncRead + AsyncWrite + Unpin,
    conn: &Connection,
    mut tx: SendStream,
    mut rx: RecvStream,
) -> Result<()> {
    let (mut input, mut output) = tokio::io::split(socket);
    let mut header = [0; 10];
    rx.read_exact(&mut header).await?;
    output.write_all(&header).await?;
    let incoming = async {
        let mut tasks = tokio::task::JoinSet::new();
        let (send, mut frames) = mpsc::channel(3);
        // A stream is first visible when its first packet arrives.
        for _ in 0..3 {
            let conn = conn.clone();
            let send = send.clone();
            tasks.spawn(async move {
                let mut stream = conn.accept_uni().await?;
                loop {
                    let bytes = frame(&mut stream).await?;
                    if send.send(bytes).await.is_err() {
                        break;
                    }
                }
                Ok::<_, anyhow::Error>(())
            });
        }
        drop(send);
        loop {
            tokio::select! {
                _=tasks.join_next()=>return Ok(()),
                data=frames.recv()=>output.write_all(&data.context("peer stream ended")?).await?,
            }
        }
    };
    tokio::select! {r=incoming=>r,r=tokio::io::copy(&mut input,&mut tx)=>{r?;Ok(())}}
}
