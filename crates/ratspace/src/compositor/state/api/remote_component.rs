//! Run pane-scoped tools beside the process or files they inspect. The caller
//! receives a local pane ID, even when only a single source pane was imported.
use super::{PaneId, Request, Response, RpcError, State, Value, imports::ShellDirectory, json};
use crate::{
    components::{self, Builtin},
    session::remote::{ComponentLaunch, Launch, LaunchKind, selection::Pick},
};
use ratspace_component::workspace::Scope;
use ratspace_protocol::{
    COMPONENTS, Kind,
    model::{ComponentReply, ComponentRequest, OpenedComponent},
};
use std::{sync::mpsc::SyncSender, time::Instant};

fn builtin_at_source(name: &str) -> bool {
    use clap::ValueEnum;
    matches!(
        Builtin::from_str(name, false),
        Ok(Builtin::Explorer
            | Builtin::Diff
            | Builtin::Runner
            | Builtin::Watcher
            | Builtin::WindowCapture
            | Builtin::Ports
            | Builtin::Processes
            | Builtin::Costs
            | Builtin::Worktrees
            | Builtin::PromptBuilder)
    )
}

impl State {
    pub(in crate::compositor::state) fn launch_at_source(
        &mut self,
        name: &str,
        popup: bool,
    ) -> bool {
        if self.api.imports.is_empty() {
            return false;
        }
        let req = Request {
            jsonrpc: "2.0".into(),
            id: Value::Null,
            method: "component.open".into(),
            params: json!({"component": name, "popup": popup}),
        };
        match self.queue_remote_component(
            &req,
            None,
            Instant::now() + ratspace_component::workspace::REQUEST_TIMEOUT,
        ) {
            Ok(queued) => queued,
            Err(e) => {
                self.notify(
                    super::Kind::Warning,
                    "Component unavailable",
                    e.message,
                    None,
                );
                true
            }
        }
    }

    pub(super) fn queue_remote_component(
        &mut self,
        req: &Request,
        reply: Option<&SyncSender<Response>>,
        deadline: Instant,
    ) -> Result<bool, RpcError> {
        let Some(name) =
            req.params["component"].as_str().filter(|n| {
                builtin_at_source(n)
                    || (crate::config::registered_id(n).is_some()
                        && self.host.components.get(n).is_none_or(|entry| {
                            entry.placement == crate::config::Placement::Source
                        }))
            })
        else {
            return Ok(false);
        };
        if req.params.get("scope").is_some_and(|s| s != "pane")
            || req.params.get("standalone").is_some_and(|s| s != false)
        {
            return Ok(false);
        }
        let Some(mux) = &self.multiplexer else {
            return Ok(false);
        };
        let target = match req.selector()? {
            Some(label) if !label.starts_with("pane-") => self.pane_by_label(label),
            Some(_) => PaneId::from_external(req.numeric_id("pane")?),
            None => Some(mux.active_pane_id()),
        }
        .ok_or_else(|| RpcError::not_found("pane"))?;
        let Some(pane) = mux.pane(target) else {
            return Ok(false);
        };
        let picker =
            (pane.remote().is_none() && pane.component_name() == Some("picker")).then_some(target);
        let source = if picker.is_some() {
            pane.source().unwrap_or(target)
        } else {
            target
        };
        let Some(remote) = mux.pane(source).and_then(|p| p.remote()) else {
            return Ok(false);
        };
        if self.workspace_focus_blocked()
            || self.closing_panes.contains(&source)
            || self.closing_panes.contains(&target)
            || remote.dimmed()
        {
            return Err(RpcError::invalid("Remote pane is unavailable"));
        }
        if req.params.get("file").is_some() {
            return Err(RpcError::invalid("Select the file in the remote Explorer"));
        }
        let popup = super::component::popup_requested(req)?;
        self.api
            .check_host_budget(&remote.key, super::imports::Operation::Component)?;
        let link = self
            .api
            .imports
            .get_mut(&remote.key)
            .ok_or_else(|| RpcError::not_found("remote workspace"))?;
        if link.capabilities & COMPONENTS == 0 {
            return Err(RpcError::invalid(
                "Update Ratspace on the remote host to launch components",
            ));
        }
        link.launches.retain(|p| p.deadline > Instant::now());
        if picker.is_some()
            && link
                .launches
                .iter()
                .any(|p| matches!(&p.kind, LaunchKind::Component(c) if c.picker == picker))
        {
            return Err(RpcError::invalid("Component launch pending"));
        }
        let token = Launch::next_token();
        remote
            .sender
            .as_ref()
            .ok_or_else(|| RpcError::invalid("Remote workspace offline"))?
            .send(
                Kind::Component,
                remote.id,
                &ComponentRequest::Open {
                    token,
                    name: name.into(),
                },
            )?;
        link.launches.push(Launch {
            token,
            kind: LaunchKind::Component(ComponentLaunch {
                name: name.into(),
                source,
                picker,
                popup,
            }),
            request: req.id.clone(),
            reply: reply.cloned(),
            deadline,
        });
        Ok(true)
    }

    pub(super) fn serve_component(
        &mut self,
        target: u64,
        request: ComponentRequest,
    ) -> Option<ComponentReply> {
        let local = |n| {
            let id = PaneId::from_external(n)?;
            let p = self.multiplexer.as_ref()?.pane(id)?;
            (p.is_open() && p.remote().is_none()).then_some(id)
        };
        let spawn = |state: &mut Self, token, tab: Option<&str>, directory| {
            let result = state
                .serve_remote_shell(target, tab, directory)
                .map(|id| OpenedComponent {
                    id: id.number(),
                    reloaded: false,
                })
                .map_err(|error| error.message);
            Some(ComponentReply { token, result })
        };
        match request {
            ComponentRequest::Spawn { token, tab, home } => spawn(
                self,
                token,
                tab.as_deref(),
                if home {
                    ShellDirectory::Home
                } else {
                    ShellDirectory::Inherit
                },
            ),
            ComponentRequest::Program { token, tab, argv } => {
                spawn(self, token, tab.as_deref(), ShellDirectory::Program(argv))
            }
            ComponentRequest::SpawnExplorer { token, tab } => {
                spawn(self, token, Some(&tab), ShellDirectory::Explorer)
            }
            ComponentRequest::Link { source, connect } => {
                let (a, b) = (local(source)?, local(target)?);
                if let Err(e) = self.update_link(a, b, connect) {
                    self.notify(
                        super::Kind::Warning,
                        "Connection unavailable",
                        e.message,
                        Some(b),
                    );
                }
                None
            }
            ComponentRequest::Open { token, name } => {
                let result = if let Some(source) = local(target)
                    && (builtin_at_source(&name) || self.host.components.allows_launch(&name))
                    && !self.workspace_focus_blocked()
                {
                    let original = self.multiplexer.as_ref()?.active_pane_id();
                    let restore = (!self.detached()).then(|| (original, self.app_focus.clone()));
                    let launch = components::Launch {
                        name: &name,
                        scope: Scope::Pane,
                        confirm: false,
                        file: None,
                        position: None,
                    };
                    let opened = self.open_component_for_pane(launch, source, None);
                    if let Some((id, surface)) = restore {
                        let _ = self.api_focus_target(id, surface);
                    }
                    self.schedule_save();
                    opened.map_err(|e| e.message).and_then(|v| {
                        v["id"]
                            .as_str()
                            .and_then(|s| s.strip_prefix("pane-")?.parse().ok())
                            .map(|id| OpenedComponent {
                                id,
                                reloaded: v["reloaded"] == true,
                            })
                            .ok_or_else(|| "Component unavailable".into())
                    })
                } else if crate::config::registered_id(&name).is_some()
                    && !self.host.components.allows_launch(&name)
                {
                    Err(format!(
                        "Register {name} with placement = \"source\" on the source host and reload Ratspace"
                    ))
                } else {
                    Err("Remote component or source unavailable".into())
                };
                Some(ComponentReply { token, result })
            }
        }
    }

    pub(super) fn remote_component_reply(&mut self, key: &str, reply: ComponentReply) {
        let Some(link) = self.api.imports.get_mut(key) else {
            return;
        };
        let Some(index) = link.launches.iter().position(|p| p.token == reply.token) else {
            return;
        };
        let launch = link.launches.swap_remove(index);
        if launch.deadline <= Instant::now() {
            self.discard_unused_import(key);
            return;
        }
        let result = reply
            .result
            .map_err(|s| RpcError::new(-32000, crate::notifications::clean(&s, 256)))
            .and_then(|opened| match &launch.kind {
                LaunchKind::Component(component) => {
                    self.finish_remote_component(key, opened, component)
                }
                LaunchKind::Shell => self.finish_remote_shell(key, opened.id),
            });
        if result.is_err() && matches!(launch.kind, LaunchKind::Shell) {
            self.discard_unused_import(key);
        }
        let Some(reply) = launch.reply else {
            if let Err(e) = result {
                self.notify(
                    super::Kind::Warning,
                    match launch.kind {
                        LaunchKind::Shell => "Remote terminal unavailable",
                        LaunchKind::Component(_) => "Component unavailable",
                    },
                    e.message,
                    None,
                );
            }
            return;
        };
        let response = match result {
            Ok(value) => Response::success(launch.request, value),
            Err(e) => Response::error(launch.request, e.code, e.message),
        };
        let _ = reply.try_send(response);
    }

    fn finish_remote_component(
        &mut self,
        key: &str,
        opened: OpenedComponent,
        launch: &ComponentLaunch,
    ) -> Result<Value, RpcError> {
        let OpenedComponent { id: n, reloaded } = opened;
        let source = self
            .multiplexer
            .as_ref()
            .and_then(|m| m.pane(launch.source))
            .and_then(|p| p.remote())
            .filter(|r| r.key == key)
            .ok_or_else(|| RpcError::not_found("source pane"))?;
        let link = self
            .api
            .imports
            .get(key)
            .ok_or_else(|| RpcError::not_found("workspace"))?;
        let meta = link.latest.clone();
        let info = meta
            .panes
            .iter()
            .find(|p| {
                p.id == n
                    && p.component.as_deref() == Some(&launch.name)
                    && (source.id == n || p.sources.contains(&source.id))
            })
            .ok_or_else(|| RpcError::not_found("remote component"))?;
        // A replacement may advertise exactly the same ports, but the
        // original component's subscriptions ended with its lifetime.
        if reloaded && let Some(link) = self.api.imports.get_mut(key) {
            link.ports.remove(&n);
            link.check = Instant::now();
        }
        if !self.remote_ids(key).contains_key(&n) {
            let pick = Pick::Pane(n);
            self.api_focus_target(launch.source, None)?;
            let link = self.api.imports.get_mut(key).unwrap();
            let previous = link.selection.clone();
            link.selection.add(&pick, &meta);
            if let Err(e) = self.project(key, meta.clone(), Some(&pick)) {
                if let Some(link) = self.api.imports.get_mut(key) {
                    link.selection = previous;
                }
                return Err(e.into());
            }
        }
        let id = self
            .remote_ids(key)
            .get(&n)
            .copied()
            .ok_or_else(|| RpcError::not_found("imported component"))?;
        if let Some(picker) = launch.picker
            && self
                .multiplexer
                .as_ref()
                .and_then(|m| m.pane(picker))
                .is_some_and(|p| {
                    p.component_name() == Some("picker") && p.source() == Some(launch.source)
                })
        {
            self.finish_close_pane(picker)?;
        }
        self.api_focus_target(id, None)?;
        if let Some(popup) = launch.popup {
            self.place_component(id, Some(launch.source), popup)?;
        }
        components::remember(&launch.name);
        self.schedule_save();
        let pane = self.multiplexer.as_ref().unwrap().pane(id).unwrap();
        Ok(
            json!({"id":id.external(),"component":info.component,"scope":pane.data_scope(),"pid":null,"reloaded":reloaded,
            "source_panes":pane.sources.iter().map(|p|p.external()).collect::<Vec<_>>(),
            "source_pane":pane.source().map(PaneId::external), "remote":key}),
        )
    }
}
