//! Local socket transport. Workspace calls run on the compositor loop.
mod clipboard;
pub(crate) mod files;
mod paste;
pub(crate) mod recording;
pub(crate) mod source;
pub(crate) mod stream;
pub(crate) use paste::Paste;
mod screenshot;
mod snapshot;
pub(crate) use screenshot::{Frame, save_capture};
pub(crate) use snapshot::{RemoteInfo, Restore};
mod session;
mod subscription;
pub(crate) use subscription::Subscriber;

use super::{MAX_REQUEST, REQUEST_TIMEOUT, Request, Response};
use crate::compositor::state::clipboard::SharedHistory;
use anyhow::{Context, Result};
use serde_json::Value;
use smithay::reexports::calloop::{
    EventLoop, Interest, Mode, PostAction, channel, generic::Generic,
};
use std::{
    fs::{self, Permissions},
    io::{BufWriter, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

// Preserve the full viewer budget, with separate room for short RPCs.
const MAX_PERSISTENT: usize = 16;
pub(crate) const MAX_READS: usize = 32;
const MAX_CONNECTIONS: usize = MAX_PERSISTENT + MAX_READS + 4;

struct Slot(&'static AtomicUsize);

static READS: AtomicUsize = AtomicUsize::new(0);
static PERSISTENT: AtomicUsize = AtomicUsize::new(0);

impl Slot {
    fn acquire(count: &'static AtomicUsize, limit: usize) -> Option<Self> {
        count
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < limit).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(count))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) enum Dispatch {
    Upgrade(Request, UnixStream),
    PickSource(i32, UnixStream),
    Profiles(crate::session::profiles::Profiles),
    Remote(String, mpsc::SyncSender<Option<RemoteInfo>>),
    Retry(
        Option<String>,
        mpsc::SyncSender<Result<crate::session::remote::Retry>>,
    ),
    Import(Box<crate::session::remote::Event>),
    Stream(stream::Command),
    Source(source::Lookup),
    Files(files::Event),
    Call(Message),
    Stop,
}

pub(crate) struct Message {
    pub request: Request,
    pub deadline: Instant,
    pub reply: mpsc::SyncSender<Response>,
    pub transport: Transport,
}

pub(crate) enum Transport {
    Record(recording::Recorder),
    Restore(Box<Restore>),
    Retry {
        opened: Box<crate::session::remote::Opened>,
        epoch: u64,
        sender: channel::Sender<Dispatch>,
    },
    Import(
        Option<Box<crate::session::remote::Opened>>,
        channel::Sender<Dispatch>,
    ),
    Request,
    Paste(Paste),
    Copy(Arc<str>),
    CopyImage(Arc<[u8]>),
    Capture(mpsc::SyncSender<Result<Captured>>),
    Subscribe(Subscriber),
    Switch(UnixStream),
    Notifications(crate::config::NotificationConfig),
    Reload(Box<crate::compositor::state::Reload>),
    Checkpoint(mpsc::SyncSender<Result<()>>),
}

pub(crate) fn start<D: 'static>(
    event_loop: &EventLoop<'static, D>,
    path: &Path,
    sender: channel::Sender<Dispatch>,
    history: SharedHistory,
) -> Result<()> {
    let listener = UnixListener::bind(path).context("bind API socket")?;
    fs::set_permissions(path, Permissions::from_mode(0o600)).context("protect API socket")?;
    listener.set_nonblocking(true)?;
    // Each worker holds one reference for the lifetime of its connection.
    let clients = Arc::new(());
    event_loop
        .handle()
        .insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            move |_, listener, _| {
                match listener.accept() {
                    Ok((stream, _)) if Arc::strong_count(&clients) <= MAX_CONNECTIONS => {
                        let client = clients.clone();
                        let sender = sender.clone();
                        let history = history.clone();
                        if let Err(error) = thread::Builder::new()
                            .name("ratspace-api-client".into())
                            .spawn(move || {
                                let _ = serve(stream, sender, &history);
                                drop(client);
                            })
                        {
                            eprintln!("ratspace: start API worker: {error}");
                        }
                    }
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) => eprintln!("ratspace: accept API connection: {error}"),
                }
                Ok(PostAction::Continue)
            },
        )
        .context("register API socket")?;
    Ok(())
}

/// Limit the entire frame, even when a client trickles bytes into the socket.
fn read_request(mut stream: &UnixStream) -> Result<Request, Response> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut line = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = || Response::error(Value::Null, -32000, "request timed out");
        if remaining.is_zero() {
            return Err(timeout());
        }
        let read_error = || Response::error(Value::Null, -32000, "failed to read request");
        stream
            .set_read_timeout(Some(remaining))
            .map_err(|_| read_error())?;
        let n = match stream.read(&mut buffer) {
            Ok(n) => n,
            Err(error) => match error.kind() {
                std::io::ErrorKind::Interrupted => continue,
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                    return Err(timeout());
                }
                _ => return Err(read_error()),
            },
        };
        if n == 0 {
            return Err(Response::error(Value::Null, -32700, "incomplete request"));
        }
        let end = buffer[..n].iter().position(|byte| *byte == b'\n');
        let chunk = &buffer[..end.map_or(n, |i| i + 1)];
        if line.len() + chunk.len() > MAX_REQUEST {
            return Err(Response::error(Value::Null, -32600, "request too large"));
        }
        line.extend_from_slice(chunk);
        if end.is_some() {
            break;
        }
    }

    // Serde also accepts positional arrays for structs. Never dispatch one as a call.
    if line.trim_ascii_start().starts_with(b"[") {
        return Err(Response::error(
            Value::Null,
            -32600,
            "expected a request object",
        ));
    }
    let request: Request = serde_json::from_slice(&line).map_err(|error| {
        if error.is_data() {
            Response::error(Value::Null, -32600, "invalid request")
        } else {
            Response::error(Value::Null, -32700, "invalid JSON")
        }
    })?;
    if !(request.id.is_null() || request.id.is_string() || request.id.is_number()) {
        return Err(Response::error(Value::Null, -32600, "invalid request id"));
    }
    if request.jsonrpc != "2.0" {
        return Err(Response::error(request.id, -32600, "expected JSON-RPC 2.0"));
    }
    if !(request.params.is_null() || request.params.is_object()) {
        return Err(Response::error(
            request.id,
            -32602,
            "expected object params",
        ));
    }
    Ok(request)
}

pub(crate) fn write_response(writer: &mut impl Write, response: &Response) -> Result<()> {
    serde_json::to_writer(&mut *writer, response)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn serve(
    stream: UnixStream,
    sender: channel::Sender<Dispatch>,
    history: &SharedHistory,
) -> Result<()> {
    stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let mut events = None;
    let mut stop = false;
    let mut delete = false;
    let request = read_request(&stream);
    let _slot = if let Ok(req) = &request
        && matches!(
            req.method.as_str(),
            "tour.record"
                | "session.stream"
                | "events.subscribe"
                | "component.watch"
                | "approval.request"
        ) {
        let Some(slot) = Slot::acquire(&PERSISTENT, MAX_PERSISTENT) else {
            return write_response(
                &mut &stream,
                &Response::error(
                    req.id.clone(),
                    -32000,
                    "too many viewers or subscriptions, disconnect one and retry",
                ),
            );
        };
        Some(slot)
    } else {
        None
    };
    let response = match request {
        Ok(request) if request.method == "tour.record" => {
            return recording::serve(request, sender, stream);
        }
        Ok(request)
            if matches!(
                request.method.as_str(),
                "workspace.send" | "workspace.receive"
            ) =>
        {
            match files::handle(&request, &sender) {
                Ok(path) => Response::success(request.id, serde_json::json!({"path":path})),
                Err(error) => Response::error(request.id, -32000, format!("{error:#}")),
            }
        }
        Ok(request) if request.method == "component.source" => {
            if let Some(_slot) = Slot::acquire(&READS, MAX_READS) {
                let pid = rustix::net::sockopt::socket_peercred(&stream)?.pid;
                return source::handle(request, pid.as_raw_nonzero().get() as u32, &sender, stream);
            } else {
                Response::error(request.id, -32000, "Component reads busy, retry shortly")
            }
        }
        Ok(request) if request.method == "session.upgrade" => {
            let _ = sender.send(Dispatch::Upgrade(request, stream));
            return Ok(());
        }
        Ok(request) if request.method == "session.stream" => return stream::serve(stream, sender),
        Ok(request) if request.method == "portal.pick" => {
            // The chooser is exec'd by the portal. Derive its parent from
            // socket credentials, never from a caller-supplied process ID.
            let peer = rustix::net::sockopt::socket_peercred(&stream)?.pid;
            let status = fs::read_to_string(format!("/proc/{peer}/status"))?;
            let pid = status
                .lines()
                .find_map(|line| line.strip_prefix("PPid:")?.trim().parse::<i32>().ok())
                .filter(|n| *n > 1)
                .context("invalid portal peer")?;
            stream.set_nonblocking(true)?;
            let _ = sender.send(Dispatch::PickSource(pid, stream));
            return Ok(());
        }
        Ok(request)
            if matches!(
                request.method.as_str(),
                "session.list"
                    | "session.create"
                    | "session.open"
                    | "session.saved"
                    | "session.forget"
            ) =>
        {
            session::handle(request)
        }
        Ok(request)
            if matches!(
                request.method.as_str(),
                "clipboard.list" | "clipboard.delete"
            ) =>
        {
            clipboard::handle(request, history)
        }
        Ok(request) => {
            stop = request.method == "session.stop";
            delete = request.method == "session.delete";
            dispatch(request, &sender, history, &mut events)?
        }
        Err(response) => response,
    };
    let mut writer = BufWriter::new(&stream);
    let sent = write_response(&mut writer, &response);
    // A normal stop requires an acknowledgement. Once deletion has committed,
    // the host must exit even if the requesting picker has disconnected.
    if response.error.is_none() && (delete || (stop && sent.is_ok())) {
        let _ = sender.send(Dispatch::Stop);
    }
    sent?;
    if response.error.is_none()
        && let Some(events) = events
    {
        events.forward(&stream, writer)?;
    }
    Ok(())
}

fn wait_for_reply<T>(rx: mpsc::Receiver<T>, deadline: Option<Instant>) -> Option<T> {
    match deadline {
        Some(end) => rx
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .ok(),
        None => rx.recv().ok(),
    }
}

fn dispatch(
    request: Request,
    sender: &channel::Sender<Dispatch>,
    history: &SharedHistory,
    events: &mut Option<subscription::Events>,
) -> Result<Response> {
    let deadline = Instant::now()
        + if matches!(
            request.method.as_str(),
            "workspace.import"
                | "workspace.spawn"
                | "workspace.browse"
                | "workspace.retry"
                | "snapshot.restore"
        ) {
            std::time::Duration::from_secs(29)
        } else {
            REQUEST_TIMEOUT
        };
    let mut checkpoint = None;
    let mut capture = None;
    let mut history_entries = None;
    let delete = request.method == "session.delete";
    let transport = match request.method.as_str() {
        "snapshot.restore" => {
            let Ok(name) = serde_json::from_value(request.params["name"].clone()) else {
                return Ok(Response::error(request.id, -32602, "invalid snapshot name"));
            };
            match Restore::prepare(name, sender, deadline) {
                Ok(restore) => Transport::Restore(Box::new(restore)),
                Err(error) => return Ok(Response::error(request.id, -32000, format!("{error:#}"))),
            }
        }
        "workspace.retry" => {
            let target = match &request.params["target"] {
                Value::Null => None,
                Value::String(key) => Some(key.clone()),
                _ => return Ok(Response::error(request.id, -32602, "invalid target")),
            };
            let (reply, rx) = mpsc::sync_channel(1);
            sender
                .send(Dispatch::Retry(target, reply))
                .map_err(|_| anyhow::anyhow!("compositor unavailable"))?;
            let retry =
                match wait_for_reply(rx, Some(deadline)).context("remote lookup timed out")? {
                    Ok(retry) => retry,
                    Err(e) => return Ok(Response::error(request.id, -32000, e.to_string())),
                };
            // Dial off the compositor thread, using the original transport.
            let opened =
                match crate::session::remote::Opened::with_transport(&retry.key, retry.paired) {
                    Ok(opened) => opened,
                    Err(e) => return Ok(Response::error(request.id, -32000, format!("{e:#}"))),
                };
            Transport::Retry {
                opened: Box::new(opened),
                epoch: retry.epoch,
                sender: sender.clone(),
            }
        }
        "workspace.import" | "workspace.spawn" | "workspace.browse" => {
            use crate::session::remote::{Opened, selection};
            let key = request.params["target"].as_str().unwrap_or_default();
            let cached = RemoteInfo::lookup(key, sender, deadline)?.map(|info| info.meta);
            // A tree refresh must never redial a workspace just disconnected elsewhere.
            if cached.is_none()
                && request.method == "workspace.browse"
                && request.params["cached"] == true
            {
                return Ok(Response::error(
                    request.id,
                    -32000,
                    "Workspace disconnected",
                ));
            }
            // Only dial on this worker, and only for the first import.
            let opened = if cached.is_none() {
                match Opened::new(key) {
                    Ok(open) => Some(Box::new(open)),
                    Err(e) => return Ok(Response::error(request.id, -32000, format!("{e:#}"))),
                }
            } else {
                None
            };
            if request.method == "workspace.browse" {
                let meta = cached
                    .as_deref()
                    .or_else(|| opened.as_ref().map(|o| &o.meta))
                    .context("remote unavailable")?;
                return Ok(Response::success(request.id, selection::catalog(meta)));
            }
            Transport::Import(opened, sender.clone())
        }
        "app.stage" => match Paste::prepare(&request.params) {
            Ok(paste) => Transport::Paste(paste),
            Err(error) => return Ok(Response::error(request.id, -32602, error.to_string())),
        },
        "clipboard.image" => match Paste::prepare(&request.params) {
            Ok(paste) if paste.mime == "image/png" => Transport::CopyImage(paste.bytes),
            _ => return Ok(Response::error(request.id, -32602, "expected a PNG file")),
        },
        "clipboard.copy" => match request.params["text"].as_str() {
            Some(text) if !text.is_empty() => Transport::Copy(text.into()),
            _ => return Ok(Response::error(request.id, -32602, "text is required")),
        },
        "clipboard.select" => match clipboard::text(&request, history) {
            Ok(text) => Transport::Copy(text),
            Err(error) => return Ok(Response::error(request.id, error.code, error.message)),
        },
        "pane.screenshot" | "app.capture" => {
            let (reply, result) = mpsc::sync_channel(1);
            capture = Some(result);
            Transport::Capture(reply)
        }
        "session.save" | "session.stop" | "session.delete" => {
            let (reply, result) = mpsc::sync_channel(1);
            checkpoint = Some(result);
            Transport::Checkpoint(reply)
        }
        "events.subscribe" | "component.watch" | "approval.request" => {
            let (subscriber, receiver) =
                subscription::channel(request.method == "component.watch")?;
            *events = Some(receiver);
            Transport::Subscribe(subscriber)
        }
        "notification.configure" => {
            let settings: crate::config::NotificationConfig =
                match serde_json::from_value(request.params.clone()) {
                    Ok(settings) => settings,
                    Err(error) => {
                        return Ok(Response::error(request.id, -32602, error.to_string()));
                    }
                };
            if let Err(error) = settings.save() {
                return Ok(Response::error(
                    request.id,
                    -32000,
                    format!("save notification settings: {error:#}"),
                ));
            }
            Transport::Notifications(settings)
        }
        // Read the host's XDG config off the compositor thread. The caller
        // can request a reload but cannot supply a path or remote settings.
        "config.reload" => match crate::compositor::state::Reload::load() {
            Ok(config) => {
                history_entries = Some(config.history_entries());
                Transport::Reload(Box::new(config))
            }
            Err(error) => return Ok(Response::error(request.id, -32000, format!("{error:#}"))),
        },
        "session.switch" => match session::connect(&request) {
            Ok(socket) => Transport::Switch(socket),
            Err(error) => return Ok(Response::error(request.id, error.code, error.message)),
        },
        _ => Transport::Request,
    };
    let (reply, receiver) = mpsc::sync_channel(1);
    sender
        .send(Dispatch::Call(Message {
            request,
            deadline,
            reply,
            transport,
        }))
        .map_err(|_| anyhow::anyhow!("compositor unavailable"))?;
    // The compositor rejects expired requests before dispatch. Once accepted,
    // a delete must finish even if the client drops its socket mid-request.
    let timeout = (!delete).then_some(deadline);
    let response = wait_for_reply(receiver, timeout).context("compositor did not respond")?;
    if response.error.is_none()
        && let Some(result) = capture
    {
        let image = wait_for_reply(result, timeout)
            .context("capture timed out")
            .and_then(|image| image);
        return Ok(
            match image.and_then(|capture| {
                screenshot::save_with_clipboard(capture.frame.image()?, capture.copy)
            }) {
                Ok(value) => Response::success(response.id, value),
                Err(error) => Response::error(response.id, -32000, format!("{error:#}")),
            },
        );
    }
    if response.error.is_none()
        && let Some(max_entries) = history_entries
        && let Err(error) = clipboard::set_limit(history, max_entries)
    {
        return Ok(Response::error(response.id, error.code, error.message));
    }
    // Only the calling client waits for the durable write. A timeout or write
    // error must never turn a stop request into an unacknowledged shutdown.
    if response.error.is_none()
        && let Some(result) = checkpoint
    {
        match wait_for_reply(result, timeout) {
            Some(Ok(())) => (),
            Some(Err(e)) => return Ok(Response::error(response.id, -32000, e.to_string())),
            None => {
                return Ok(Response::error(
                    response.id,
                    -32000,
                    "checkpoint writer did not respond",
                ));
            }
        }
    }
    Ok(response)
}

pub(crate) type CopyImage = Box<dyn FnOnce(Arc<[u8]>) + Send>;

pub(crate) struct Captured {
    pub frame: Frame,
    pub copy: Option<CopyImage>,
}

pub(crate) struct CaptureReply {
    pub sender: mpsc::SyncSender<Result<Captured>>,
    pub copy: Option<CopyImage>,
}

impl CaptureReply {
    pub fn send(self, frame: Result<Frame>) {
        let _ = self.sender.send(frame.map(|frame| Captured {
            frame,
            copy: self.copy,
        }));
    }
}
