//! In-process XDG Desktop Portal backend for TTY sessions.
//! Only state and pixels owned by Ratspace live here; heavy toolkit dialogs
//! and PipeWire streaming stay in established portal backends.
pub(crate) mod screenshot;
pub(crate) mod settings;

pub(crate) use screenshot::{ColorReply, ScreenshotReply};
pub(crate) use settings::Appearance;

use smithay::reexports::calloop::channel;
use std::{
    sync::{Arc, Mutex, atomic::AtomicBool, mpsc},
    thread,
};
use zbus::{
    blocking::Connection,
    zvariant::{OwnedValue, Structure, Value},
};

pub(crate) const NAME: &str = "org.freedesktop.impl.portal.desktop.ratspace";
pub(crate) const PATH: &str = "/org/freedesktop/portal/desktop";

pub(super) fn rgb_value(rgb: (f64, f64, f64)) -> OwnedValue {
    Value::Structure(Structure::from(rgb))
        .try_to_owned()
        .expect("rgb tuple value")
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
    Cancel(u64),
}

pub(crate) enum Control {
    Appearance(Appearance),
}

fn serve(
    events: channel::SyncSender<Event>,
    control: mpsc::Receiver<Control>,
    initial: Appearance,
    generation: u64,
) -> zbus::Result<()> {
    let conn = Connection::session()?;
    let appearance = Arc::new(Mutex::new(initial));
    conn.object_server()
        .at(PATH, settings::Settings::new(appearance.clone()))?;
    conn.object_server()
        .at(PATH, screenshot::Screenshot::new(events.clone()))?;
    // Queue behind a detaching TTY session so session handoff transfers
    // ownership atomically without polling or dropping callers.
    conn.request_name_with_flags(NAME, enumflags2::BitFlags::empty())?;
    let _ = events.try_send(Event::Registered(generation));
    for command in control {
        match command {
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
    generation: u64,
) -> std::io::Result<mpsc::SyncSender<Control>> {
    let (tx, rx) = mpsc::sync_channel(32);
    thread::Builder::new()
        .name("ratspace-portal-dbus".into())
        .spawn(move || {
            if let Err(e) = serve(events.clone(), rx, initial, generation) {
                let _ = events.try_send(Event::Stopped(generation));
                if !matches!(e, zbus::Error::NameTaken) {
                    eprintln!("ratspace: desktop portal unavailable: {e}");
                }
            }
        })?;
    Ok(tx)
}
