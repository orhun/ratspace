//! org.freedesktop.impl.portal.Screenshot with explicit user consent.
use super::{
    Event, PortalRequest, RESPONSE_CANCELLED, RESPONSE_OK, RESPONSE_OTHER, RequestTracker,
    file_uri, rgb_value,
};
use std::collections::HashMap;
use zbus::{
    fdo,
    zvariant::{OwnedObjectPath, OwnedValue, Str},
};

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

pub(super) struct Screenshot {
    tracker: RequestTracker,
}

impl Screenshot {
    pub(super) fn new(tracker: RequestTracker) -> Self {
        Self { tracker }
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
        let Some((id, cancelled)) = self.tracker.register(server, &handle).await else {
            return Ok((RESPONSE_OTHER, HashMap::new()));
        };
        let (tx, rx) = async_channel::bounded(1);
        if !self.tracker.send(Event::Screenshot {
            id,
            cancelled,
            reply: tx,
        }) {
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
                        let _ = save_tx.send_blocking(crate::api::server::save_png(
                            &image,
                            "screenshot-",
                            None,
                        ));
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
        let Some((id, cancelled)) = self.tracker.register(server, &handle).await else {
            return Ok((RESPONSE_OTHER, HashMap::new()));
        };
        let (tx, rx) = async_channel::bounded(1);
        if !self.tracker.send(Event::PickColor {
            id,
            cancelled,
            reply: tx,
        }) {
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
