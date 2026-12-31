//! In-process XDG Desktop Portal backend for TTY sessions.
//! Only state, pixels, and built-in TUI dialogs owned by Ratspace live here;
//! heavy toolkit dialogs and PipeWire streaming stay in established portal backends.
pub(crate) mod file_chooser;
pub(crate) mod screenshot;
pub(crate) mod settings;

pub(crate) use file_chooser::{
    ChooserKind, FileChooserReply, FileChooserRequest, FileChooserResponse, FileFilter,
};
pub(crate) use screenshot::{ColorReply, ScreenshotReply};
pub(crate) use settings::Appearance;

use crate::config::FileChooserMode;
use percent_encoding::{AsciiSet, CONTROLS, percent_encode};
use smithay::reexports::calloop::channel;
use std::{
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
};
use zbus::{
    blocking::Connection,
    zvariant::{OwnedObjectPath, OwnedValue, Structure, Value},
};

pub(crate) const NAME: &str = "org.freedesktop.impl.portal.desktop.ratspace";
pub(crate) const PATH: &str = "/org/freedesktop/portal/desktop";

pub(super) const RESPONSE_OK: u32 = 0;
pub(super) const RESPONSE_CANCELLED: u32 = 1;
pub(super) const RESPONSE_OTHER: u32 = 2;

// RFC 3986 path bytes: keep `/` unencoded while escaping spaces and delimiters.
const PATH_ENCODE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

pub(crate) fn file_uri(path: &Path) -> String {
    format!(
        "file://{}",
        percent_encode(path.as_os_str().as_bytes(), PATH_ENCODE)
    )
}

pub(super) fn rgb_value(rgb: (f64, f64, f64)) -> OwnedValue {
    Value::Structure(Structure::from(rgb))
        .try_to_owned()
        .expect("rgb tuple value")
}

pub(super) struct PortalRequest {
    id: u64,
    cancelled: Arc<AtomicBool>,
    events: channel::SyncSender<Event>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl PortalRequest {
    fn close(&self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.events.try_send(Event::Cancel(self.id));
    }
}

#[derive(Clone)]
pub(super) struct RequestTracker {
    next_id: Arc<AtomicU64>,
    events: channel::SyncSender<Event>,
}

impl RequestTracker {
    fn new(events: channel::SyncSender<Event>) -> Self {
        Self {
            next_id: Arc::new(AtomicU64::new(0)),
            events,
        }
    }

    pub(super) async fn register(
        &self,
        server: &zbus::ObjectServer,
        handle: &OwnedObjectPath,
    ) -> Option<(u64, Arc<AtomicBool>)> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        let request = PortalRequest {
            id,
            cancelled: cancelled.clone(),
            events: self.events.clone(),
        };
        match server.at(handle, request).await {
            Ok(true) => Some((id, cancelled)),
            _ => None,
        }
    }

    pub(super) fn send(&self, event: Event) -> bool {
        self.events.try_send(event).is_ok()
    }
}

pub(crate) enum Event {
    Registered(u64),
    Stopped(u64),
    Screenshot {
        id: u64,
        cancelled: Arc<AtomicBool>,
        reply: async_channel::Sender<ScreenshotReply>,
    },
    PickColor {
        id: u64,
        cancelled: Arc<AtomicBool>,
        reply: async_channel::Sender<ColorReply>,
    },
    FileChooser {
        id: u64,
        parent_window: String,
        request: FileChooserRequest,
        cancelled: Arc<AtomicBool>,
        reply: async_channel::Sender<FileChooserReply>,
    },
    Cancel(u64),
}

pub(crate) enum Control {
    Appearance(Appearance),
    FileChooser(FileChooserMode),
}

fn serve(
    events: channel::SyncSender<Event>,
    control: mpsc::Receiver<Control>,
    initial: Appearance,
    mut chooser: FileChooserMode,
    generation: u64,
) -> zbus::Result<()> {
    let conn = Connection::session()?;
    let appearance = Arc::new(Mutex::new(initial));
    let tracker = RequestTracker::new(events.clone());
    conn.object_server()
        .at(PATH, settings::Settings::new(appearance.clone()))?;
    conn.object_server()
        .at(PATH, screenshot::Screenshot::new(tracker.clone()))?;
    if chooser == FileChooserMode::Explorer {
        conn.object_server()
            .at(PATH, file_chooser::FileChooser::new(tracker.clone()))?;
    }
    // Queue behind a detaching TTY session so session handoff transfers
    // ownership atomically without polling or dropping callers.
    conn.request_name_with_flags(NAME, enumflags2::BitFlags::empty())?;
    let _ = events.try_send(Event::Registered(generation));
    for command in control {
        match command {
            Control::FileChooser(mode) => {
                if mode == chooser {
                    continue;
                }
                match mode {
                    FileChooserMode::Explorer => {
                        conn.object_server()
                            .at(PATH, file_chooser::FileChooser::new(tracker.clone()))?;
                    }
                    FileChooserMode::System => {
                        conn.object_server()
                            .remove::<file_chooser::FileChooser, _>(PATH)?;
                    }
                }
                chooser = mode;
            }
            Control::Appearance(next) => {
                let prev = {
                    let mut guard = appearance.lock().unwrap_or_else(|e| e.into_inner());
                    std::mem::replace(&mut *guard, next)
                };
                settings::emit_changes(&conn, prev, next);
            }
        }
    }
    let _ = events.try_send(Event::Stopped(generation));
    conn.release_name(NAME)?;
    Ok(())
}

pub(crate) fn start(
    events: channel::SyncSender<Event>,
    initial: Appearance,
    chooser: FileChooserMode,
    generation: u64,
) -> std::io::Result<mpsc::Sender<Control>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("ratspace-portal-dbus".into())
        .spawn(move || {
            if let Err(e) = serve(events.clone(), rx, initial, chooser, generation) {
                let _ = events.try_send(Event::Stopped(generation));
                if !matches!(e, zbus::Error::NameTaken) {
                    eprintln!("ratspace: desktop portal unavailable: {e}");
                }
            }
        })?;
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::file_uri;
    use std::path::Path;

    #[test]
    fn encodes_file_uri_paths() {
        assert_eq!(
            file_uri(Path::new("/tmp/ratspace/screenshot-1.png")),
            "file:///tmp/ratspace/screenshot-1.png"
        );
        assert_eq!(
            file_uri(Path::new("/tmp/my shots/a#1%2.png")),
            "file:///tmp/my%20shots/a%231%252.png"
        );
    }
}
