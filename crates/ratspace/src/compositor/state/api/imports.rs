//! Project remote resources into ordinary local layout leaves. Ownership stays
//! on the original host. Never re-export a projected leaf.
mod desktop;
mod retry;
mod review;
mod saved;
mod snapshot;
mod spawn;
mod suspend;
pub(super) use spawn::ShellDirectory;
pub(super) use suspend::SuspendClock;

use super::{Kind, PaneId, State, Value, json};
use crate::session::profiles::{self, Profiles};
use crate::{
    api::server::Dispatch,
    multiplexer::{MultiplexerAction, Pane, SplitAxis},
    session::remote::{
        Connection, Event, Follow, LayoutStamp, Message, Opened, Tile, selection::Pick,
    },
};
use anyhow::{Context, Result, ensure};
use ratspace_client::{Change, model::Workspace};
use rustc_hash::{FxHashMap, FxHashSet};
use smithay::reexports::calloop::channel;
use std::sync::Arc;

impl super::WorkspaceApi {
    /// Aggregate across imports of different sessions on the same machine.
    /// Keep four of the sixteen launch slots available for interactive shells.
    pub(super) fn check_host_budget(&mut self, target: &str, operation: Operation) -> Result<()> {
        let host = target.split_once(':').context("invalid host")?.0;
        let now = std::time::Instant::now();
        let mut active = 0;
        for (key, link) in &mut self.imports {
            if !key.split_once(':').is_some_and(|(other, _)| host == other) {
                continue;
            }
            if matches!(operation, Operation::Read) {
                active += link.reads.active(now);
            } else {
                active += link.launches.iter().filter(|p| p.deadline > now).count();
            }
        }
        let limit = match operation {
            Operation::Read => crate::api::server::MAX_READS,
            Operation::Component => 12,
            Operation::Shell => 16,
        };
        ensure!(active < limit, "Source host busy, retry shortly");
        Ok(())
    }
}

pub(super) enum Operation {
    Read,
    Component,
    Shell,
}

impl State {
    pub(super) fn apply_remote_profiles(&mut self, profiles: Profiles) {
        if self.api.imports.is_empty() || profiles == self.api.profiles {
            return;
        }
        self.api.profiles = profiles;
        if let Some(mux) = &mut self.multiplexer {
            for p in mux.panes_mut() {
                p.update_remote_profile(&self.api.profiles);
            }
        }
        self.queue_terminal_redraw();
    }

    pub(super) fn import_workspace(
        &mut self,
        opened: Option<Opened>,
        tx: channel::Sender<Dispatch>,
        params: &Value,
    ) -> Result<Value> {
        let key = params["target"].as_str().context("missing target")?;
        let fresh = !self.api.imports.contains_key(key);
        if fresh {
            let opened = opened.context("Workspace disconnected. Try again")?;
            Pick::parse(params, &opened.meta)?;
            self.start_import(opened, tx, params["desktop"] == true)?;
        }
        let link = self.api.imports.get_mut(key).unwrap();
        ensure!(link.sender.is_some(), "Workspace offline");
        let meta = link.latest.clone();
        let pick = Pick::parse(params, &meta)?;
        let before = link.selection.clone();
        link.selection.add(&pick, &meta);
        ensure!(fresh || before != link.selection, "Already imported");
        let group = |t: &ratspace_client::model::Tab| match &pick {
            Pick::Pane(n) => t.panes.contains(n),
            Pick::Tab(id) => &t.id == id,
            Pick::Workspace => true,
        };
        let tabs = meta.tabs.iter().filter(|t| group(t)).count();
        let panes: FxHashSet<u64> = match pick {
            Pick::Pane(n) => [n].into_iter().collect(),
            _ => meta
                .tabs
                .iter()
                .filter(|t| group(t))
                .flat_map(|t| t.panes.iter().copied())
                .collect(),
        };
        if let Err(e) = self.project(key, meta.clone(), Some(&pick)) {
            if fresh {
                let _ = self.disconnect_workspace(key);
            } else if let Some(link) = self.api.imports.get_mut(key) {
                link.selection = before;
            }
            return Err(e);
        }
        if fresh && params["desktop"] == true && params["return_on_detach"] == true {
            // The first viewer resize clears any banners from the headless host.
            self.api.pending_return_hint = Some(key.into());
        }
        // A single pane can land in the current tab, and an existing import
        // may have moved. Report the actual local layout after projection.
        self.schedule_save();
        let mut local_tabs = Vec::new();
        if let Some(mux) = &self.multiplexer {
            for tab in mux.tab_info() {
                if tab.panes.iter().any(|id| {
                    mux.pane(*id)
                        .and_then(Pane::remote)
                        .is_some_and(|r| r.key == key && panes.contains(&r.id))
                }) {
                    local_tabs.push(tab.number);
                }
            }
        }
        Ok(json!({
            "target": key, "session": meta.session, "tabs": tabs,
            "panes": panes.len(), "local_tabs": local_tabs,
        }))
    }

    pub(in crate::compositor::state) fn show_return_hint(&mut self) {
        if let Some(key) = self.api.pending_return_hint.take() {
            let shortcut = self
                .bindings
                .multiplexer
                .shortcut(MultiplexerAction::Detach)
                .unwrap_or_else(|| "ratspace detach".into());
            self.notify(
                Kind::Message,
                &format!("Attached to {key}"),
                format!("{shortcut} to return to your previous session"),
                None,
            );
        }
    }

    fn validate_origin(&self, meta: &Workspace) -> Result<()> {
        ensure!(
            !self
                .api
                .imports
                .values()
                .any(|c| c.generation == meta.generation),
            "session already imported"
        );
        ensure!(
            self.lease
                .as_ref()
                .and_then(|l| l.info.socket.file_name())
                .and_then(|s| s.to_str())
                != Some(&meta.generation),
            "cannot import a session into itself"
        );
        Ok(())
    }

    fn start_import(
        &mut self,
        opened: Opened,
        tx: channel::Sender<Dispatch>,
        desktop: bool,
    ) -> Result<()> {
        let key = opened.key.clone();
        ensure!(self.api.imports.len() < 16, "too many remote workspaces");
        self.validate_origin(&opened.meta)?;
        ensure!(
            !desktop || !self.api.imports.values().any(|c| c.desktop),
            "already attached to a desktop"
        );
        let mut connection = Connection::start(opened, tx.clone())?;
        self.watch_profiles(tx);
        connection.desktop = desktop;
        self.api.imports.insert(key, connection);
        Ok(())
    }

    pub(super) fn imported_workspaces(&self) -> Value {
        let entries = self
            .api
            .imports
            .iter()
            .map(|(key, c)| {
                let forwards: Vec<_> = c
                    .forwards
                    .iter()
                    .map(|(local, f)| json!({"local":local,"remote":f.remote}))
                    .collect();
                let panes: Value = self
                    .remote_ids(key)
                    .into_iter()
                    .map(|(remote, local)| (format!("pane-{remote}"), json!(local.external())))
                    .collect();
                let host = key.split_once(':').unwrap().0;
                let transport = if host == "local" {
                    "local"
                } else if c.paired {
                    "p2p"
                } else {
                    "ssh"
                };
                json!({"target":key, "profile":self.api.profiles.get(host),
                "catalog_revision":c.catalog_revision, "connected":c.sender.is_some(), "clipboard":c.clipboard,
                "latency_ms":c.sender.as_ref().and_then(|s| s.latency_ms()), "transport":transport, "forwards":forwards,
                "all": c.selection.all, "tabs":c.selection.tabs, "panes":panes})
            })
            .collect();
        Value::Array(entries)
    }

    pub(super) fn disconnect_workspace(&mut self, key: &str) -> Result<Value> {
        let connection = self
            .api
            .imports
            .remove(key)
            .context("workspace is not imported")?;
        if self.api.imports.is_empty() {
            self.api.profile_watch = None;
            self.api.profiles.clear();
        }
        if self.inbox.retire(connection.epoch, None) {
            self.notifications_changed();
        }
        for (_, id) in self.remote_ids(key) {
            self.finish_close_pane(id)?;
        }
        Ok(json!({"disconnected":key}))
    }

    pub(super) fn remote_ids(&self, key: &str) -> FxHashMap<u64, PaneId> {
        self.multiplexer
            .iter()
            .flat_map(|m| m.panes())
            .filter_map(|(id, p)| {
                let r = p.remote()?;
                (r.key == key).then_some((r.id, id))
            })
            .collect()
    }

    pub(super) fn import_event(&mut self, event: Event) {
        let Event {
            key,
            epoch,
            message,
            done,
        } = event;
        let Some(c) = self.api.imports.get_mut(&key).filter(|c| c.epoch == epoch) else {
            return;
        };
        let result = match message {
            Message::Update(Change::Workspace(meta)) => self.project(&key, Arc::new(meta), None),
            Message::Update(Change::Grid(id, update)) => {
                let target = self.multiplexer.as_mut().and_then(|mux| {
                    mux.entries_mut().find_map(|(pane, p)| {
                        let remote = p.remote_mut().filter(|r| r.id == id && r.key == key)?;
                        Some((pane, remote))
                    })
                });
                let activity = target
                    .as_ref()
                    .filter(|(_, r)| r.is_terminal())
                    .map(|(pane, _)| *pane);
                // Lost credit or an invalid delta needs a new full frame on reconnect.
                let legacy = c.capabilities & ratspace_protocol::TERMINAL == 0;
                if target.is_some_and(|(_, r)| r.update(update, legacy).is_err())
                    || c.sender.as_ref().is_some_and(|tx| tx.ack(id).is_err())
                {
                    c.interrupt();
                } else if let Some(pane) = activity {
                    let now = std::time::Instant::now();
                    self.note_background_output(pane, now);
                    // Remote terminals deliver screen deltas instead of PTY bytes.
                    if self.animations.activity_traces
                        && !self.detached()
                        && !self.viewing_session()
                        && let Some(renderer) = &mut self.terminal_renderer
                    {
                        renderer.effects.output(pane, now, 1);
                    }
                }
                self.queue_terminal_redraw();
                Ok(())
            }
            Message::Update(Change::Other(packet)) => {
                match packet.kind {
                    ratspace_protocol::Kind::Terminal
                        if c.capabilities & ratspace_protocol::TERMINAL != 0 =>
                    {
                        if let Some(id) = self.remote_ids(&key).get(&packet.pane)
                            && let Ok(update) = serde_json::from_slice(&packet.bytes)
                        {
                            self.remote_terminal_update(*id, update);
                        }
                    }
                    ratspace_protocol::Kind::Clipboard if c.clipboard => {
                        if let Ok(text) = serde_json::from_slice::<String>(&packet.bytes) {
                            self.accept_clipboard(text);
                        }
                    }
                    ratspace_protocol::Kind::Port => {
                        if let Some(id) = self.remote_ids(&key).get(&packet.pane)
                            && let Ok(msg) = serde_json::from_slice(&packet.bytes)
                        {
                            self.imported_output(*id, msg);
                        }
                    }
                    ratspace_protocol::Kind::Component => {
                        if let Ok(reply) = serde_json::from_slice(&packet.bytes) {
                            self.remote_component_reply(&key, reply);
                        }
                    }
                    ratspace_protocol::Kind::Notice => {
                        if let Ok(notice) = serde_json::from_slice::<
                            crate::notifications::remote::Notice,
                        >(&packet.bytes)
                            && let Some(sender) = c.sender.clone()
                        {
                            let full = c.selection.all;
                            let pane = notice
                                .content
                                .pane
                                .as_deref()
                                .and_then(|s| s.strip_prefix("pane-")?.parse::<u64>().ok())
                                .and_then(|i| self.remote_ids(&key).get(&i).copied())
                                .map(PaneId::external);
                            let (host, session) = key.split_once(':').unwrap();
                            let source = self
                                .api
                                .profiles
                                .get(host)
                                .map(|p| format!("{}:{session}", p.label(host)));
                            if (pane.is_some()
                                || (notice.content.pane.is_none() && full)
                                || notice.withdrawn)
                                && self.inbox.mirror(
                                    epoch,
                                    &sender,
                                    source.as_deref().unwrap_or(&key),
                                    pane,
                                    notice,
                                )
                            {
                                self.notifications_changed();
                            }
                        }
                    }
                    _ => {}
                }
                Ok(())
            }
            Message::Offline | Message::Replaced => {
                let restarted = matches!(message, Message::Replaced);
                let refreshing = c.refreshing && !restarted;
                c.sender = None;
                c.follow_new = None;
                let pending = !c.launches.is_empty();
                c.launches.clear();
                c.reads.clear();
                if !refreshing {
                    c.forwards.clear();
                }
                c.visible.clear();
                c.focus = None;
                c.ports.clear();
                if pending {
                    self.discard_unused_import(&key);
                }
                if self.inbox.retire(epoch, None) {
                    self.notifications_changed();
                }
                let shortcut = self
                    .bindings
                    .multiplexer
                    .shortcut(MultiplexerAction::ReconnectRemote);
                if let Some(mux) = &mut self.multiplexer {
                    for p in mux.panes_mut() {
                        if let Some(r) = p.remote_mut().filter(|r| r.key == key) {
                            r.disconnect(restarted, shortcut.as_deref());
                        }
                    }
                }
                self.queue_terminal_redraw();
                if !refreshing {
                    self.notify(
                        Kind::Warning,
                        if restarted {
                            "Session restarted. Retry in Remotes"
                        } else {
                            "Workspace offline"
                        },
                        &key,
                        None,
                    );
                }
                Ok(())
            }
            Message::Resumed(sender, meta, caps) => {
                c.refreshing = false;
                c.capabilities = caps;
                if c.clipboard {
                    let _ = sender.send(ratspace_protocol::Kind::Clipboard, 0, &true);
                }
                c.sender = Some(sender);
                self.notify(Kind::Success, "Workspace reconnected", &key, None);
                self.project(&key, Arc::new(meta), None)
            }
        };
        if let Err(e) = result {
            self.notify(Kind::Warning, "Remote workspace", e.to_string(), None);
        }
        let _ = done.send(());
    }

    fn validate_workspace(meta: &Workspace) -> Result<()> {
        ensure!(
            meta.panes.len() <= 512
                && meta.tabs.len() <= 512
                && meta.tabs.iter().map(|t| t.panes.len()).sum::<usize>() <= 4096,
            "remote workspace too large"
        );
        Ok(())
    }

    pub(super) fn project(
        &mut self,
        key: &str,
        meta: Arc<Workspace>,
        pick: Option<&Pick>,
    ) -> Result<()> {
        let mut ids = self.remote_ids(key);
        Self::validate_workspace(&meta)?;
        let mut layout_changed = false;
        let grid = if self.space.visible {
            self.space.layout_size
        } else {
            self.terminal_size()
        };
        let link = self.api.imports.get_mut(key).context("disconnected")?;
        let tx = link.sender.as_ref().context("disconnected")?;
        ensure!(
            meta.generation == link.generation,
            "session identity changed"
        );
        let mux = self.multiplexer.as_mut().context("workspace unavailable")?;
        let previous = mux.active_pane_id();
        let mut first = None;
        let mut added = vec![];
        let selected = link.selection.selected_ids(&meta);
        let gone: Vec<_> = ids
            .iter()
            .filter(|(n, _)| !selected.contains(n))
            .map(|(_, i)| *i)
            .collect();
        ids.retain(|n, _| selected.contains(n));
        let additions = selected.len() - ids.len();
        ensure!(
            mux.panes().count() + additions <= 512,
            "too many panes to import"
        );
        // The browser only needs tab membership, labels and pane kinds. Focus,
        // geometry, progress reports and screen updates leave its tree alone.
        let labels = |p: &ratspace_client::model::Pane| (p.id, p.graphical, p.component.is_some());
        if link.latest.tabs != meta.tabs
            || link.latest.panes.len() != meta.panes.len()
            || link
                .latest
                .panes
                .iter()
                .zip(&meta.panes)
                .any(|(a, b)| labels(a) != labels(b) || a.title != b.title)
        {
            link.catalog_revision += 1;
        }
        link.latest = meta.clone();
        link.layouts
            .retain(|name, _| meta.tabs.iter().any(|t| t.id == *name));
        for tab in &meta.tabs {
            let whole = link.selection.whole_tab(tab);
            // Expanding a single-pane import to its whole tab keeps the same
            // local IDs and connections, without splitting unrelated local panes.
            if whole && pick.is_some() && !link.layouts.contains_key(&tab.id) {
                let number = mux.next_tab_number();
                for n in tab
                    .panes
                    .iter()
                    .filter(|n| link.selection.panes.contains(n))
                {
                    if let Some(&id) = ids.get(n) {
                        layout_changed |= mux.move_to_tab(id, number, grid, self.output_size);
                        first.get_or_insert(id);
                    }
                }
            }
            if whole && pick.is_some() {
                for n in &tab.panes {
                    link.selection.panes.remove(n);
                }
            }
            let mut index = tab
                .panes
                .iter()
                .find_map(|n| mux.tab_for_pane(*ids.get(n)?));

            // A numbered tab is only a local reservation until its first
            // shell arrives. Keep its identity when the host fills it.
            if link.desktop
                && index.is_none()
                && mux.active_tab_empty()
                && (tab.number.parse() == Ok(mux.active_tab_number())
                    || (link.follow_new.is_some()
                        && link.capabilities & ratspace_protocol::NUMBERED_TABS == 0))
            {
                index = Some(mux.active_tab_index());
            }

            for n in &tab.panes {
                if !link.selection.includes(tab, *n) {
                    continue;
                }
                let Some(info) = meta.panes.iter().find(|p| p.id == *n) else {
                    continue;
                };
                if let Some(id) = ids.get(n) {
                    if let Some(pane) = mux.pane_mut(*id) {
                        layout_changed |= pane.remote().is_some_and(|r| r.space != info.space);
                        pane.remote_meta(info);
                        if let Some(remote) = pane.remote_mut()
                            && remote.sender.is_none()
                        {
                            remote.sender = Some(tx.clone());
                            remote.fit();
                        }
                    }
                    continue;
                }
                let pane = Pane::imported(
                    key,
                    &meta.host,
                    &meta.generation,
                    info,
                    tx.clone(),
                    &self.api.profiles,
                );
                let id = if !whole {
                    let (_, axis) = mux.tab_split(mux.active_tab_index(), grid, self.output_size);
                    mux.split_active(pane, axis)
                        .context("cannot split current tab")?
                } else if let Some(i) = index {
                    let axis = if info.area.y > 0 {
                        SplitAxis::TopBottom
                    } else {
                        SplitAxis::LeftRight
                    };
                    mux.split_tab(i, pane, axis)
                        .context("cannot split imported tab")?
                } else {
                    let number = if link.desktop {
                        tab.number
                            .parse::<usize>()
                            .ok()
                            .filter(|&n| n > 0 && mux.numbered_tab(n).is_none())
                    } else {
                        None
                    };
                    let id =
                        mux.add_named_tab(pane, number.unwrap_or_else(|| mux.next_tab_number()));
                    index = mux.tab_for_pane(id);
                    id
                };
                first.get_or_insert(id);
                ids.insert(*n, id);
                added.push((id, info));
            }
            if whole && let Some(i) = index {
                let shape = LayoutStamp {
                    layout: tab.layout.clone(),
                    tiles: tab
                        .panes
                        .iter()
                        .filter_map(|n| {
                            meta.panes.iter().find(|p| p.id == *n).map(|p| Tile {
                                id: *n,
                                area: p.area,
                                floating: p.floating,
                            })
                        })
                        .collect::<Vec<_>>(),
                };
                if link.layouts.get(&tab.id) != Some(&shape) {
                    let cells = shape
                        .tiles
                        .iter()
                        .filter_map(|t| Some((*ids.get(&t.id)?, t.area, t.floating)))
                        .collect::<Vec<_>>();
                    layout_changed |= mux.project_layout(i, &tab.layout, &cells);
                    link.layouts.insert(tab.id.clone(), shape);
                }
            }
        }
        for info in &meta.panes {
            let Some(&id) = ids.get(&info.id) else {
                continue;
            };
            let local = mux
                .pane(id)
                .into_iter()
                .flat_map(|p| p.sources.iter().copied())
                .filter(|s| mux.pane(*s).is_some_and(|p| p.remote().is_none()))
                .collect::<Vec<_>>();
            if let Some(p) = mux.pane_mut(id) {
                p.destination = info
                    .destination
                    .and_then(|n| ids.get(&n))
                    .filter(|&&target| target != id)
                    .map(|&pane| crate::multiplexer::Destination { pane, app: None });
                p.sources = info
                    .sources
                    .iter()
                    .filter_map(|n| ids.get(n).copied())
                    .filter(|s| *s != id)
                    .chain(local)
                    .collect();
            }
        }
        let initial = pick.is_some();
        let follow = first.and_then(|_| link.follow_new.take());
        for info in &meta.panes {
            if let Some(id) = ids.get(&info.id) {
                self.api.ports.project_ports(*id, &info.ports, mux);
            }
        }
        if let Some(c) = self.api.imports.get_mut(key) {
            c.check = std::time::Instant::now();
        }
        if (initial || follow.is_some())
            && let Some(id) = first
        {
            mux.select_pane_anywhere(id);
        } else if first.is_some() {
            mux.select_pane_anywhere(previous);
        }
        if !added.is_empty() || layout_changed {
            self.dismiss_splash();
            self.refresh_membership()?;
            if self.space.visible {
                if let (Some(id), Some(Follow::Place(x, y))) = (first, &follow) {
                    self.place_space_terminal(id, *x, *y, false)?;
                } else if initial || follow.is_some() {
                    self.pan_space_tab();
                }
            }
        } else {
            self.queue_terminal_redraw();
        }
        for id in gone {
            // A pane that leaves a followed tab may come back later.
            self.finish_close_pane(id)?;
        }
        Ok(())
    }

    pub(in crate::compositor::state) fn remove_imported(&mut self, id: PaneId) {
        let Some(r) = self
            .multiplexer
            .as_ref()
            .and_then(|m| m.pane(id))
            .and_then(Pane::remote)
        else {
            return;
        };
        let Some(c) = self.api.imports.get_mut(&r.key) else {
            return;
        };
        if c.sender.is_none()
            || c.latest
                .tabs
                .iter()
                .any(|t| t.panes.contains(&r.id) && c.selection.includes(t, r.id))
        {
            c.selection.removed.insert(r.id);
            c.layouts.retain(|name, _| {
                !c.latest
                    .tabs
                    .iter()
                    .any(|t| t.id == *name && t.panes.contains(&r.id))
            });
        }
        if c.ports.remove(&r.id).is_some()
            && let Some(sender) = &c.sender
        {
            let _ = sender.send(ratspace_protocol::Kind::Port, r.id, &Vec::<String>::new());
        }
        if self.inbox.retire(c.epoch, Some(&id.external())) {
            self.notifications_changed();
        }
    }

    pub(super) fn update_subscriptions(&mut self) {
        if self.api.suspend.resumed() {
            for (key, connection) in &mut self.api.imports {
                if !key.starts_with("local:") {
                    let _ = connection.refresh();
                }
            }
        }
        let Some(mux) = &self.multiplexer else { return };
        let focused = self
            .focused_pane_id()
            .filter(|_| {
                !self.detached()
                    && self.host_clipboard_focus() != Some(false)
                    && self.pane_mode.is_none()
            })
            .and_then(|id| mux.pane(id)?.remote());
        let mut imports = std::mem::take(&mut self.api.imports);
        let mut expired = Vec::new();
        for (key, c) in &mut imports {
            let Some(sender) = &c.sender else { continue };
            let now = std::time::Instant::now();
            let mut check_sizes = now >= c.check;
            if check_sizes {
                c.check = now + std::time::Duration::from_millis(250);
                if !c.launches.is_empty() {
                    c.launches.retain(|p| p.deadline > now);
                    if c.launches.is_empty() {
                        expired.push(key.clone());
                    }
                }
                for (id, p) in mux.panes() {
                    let Some(r) = p.remote().filter(|r| &r.key == key) else {
                        continue;
                    };
                    if !r.deliveries.flush(|n, item| {
                        sender.send(ratspace_protocol::Kind::Port, n, item).is_ok()
                    }) {
                        c.check = now + std::time::Duration::from_millis(16);
                    }
                    let names = self.api.ports.subscriptions(id);
                    if c.ports.get(&r.id) != Some(&names)
                        && sender
                            .send(ratspace_protocol::Kind::Port, r.id, &names)
                            .is_ok()
                    {
                        c.ports.insert(r.id, names);
                    }
                }
            }
            // An attach window left behind by a session switch must release
            // its grid sizes. Ordinary imports can still feed headless tools.
            let suspended = c.desktop && self.detached();
            let visible = || {
                mux.panes()
                    .filter_map(|(id, p)| {
                        let r = p.remote()?;
                        if &r.key != key {
                            return None;
                        }
                        let visible = if suspended {
                            false
                        } else if let Some(full) = &self.fullscreen {
                            full.pane == id
                        } else if self.space.visible {
                            self.space_terminal_visible(id)
                        } else {
                            mux.pane_is_visible(id)
                        };
                        visible.then_some(r.id)
                    })
                    .take(128)
            };
            if !visible().eq(c.visible.iter().copied()) {
                let ids: Vec<_> = visible().collect();
                if sender.subscribe(ids.clone(), 1600, 960).is_ok() {
                    c.visible = ids;
                    check_sizes = true;
                    c.focus = c.focus.filter(|n| c.visible.contains(n));
                }
            }
            if check_sizes && c.capabilities & ratspace_protocol::INPUT != 0 {
                for (_, p) in mux.panes() {
                    let Some(r) = p.remote().filter(|r| &r.key == key) else {
                        continue;
                    };
                    if c.visible.contains(&r.id) {
                        r.sync_viewport();
                    } else {
                        r.viewport.set(None);
                    }
                }
            }
            let focus = focused
                .filter(|r| &r.key == key && c.visible.contains(&r.id))
                .map(|r| r.id);
            if focus != c.focus {
                use crossterm::event::Event;
                let sent = match (focus, c.focus) {
                    (Some(n), _) => sender.input(n, &Event::FocusGained),
                    (_, Some(n)) => sender.input(n, &Event::FocusLost),
                    _ => unreachable!(),
                };
                if sent.is_ok() {
                    c.focus = focus;
                }
            }
        }
        self.api.imports = imports;
        for key in expired {
            self.discard_unused_import(&key);
        }
    }
}
