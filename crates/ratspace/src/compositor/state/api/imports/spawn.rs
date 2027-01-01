//! Spawn on the owning host. Only import the pane named in its reply, even
//! if other viewers open shells between our request and the workspace update.
use super::*;
use crate::{
    api::{Request, Response, RpcError},
    session::remote::{Launch, LaunchKind},
};
use ratspace_protocol::model::ComponentRequest;
use std::{sync::mpsc::SyncSender, time::Instant};

pub(in crate::compositor::state::api) enum ShellDirectory {
    Inherit,
    Home,
    Explorer,
    Program(Vec<String>),
}

impl State {
    pub(in crate::compositor::state) fn open_imported_explorer_shell(
        &mut self,
        id: PaneId,
    ) -> Result<()> {
        self.split_remote(id, ShellDirectory::Explorer)
    }

    pub(in crate::compositor::state) fn split_imported_pane(&mut self, home: bool) -> Result<()> {
        let id = self
            .focused_pane_id()
            .context("Focus an imported pane first")?;
        self.split_remote(
            id,
            if home {
                ShellDirectory::Home
            } else {
                ShellDirectory::Inherit
            },
        )
    }

    fn split_remote(&mut self, id: PaneId, directory: ShellDirectory) -> Result<()> {
        let source = self
            .multiplexer
            .as_ref()
            .and_then(|mux| mux.pane(id))
            .filter(|_| !self.closing_panes.contains(&id))
            .and_then(Pane::remote)
            .context("Focus an imported pane first")?;
        ensure!(!source.dimmed(), "Reconnect the remote pane first");
        let params = json!({
            "target": source.key,
            "generation": source.generation,
            "pane": source.id.to_string(),
        });
        self.request_remote_shell(
            &params,
            None,
            directory,
            Launch {
                token: Launch::next_token(),
                kind: LaunchKind::Shell,
                request: Value::Null,
                reply: None,
                deadline: Instant::now() + ratspace_component::workspace::REQUEST_TIMEOUT,
            },
        )
    }

    pub(in crate::compositor::state::api) fn queue_remote_shell(
        &mut self,
        opened: Option<Opened>,
        tx: channel::Sender<Dispatch>,
        request: &Request,
        reply: &SyncSender<Response>,
        deadline: Instant,
    ) -> Result<()> {
        let directory = if let Some(value) = request.params.get("argv") {
            let argv: Vec<String> = serde_json::from_value(value.clone())?;
            ensure!(
                !argv.is_empty() && !argv[0].is_empty() && serde_json::to_vec(&argv)?.len() <= 3072,
                "Expected a program and up to 3 KiB of arguments"
            );
            ShellDirectory::Program(argv)
        } else {
            ShellDirectory::Inherit
        };
        self.request_remote_shell(
            &request.params,
            opened.map(|o| (o, tx)),
            directory,
            Launch {
                token: Launch::next_token(),
                kind: LaunchKind::Shell,
                request: request.id.clone(),
                reply: Some(reply.clone()),
                deadline,
            },
        )
    }

    fn request_remote_shell(
        &mut self,
        params: &Value,
        opened: Option<(Opened, channel::Sender<Dispatch>)>,
        directory: ShellDirectory,
        launch: Launch,
    ) -> Result<()> {
        let key = params["target"].as_str().context("missing target")?;
        ensure!(!self.workspace_focus_blocked(), "Workspace is busy");
        let mux = self.multiplexer.as_ref().context("workspace unavailable")?;
        ensure!(mux.panes().count() < 512, "Too many panes to import");
        let link = self.api.imports.get(key);
        let fresh = link.is_none();
        let (meta, caps) = if let Some(link) = link {
            ensure!(
                link.sender.is_some(),
                "Workspace offline. Retry the session first"
            );
            (&*link.latest, link.capabilities)
        } else {
            let (open, _) = opened
                .as_ref()
                .context("Workspace disconnected. Try again")?;
            (&open.meta, open.client.capabilities)
        };
        Self::validate_workspace(meta)?;
        ensure!(meta.panes.len() < 512, "Too many panes on the host");
        let (pane, tab) = match Pick::parse(params, meta)? {
            Pick::Workspace => (0, None),
            Pick::Tab(id) => (0, Some(id)),
            Pick::Pane(n) => {
                // Pinned panes can occur in more than one branch of the tree.
                let parent = params.get("parent_tab");
                let tab = meta
                    .tabs
                    .iter()
                    .find(|t| t.panes.contains(&n) && parent.is_none_or(|id| id == &t.id))
                    .context("Pane moved. Refresh the session")?;
                (n, Some(tab.id.clone()))
            }
        };
        let token = launch.token;
        let request = match directory {
            ShellDirectory::Program(argv) => ComponentRequest::Program { token, tab, argv },
            ShellDirectory::Explorer => ComponentRequest::SpawnExplorer {
                token,
                tab: tab.context("Missing Explorer tab")?,
            },
            _ => ComponentRequest::Spawn {
                token,
                tab,
                home: matches!(directory, ShellDirectory::Home),
            },
        };
        ensure!(
            request.supported_by(caps),
            "Upgrade Ratspace on {key} to create remote panes with these settings"
        );
        self.api.check_host_budget(key, Operation::Shell)?;
        if fresh {
            let (opened, tx) = opened.context("Workspace disconnected")?;
            self.start_import(opened, tx, false)?;
        }
        let link = self.api.imports.get_mut(key).unwrap();
        link.launches.retain(|p| p.deadline > Instant::now());
        if let Err(error) = link.sender.as_ref().context("Workspace offline")?.send(
            ratspace_protocol::Kind::Component,
            pane,
            &request,
        ) {
            if fresh {
                let _ = self.disconnect_workspace(key);
            }
            return Err(error);
        }
        link.launches.push(launch);
        Ok(())
    }

    pub(in crate::compositor::state::api) fn serve_remote_shell(
        &mut self,
        target: u64,
        tab: Option<&str>,
        directory: ShellDirectory,
    ) -> Result<PaneId, RpcError> {
        if self.workspace_focus_blocked() {
            return Err(RpcError::invalid("Remote workspace is busy"));
        }
        if let ShellDirectory::Program(argv) = &directory
            && (argv.is_empty() || argv[0].is_empty() || argv.iter().any(|a| a.contains('\0')))
        {
            return Err(RpcError::invalid("Invalid program or arguments"));
        }
        let restore = !self.detached();
        let mux = self
            .multiplexer
            .as_mut()
            .ok_or_else(|| RpcError::not_found("workspace"))?;
        if mux.panes().count() >= 512 {
            return Err(RpcError::invalid("Too many panes on the host"));
        }
        let original = mux.active_pane_id();
        let surface = self.app_focus.clone();
        let source = PaneId::from_external(target);
        if target != 0
            && source.is_none_or(|id| {
                self.closing_panes.contains(&id)
                    || mux
                        .pane(id)
                        .is_none_or(|p| !p.is_open() || p.remote().is_some())
            })
        {
            return Err(RpcError::not_found("remote pane"));
        }
        let selected = if matches!(directory, ShellDirectory::Explorer) {
            let id = source
                .filter(|&id| mux.pane(id).and_then(Pane::component_name) == Some("explorer"))
                .ok_or_else(|| RpcError::invalid("Expected an Explorer pane"))?;
            let cwd = self.api.ports.state(id)[crate::components::explorer::DIRECTORY.name()]
                .as_str()
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_absolute() && p.is_dir())
                .ok_or_else(|| RpcError::invalid("Explorer directory unavailable"))?;
            Some(crate::terminal::pty::CommandSpec::shell(cwd))
        } else {
            None
        };
        if let Some(tab) = tab {
            let index = mux
                .tab_info()
                .find(|t| {
                    t.id == tab
                        && t.panes
                            .iter()
                            .any(|id| mux.pane(*id).is_some_and(|p| p.remote().is_none()))
                        && source.is_none_or(|id| t.panes.contains(&id))
                })
                .map(|t| t.index)
                .ok_or_else(|| RpcError::invalid("Remote tab changed. Refresh the session"))?;
            mux.select_tab(index);
        } else if source.is_some() {
            return Err(RpcError::invalid("Missing remote tab"));
        }
        if let Some(id) = source {
            mux.focus_pane(id);
        }
        // Like NewPaneHome, let the host PTY use its configured HOME.
        let spec = match directory {
            ShellDirectory::Inherit => self.shell_in_active_directory(),
            ShellDirectory::Home => None,
            ShellDirectory::Explorer => selected,
            ShellDirectory::Program(argv) => {
                let mut cmd = self.shell_in_active_directory().unwrap_or_else(|| {
                    crate::terminal::pty::CommandSpec::shell(
                        dirs::home_dir().unwrap_or_else(|| "/".into()),
                    )
                });
                cmd.argv = argv;
                Some(cmd)
            }
        };
        let result = self.launch_terminal_in_place(None, spec.as_ref(), true);
        if restore || result.is_err() {
            let _ = self.api_focus_target(original, surface);
        }
        if result.is_ok() {
            self.schedule_save();
        }
        result
    }

    pub(in crate::compositor::state::api) fn finish_remote_shell(
        &mut self,
        key: &str,
        pane: u64,
    ) -> Result<Value, RpcError> {
        let link = self
            .api
            .imports
            .get_mut(key)
            .ok_or_else(|| RpcError::not_found("workspace"))?;
        let meta = link.latest.clone();
        if !meta
            .panes
            .iter()
            .any(|p| p.id == pane && p.component.is_none())
            || !meta.tabs.iter().any(|t| t.panes.contains(&pane))
        {
            return Err(RpcError::not_found("new remote terminal"));
        }
        let pick = Pick::Pane(pane);
        let before = link.selection.clone();
        link.selection.add(&pick, &meta);
        if link.selection != before
            && let Err(error) = self.project(key, meta, Some(&pick))
        {
            if let Some(link) = self.api.imports.get_mut(key) {
                link.selection = before;
            }
            return Err(error.into());
        }
        let id = self
            .remote_ids(key)
            .get(&pane)
            .copied()
            .ok_or_else(|| RpcError::not_found("imported terminal"))?;
        self.schedule_save();
        self.api_focus_target(id, None)?;
        Ok(json!({"id":id.external(), "target":key, "remote_pane":format!("pane-{pane}")}))
    }

    pub(in crate::compositor::state::api) fn discard_unused_import(&mut self, key: &str) {
        if self.api.imports.get(key).is_some_and(|c| {
            c.launches.is_empty()
                && c.selection == Default::default()
                && !c.desktop
                && c.forwards.is_empty()
                && !c.clipboard
        }) {
            let _ = self.disconnect_workspace(key);
        }
    }
}
