//! Resolve pane ownership on the compositor thread. File and socket I/O stays on workers.
use super::{Kind, PaneId, State};
use crate::api::server::files::{Event, Host, Request, Selection, Target};
use anyhow::{Context, Result, ensure};

impl State {
    pub(super) fn file_event(&mut self, event: Event) {
        match event {
            Event::Finished(id, result) => match result {
                Ok(path) => self.notify(
                    Kind::Success,
                    "File transferred",
                    path.display().to_string(),
                    Some(id),
                ),
                Err(error) => self.notify(
                    Kind::Warning,
                    "Transfer failed",
                    error.to_string(),
                    Some(id),
                ),
            },

            Event::Resolve(request, reply) => {
                let _ = reply.send(self.file_target(request));
            }
            Event::Deliver(id, app, path, offer, reply) => {
                let result = (|| {
                    let pane = self
                        .multiplexer
                        .as_ref()
                        .and_then(|m| m.pane(id))
                        .context("pane closed")?;
                    ensure!(
                        pane.is_open()
                            && pane.remote().is_none()
                            && !self.closing_panes.contains(&id),
                        "pane closed"
                    );
                    let surface = self.visible_app(id).cloned();
                    ensure!(
                        app == surface.as_ref().map(|s| self.api.app_number(s)),
                        "paste destination changed"
                    );
                    if let (Some(surface), Some(app), Some(offer)) = (surface, app, offer) {
                        self.stage_paste(app, offer)?;
                        self.try_paste_app(id, surface, self.detached());
                    } else {
                        ensure!(
                            pane.terminal().is_some(),
                            "Drop onto Explorer, a terminal or a graphical app"
                        );
                        self.stream_input(id, crossterm::event::Event::Paste(path));
                    }
                    Ok(())
                })();
                let _ = reply.send(result);
            }
        }
    }

    pub(in crate::compositor::state) fn drop_file(
        &mut self,
        id: PaneId,
        payload: crate::api::server::files::Payload,
    ) {
        let start = || {
            let tx = self.api.dispatch.clone().context("session unavailable")?;
            let target = self.file_target(Request {
                pane: id.number(),
                generation: None,
                selection: None,
            })?;
            crate::api::server::files::start(tx, id, target, payload)
        };
        if let Err(e) = start() {
            self.file_event(Event::Finished(id, Err(e)));
        }
    }

    pub(in crate::compositor::state) fn drop_explorer(
        &mut self,
        source: PaneId,
        row: u16,
        destination: PaneId,
    ) {
        use crate::api::server::files::Payload;
        let result = self.file_target(Request {
            pane: source.number(),
            generation: None,
            selection: Some(Selection::Explorer { row }),
        });
        match result {
            Ok(Target::Remote(host)) => self.drop_file(destination, Payload::Explorer(host, row)),
            Ok(Target::Local {
                source: Some(path), ..
            }) => self.drop_file(destination, Payload::Path(path)),
            Ok(_) => {}
            Err(e) => self.file_event(Event::Finished(source, Err(e))),
        }
    }

    fn file_target(&mut self, request: Request) -> Result<Target> {
        let id = PaneId::from_external(request.pane).context("invalid pane")?;
        let inbound = request.generation.is_some();
        if let Some(generation) = request.generation {
            let socket = &self.lease.as_ref().context("missing session")?.info.socket;
            ensure!(
                socket.file_name().and_then(|s| s.to_str()) == Some(&generation),
                "session changed"
            );
        }
        let pane = self
            .multiplexer
            .as_ref()
            .and_then(|m| m.pane(id))
            .filter(|p| p.is_open() && !self.closing_panes.contains(&id))
            .context("pane closed")?;
        let explorer = pane.component_name() == Some("explorer");
        if let Some(remote) = pane.remote() {
            ensure!(!inbound && !remote.dimmed(), "remote pane unavailable");
            let link = self
                .api
                .imports
                .get(&remote.key)
                .context("missing workspace")?;
            return Ok(Target::Remote(Host {
                key: remote.key.clone(),
                generation: remote.generation.clone(),
                pane: remote.id,
                paired: link.paired,
                explorer,
            }));
        }
        let source = match request.selection {
            Some(Selection::Relative(_)) => {
                ensure!(
                    !inbound
                        || self
                            .host
                            .components
                            .remote_reads
                            .contains(&crate::config::RemoteRead::ReadFile),
                    "File downloads are off. Add \"read-file\" to components.remote_reads on the source host and reload."
                );
                Some(
                    pane.working_directory()
                        .context("pane has no working directory")?,
                )
            }
            Some(Selection::Explorer { row }) => {
                ensure!(explorer, "Select a file in Explorer");
                if inbound {
                    ensure!(
                        self.host.components.explorer_drag,
                        "File dragging is off. On the source machine, open Remotes and press Shift+F."
                    );
                    ensure!(
                        self.api
                            .peers
                            .iter_mut()
                            .any(|peer| peer.take_drag(id, row)),
                        "The drag ended. Drag the file from Explorer again."
                    );
                }
                Some(
                    self.api
                        .ports
                        .drag_path(id, row)
                        .context("Drag a file from the Explorer list")?
                        .into(),
                )
            }
            None => None,
        };
        Ok(Target::Local {
            id,
            source,
            explorer,
            app: self.visible_app(id).map(|s| self.api.app_number(s)),
        })
    }
}
