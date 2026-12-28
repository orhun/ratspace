//! org.freedesktop.impl.portal.Screenshot with explicit user consent.
use super::{Event, rgb_value};
use percent_encoding::{AsciiSet, CONTROLS, percent_encode};
use smithay::reexports::calloop::channel;
use std::{
    collections::HashMap,
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use zbus::{
    fdo,
    zvariant::{OwnedObjectPath, OwnedValue, Str},
};

const RESPONSE_OK: u32 = 0;
const RESPONSE_CANCELLED: u32 = 1;
const RESPONSE_OTHER: u32 = 2;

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

pub(crate) enum ScreenshotReply {
    Captured(image::RgbaImage),
    Cancelled,
    Failed,
}

pub(crate) enum ColorReply {
    Picked((f64, f64, f64)),
    Cancelled,
    Failed,
}

struct PortalRequest {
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

pub(super) struct Screenshot {
    next_id: AtomicU64,
    events: channel::SyncSender<Event>,
}

impl Screenshot {
    pub(super) fn new(events: channel::SyncSender<Event>) -> Self {
        Self {
            next_id: AtomicU64::new(0),
            events,
        }
    }

    async fn register_request(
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
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    async fn screenshot(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        _parent_window: &str,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let Some((id, cancelled)) = self.register_request(server, &handle).await else {
            return Ok((RESPONSE_OTHER, HashMap::new()));
        };
        let (tx, rx) = async_channel::bounded(1);
        if self
            .events
            .try_send(Event::Screenshot {
                id,
                cancelled,
                reply: tx,
            })
            .is_err()
        {
            let _ = server.remove::<PortalRequest, _>(&handle).await;
            return Ok((RESPONSE_OTHER, HashMap::new()));
        }
        let reply = rx.recv().await;
        let _ = server.remove::<PortalRequest, _>(&handle).await;
        match reply {
            Ok(ScreenshotReply::Captured(image)) => {
                // Encode and write PNG off the D-Bus executor so Settings stays instant.
                let (save_tx, save_rx) = async_channel::bounded(1);
                if std::thread::Builder::new()
                    .name("ratspace-screenshot".into())
                    .spawn(move || {
                        let _ = save_tx
                            .send_blocking(crate::api::server::save_png(&image, "screenshot-"));
                    })
                    .is_err()
                {
                    return Ok((RESPONSE_OTHER, HashMap::new()));
                }
                match save_rx.recv().await {
                    Ok(Ok(path)) => {
                        let results = HashMap::from([(
                            "uri".into(),
                            OwnedValue::from(Str::from(file_uri(&path))),
                        )]);
                        Ok((RESPONSE_OK, results))
                    }
                    Ok(Err(error)) => {
                        eprintln!("ratspace: save portal screenshot: {error:#}");
                        Ok((RESPONSE_OTHER, HashMap::new()))
                    }
                    Err(_) => Ok((RESPONSE_OTHER, HashMap::new())),
                }
            }
            Ok(ScreenshotReply::Cancelled) | Err(_) => Ok((RESPONSE_CANCELLED, HashMap::new())),
            Ok(ScreenshotReply::Failed) => Ok((RESPONSE_OTHER, HashMap::new())),
        }
    }

    async fn pick_color(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        _parent_window: &str,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> fdo::Result<(u32, HashMap<String, OwnedValue>)> {
        let Some((id, cancelled)) = self.register_request(server, &handle).await else {
            return Ok((RESPONSE_OTHER, HashMap::new()));
        };
        let (tx, rx) = async_channel::bounded(1);
        if self
            .events
            .try_send(Event::PickColor {
                id,
                cancelled,
                reply: tx,
            })
            .is_err()
        {
            let _ = server.remove::<PortalRequest, _>(&handle).await;
            return Ok((RESPONSE_OTHER, HashMap::new()));
        }
        let reply = rx.recv().await;
        let _ = server.remove::<PortalRequest, _>(&handle).await;
        match reply {
            Ok(ColorReply::Picked(color)) => {
                let results = HashMap::from([("color".into(), rgb_value(color))]);
                Ok((RESPONSE_OK, results))
            }
            Ok(ColorReply::Cancelled) | Err(_) => Ok((RESPONSE_CANCELLED, HashMap::new())),
            Ok(ColorReply::Failed) => Ok((RESPONSE_OTHER, HashMap::new())),
        }
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

pub(crate) fn file_uri(path: &Path) -> String {
    format!(
        "file://{}",
        percent_encode(path.as_os_str().as_bytes(), PATH_ENCODE)
    )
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
