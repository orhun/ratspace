//! Local host side of an authenticated session bridge. Encoding, compression
//! and socket waits never run on the Wayland event loop.
use super::Dispatch;
use crate::terminal::remote::{HistoryRequest, Link, TerminalUpdate};
use anyhow::{Context, Result, ensure};
use ratatui::{buffer::Buffer, layout::Rect};
use ratspace_component::protocol::{self, Encoder, Image};
use ratspace_protocol::{self as wire, Kind, Packet, Subscription, model::Workspace};
use rustc_hash::FxHashMap;
use smithay::reexports::calloop::channel::Sender;
use std::{
    io::BufWriter,
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

pub(crate) enum Sample {
    Workspace(std::sync::Arc<Workspace>),
    Source(Packet),
    Component(wire::model::ComponentReply),
    Clipboard(std::sync::Arc<str>),
    Port(u64, std::sync::Arc<ratspace_component::ports::Message>),
    Notice(crate::notifications::remote::Notice),
    Cells(u64, Buffer, Option<Image>, Vec<Link>),
    History(u64, TerminalUpdate),
    Picture(u64, image::RgbaImage, u16, u16),
}

pub(crate) struct Command {
    pub id: u64,
    pub message: Message,
    pub done: Option<mpsc::SyncSender<()>>,
}

pub(crate) enum Message {
    Open(mpsc::SyncSender<Sample>, u32),
    Subscribe(Subscription),
    Ack(u64),
    Action(u64, String),
    History(u64, HistoryRequest),
    Component(u64, wire::model::ComponentRequest),
    Source(
        u64,
        super::source::Query,
        mpsc::SyncSender<Result<super::source::Approved>>,
    ),
    Notice(crate::notifications::remote::Response),
    Input(u64, crossterm::event::Event),
    Watch(u64, Vec<String>),
    Deliver(u64, ratspace_component::ports::Update),
    Close(u64),
    Clipboard(serde_json::Value),
    End,
}

type DispatchSender = Sender<Dispatch>;

pub(super) fn dispatch(tx: &DispatchSender, id: u64, message: Message) -> Result<()> {
    // One outstanding input per reader bounds the otherwise unbounded calloop queue.
    let (done, wait) = mpsc::sync_channel(1);
    tx.send(Dispatch::Stream(Command {
        id,
        message,
        done: Some(done),
    }))
    .map_err(|_| anyhow::anyhow!("session ended"))?;
    wait.recv_timeout(Duration::from_secs(5))?;
    Ok(())
}

pub(super) fn serve(mut socket: UnixStream, tx: DispatchSender) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    let supported = wire::CAPABILITIES | wire::FILE_STREAM;
    wire::hello(&mut socket, supported)?;
    let caps = wire::negotiate(&mut socket, supported)?;
    if caps & wire::FILE_STREAM != 0 {
        ensure!(
            caps & wire::INPUT != 0,
            "file transfer requires input permission"
        );
        return super::files::serve(socket, &tx);
    }
    socket.set_read_timeout(None)?;
    let (samples, rx) = mpsc::sync_channel(64);
    let reader = socket.try_clone()?;
    let events = tx.clone();
    dispatch(&tx, id, Message::Open(samples.clone(), caps))?;
    let worker = thread::Builder::new()
        .name("session-reader".into())
        .spawn(move || {
            let _ = read(reader, &events, id, samples, caps);
            let _ = events.send(Dispatch::Stream(Command {
                id,
                message: Message::End,
                done: None,
            }));
        })?;
    let result = write(&socket, rx, &tx, id, caps);
    let _ = socket.shutdown(Shutdown::Both);
    let _ = worker.join();
    result
}

fn read(
    mut socket: UnixStream,
    tx: &DispatchSender,
    id: u64,
    samples: mpsc::SyncSender<Sample>,
    caps: u32,
) -> Result<()> {
    let mut flows = super::source::Flows::default();
    loop {
        let packet = Packet::read(&mut socket)?;
        let p = packet.pane;
        let msg = match packet.kind {
            Kind::Ping if caps & wire::LATENCY != 0 => {
                samples
                    .send(Sample::Source(packet))
                    .map_err(|_| anyhow::anyhow!("session ended"))?;
                continue;
            }
            Kind::Source if caps & wire::SOURCE_READS != 0 => {
                super::source::serve(id, packet, tx, &samples, &mut flows)?;
                continue;
            }
            Kind::SourceCredit if caps & wire::SOURCE_STREAMS != 0 => {
                flows.credit(packet);
                continue;
            }
            Kind::Input => Message::Input(p, serde_json::from_slice(&packet.bytes)?),
            Kind::Subscribe => {
                let s: Subscription = serde_json::from_slice(&packet.bytes)?;
                ensure!(s.panes.len() <= 128, "too many panes");
                Message::Subscribe(s)
            }
            Kind::Notice if packet.bytes.len() <= 256 => {
                Message::Notice(serde_json::from_slice(&packet.bytes)?)
            }
            Kind::Component => Message::Component(p, serde_json::from_slice(&packet.bytes)?),
            Kind::Terminal if packet.bytes.len() <= 128 => {
                Message::History(p, serde_json::from_slice(&packet.bytes)?)
            }
            Kind::Action => Message::Action(p, serde_json::from_slice(&packet.bytes)?),
            Kind::Ack => Message::Ack(p),
            Kind::Port if packet.bytes.len() <= 16384 => {
                if packet.bytes.starts_with(b"[") {
                    Message::Watch(p, serde_json::from_slice(&packet.bytes)?)
                } else {
                    Message::Deliver(p, serde_json::from_slice(&packet.bytes)?)
                }
            }
            Kind::Clipboard => Message::Clipboard(serde_json::from_slice(&packet.bytes)?),
            Kind::Close => Message::Close(p),
            _ => anyhow::bail!("unexpected viewer message"),
        };
        dispatch(tx, id, msg)?;
    }
}

fn picture(img: image::RgbaImage, w: u16, h: u16) -> (Buffer, Image) {
    let scale = (f64::from(w.clamp(1, 1600)) / img.width() as f64)
        .min(f64::from(h.clamp(1, 960)) / img.height() as f64)
        .min(1.);
    let width = (img.width() as f64 * scale).round().max(1.) as u16;
    let height = (img.height() as f64 * scale).round().max(1.) as u16;
    let pixels = if img.dimensions() == (width.into(), height.into()) {
        img
    } else {
        image::imageops::resize(
            &img,
            width.into(),
            height.into(),
            image::imageops::FilterType::Nearest,
        )
    };
    let area = Rect::new(0, 0, width.div_ceil(10), height.div_ceil(20));
    (
        Buffer::empty(area),
        Image {
            area,
            width,
            height,
            pixels: pixels.into_raw().into(),
        },
    )
}

fn write(
    socket: &UnixStream,
    rx: mpsc::Receiver<Sample>,
    tx: &DispatchSender,
    id: u64,
    caps: u32,
) -> Result<()> {
    let mut last_picture = None;
    let mut out = BufWriter::new(socket);
    let mut grids: FxHashMap<u64, Encoder> = FxHashMap::default();
    let mut links = FxHashMap::default();
    for sample in rx {
        let is_picture = caps & wire::PICTURE_PATCHES != 0 && matches!(sample, Sample::Picture(..));
        let (pane, mut grid, image, targets) = match sample {
            Sample::Source(packet) => {
                packet.write(&mut out)?;
                continue;
            }
            Sample::Port(n, data) => {
                Packet::new(Kind::Port, n, serde_json::to_vec(&data)?).write(&mut out)?;
                continue;
            }
            Sample::Component(data) => {
                Packet::new(Kind::Component, 0, serde_json::to_vec(&data)?).write(&mut out)?;
                continue;
            }
            Sample::Notice(data) => {
                Packet::new(Kind::Notice, 0, serde_json::to_vec(&data)?).write(&mut out)?;
                continue;
            }
            Sample::Clipboard(text) => {
                Packet::new(Kind::Clipboard, 0, serde_json::to_vec(&text)?).write(&mut out)?;
                continue;
            }
            Sample::Workspace(meta) => {
                // Host metadata follows the multiplexer's BTreeMap order.
                let find = |id: &u64| meta.panes.binary_search_by_key(id, |p| p.id);
                links.retain(|p, _| find(p).is_ok_and(|i| !meta.panes[i].graphical));
                grids.retain(|p, _| find(p).is_ok());
                Packet::new(Kind::Workspace, 0, serde_json::to_vec(meta.as_ref())?)
                    .write(&mut out)?;
                continue;
            }
            Sample::History(n, data) => {
                Packet::new(Kind::Terminal, n, serde_json::to_vec(&data)?).write(&mut out)?;
                continue;
            }
            Sample::Cells(p, g, i, targets) => (p, g, i, targets),
            Sample::Picture(p, img, w, h) => {
                let (g, i) = picture(img, w, h);
                (p, g, Some(i), Vec::new())
            }
        };
        if let Some(i) = image {
            protocol::draw_image(i)
        }
        let mut bytes = vec![];
        grids
            .entry(pane)
            .or_default()
            .send_frame(
                &mut bytes,
                &mut grid,
                is_picture && last_picture == Some(pane),
            )
            .context("encode pane cells")?;
        // Change targets atomically with the next delta. OSC 8 destinations
        // can also change without changing any visible cells.
        if links
            .get(&pane)
            .map_or(!targets.is_empty(), |old| old != &targets)
        {
            let update = TerminalUpdate::Links {
                targets,
                with_grid: !bytes.is_empty(),
            };
            Packet::new(Kind::Terminal, pane, serde_json::to_vec(&update)?).write(&mut out)?;
            if let TerminalUpdate::Links { targets, .. } = update {
                links.insert(pane, targets);
            }
        }
        if bytes.is_empty() {
            dispatch(tx, id, Message::Ack(pane))?
        } else {
            let kind = if is_picture {
                last_picture = Some(pane);
                Kind::Picture
            } else {
                if last_picture == Some(pane) {
                    last_picture = None;
                }
                Kind::Grid
            };
            Packet::new(kind, pane, bytes).write(&mut out)?;
        }
    }
    Ok(())
}
