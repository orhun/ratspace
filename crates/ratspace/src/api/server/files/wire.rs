//! One short-lived authenticated connection per file. The socket supplies
//! backpressure and cancelling a copy never tears down the interactive link.
use super::{Dispatch, Event, Host, Request, Selection, Target, ask};
use anyhow::{Context, Result, ensure};
use ratspace_protocol::{self as wire, Kind, Packet};
use serde::{Deserialize, Serialize};
use smithay::reexports::calloop::channel::Sender;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const LIMIT: u64 = 256 * 1024 * 1024;
const CHUNK: usize = 128 * 1024;
const IDLE: Duration = Duration::from_secs(15);

#[derive(Serialize, Deserialize)]
struct Header {
    name: String,
    size: u64,
}

#[derive(Serialize, Deserialize)]
enum Operation {
    Put { header: Header, paste: bool },
    Get(Selection),
}

#[derive(Serialize, Deserialize)]
struct Start {
    generation: String,
    pane: u64,
    operation: Operation,
}

fn control(socket: &mut UnixStream, data: impl Serialize) -> Result<()> {
    Packet::new(Kind::File, 0, serde_json::to_vec(&data)?).write(socket)?;
    Ok(())
}

fn read(socket: &mut UnixStream) -> Result<Packet> {
    let packet = Packet::read(socket)?;
    ensure!(packet.kind == Kind::File, "invalid transfer frame");
    if packet.pane == 2 {
        anyhow::bail!(
            "{}",
            crate::notifications::clean(&String::from_utf8_lossy(&packet.bytes), 256)
        );
    }
    Ok(packet)
}

fn response<T: serde::de::DeserializeOwned>(socket: &mut UnixStream) -> Result<T> {
    let packet = read(socket)?;
    ensure!(
        packet.pane == 0 && packet.bytes.len() <= 8192,
        "invalid transfer response"
    );
    Ok(serde_json::from_slice(&packet.bytes)?)
}

fn deadline(start: Instant) -> Result<()> {
    ensure!(
        start.elapsed() < Duration::from_secs(110),
        "file transfer timed out"
    );
    Ok(())
}

fn send(socket: &mut UnixStream, mut file: impl Read, size: u64) -> Result<()> {
    let start = Instant::now();
    let mut packet = Packet::new(Kind::File, 1, vec![0; CHUNK]);
    let mut remaining = size;
    while remaining > 0 {
        deadline(start)?;
        packet.bytes.truncate(remaining.min(CHUNK as u64) as usize);
        file.read_exact(&mut packet.bytes)?;
        packet.write(socket)?;
        remaining -= packet.bytes.len() as u64;
    }
    ensure!(
        file.read(&mut [0])? == 0,
        "source file changed during transfer"
    );
    control(socket, ())
}

fn receive(socket: &mut UnixStream, header: &Header) -> Result<PathBuf> {
    let mut sink = super::Inbox::new(&header.name, header.size)?;
    let start = Instant::now();
    let mut remaining = header.size;
    while remaining > 0 {
        deadline(start)?;
        let p = read(socket)?;
        let n = remaining.min(CHUNK as u64) as usize;
        ensure!(p.pane == 1 && p.bytes.len() == n, "invalid transfer chunk");
        sink.file.write_all(&p.bytes)?;
        remaining -= n as u64;
    }
    response::<()>(socket)?;
    sink.finish()
}

fn setup(socket: &UnixStream) -> Result<()> {
    socket.set_read_timeout(Some(IDLE))?;
    socket.set_write_timeout(Some(IDLE))?;
    Ok(())
}

impl Host {
    fn open(&self, operation: Operation) -> Result<UnixStream> {
        let target: ratspace_client::Target = self.key.parse()?;
        let mut socket = if self.paired {
            #[cfg(feature = "p2p")]
            {
                crate::p2p::connect(&target)?
            }
            #[cfg(not(feature = "p2p"))]
            anyhow::bail!("P2P is disabled")
        } else if target.host == "local" {
            let name = target.session.parse().map_err(anyhow::Error::msg)?;
            ratspace_client::local(
                &crate::session::lookup(&name)?
                    .context("session unavailable")?
                    .socket,
            )?
        } else {
            ratspace_client::ssh(&target)?
        };
        setup(&socket)?;
        let required = wire::FILE_STREAM | wire::CELLS | wire::INPUT;
        ensure!(
            wire::negotiate(&mut socket, required)? == required,
            "update Ratspace on the remote host for file transfers"
        );
        wire::hello(&mut socket, required)?;
        control(
            &mut socket,
            Start {
                operation,
                pane: self.pane,
                generation: self.generation.clone(),
            },
        )?;
        Ok(socket)
    }

    pub(super) fn put(
        &self,
        name: String,
        size: u64,
        data: impl Read,
        paste: bool,
    ) -> Result<PathBuf> {
        ensure!(size <= LIMIT, "file exceeds 256 MiB");
        let mut socket = self.open(Operation::Put {
            header: Header { name, size },
            paste,
        })?;
        response::<()>(&mut socket)?;
        send(&mut socket, data, size)?;
        let path: PathBuf = response(&mut socket)?;
        ensure!(
            path.is_absolute()
                && path
                    .to_str()
                    .is_some_and(|p| !p.chars().any(char::is_control)),
            "invalid destination path"
        );
        control(&mut socket, ())?;
        Ok(path)
    }

    pub(super) fn get(&self, selection: Selection) -> Result<PathBuf> {
        let mut socket = self.open(Operation::Get(selection))?;
        let header = response(&mut socket)?;
        let path = receive(&mut socket, &header)?;
        let _ = control(&mut socket, ());
        Ok(path)
    }
}

pub(crate) fn serve(mut socket: UnixStream, tx: &Sender<Dispatch>) -> Result<()> {
    setup(&socket)?;
    let result = serve_one(&mut socket, tx);
    if let Err(e) = &result {
        let _ = Packet::new(Kind::File, 2, e.to_string().into_bytes()).write(&mut socket);
    }
    // Keep the P2P output lane alive until the peer consumes the last frame.
    let _ = response::<()>(&mut socket);
    result
}

fn serve_one(socket: &mut UnixStream, tx: &Sender<Dispatch>) -> Result<()> {
    let _slot = super::slot()?;
    let Start {
        generation,
        pane,
        operation,
    } = response(socket)?;
    let selection = match &operation {
        Operation::Get(selection) => Some(selection.clone()),
        _ => None,
    };
    let target = ask(tx, |reply| {
        Event::Resolve(
            Request {
                pane,
                generation: Some(generation),
                selection,
            },
            reply,
        )
    })?;
    let Target::Local {
        id,
        source,
        app,
        explorer,
    } = target
    else {
        anyhow::bail!("invalid destination")
    };
    match operation {
        Operation::Put { header, paste } => {
            ensure!(header.size <= LIMIT, "file exceeds 256 MiB");
            control(socket, ())?;
            let path = receive(socket, &header)?;
            // Older viewers always request a paste, including into Explorer.
            if paste && !explorer {
                super::deliver(tx, id, app, &path)?;
            }
            control(socket, path)
        }
        Operation::Get(selection) => {
            let source = source.context("no file selected")?;
            let (file, name) = match selection {
                Selection::Relative(path) => (
                    super::super::source::open_file(&source, &path)?,
                    super::filename(Path::new(&path))?,
                ),
                Selection::Explorer { .. } => {
                    let name = super::filename(&source)?;
                    (
                        super::super::source::open_file(
                            source.parent().context("invalid file path")?,
                            &name,
                        )?,
                        name,
                    )
                }
            };
            let size = file.metadata()?.len();
            ensure!(size <= LIMIT, "file exceeds 256 MiB");
            control(socket, Header { name, size })?;
            send(socket, file, size)
        }
    }
}
