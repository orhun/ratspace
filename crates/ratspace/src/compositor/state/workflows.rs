//! Bridge between the Space canvas, selection and portable workflows.
pub(super) mod selection;
use super::{State, space::Target};
use crate::{
    multiplexer::{PaneId, snapshot::Workflow},
    notifications::appearance::Kind,
    session::{Name, snapshots, store::Placement},
};
use anyhow::{Context, Result, ensure};
use rustc_hash::{FxHashMap, FxHashSet};

impl State {
    pub(super) fn workflow_request(
        &mut self,
        request: &crate::api::Request,
    ) -> Result<serde_json::Value, crate::api::RpcError> {
        use crate::api::RpcError;
        use serde_json::json;

        if request.method == "snapshot.list" {
            return Ok(json!(snapshots::list()?));
        }
        if request.method == "snapshot.select" {
            if self.detached() {
                return Err(RpcError::invalid("attach a display before selecting panes"));
            }
            if self.idle() {
                return Err(RpcError::invalid("start a terminal before selecting panes"));
            }
            if !self.space.visible {
                self.toggle_space(false)?;
            }
            self.open_snapshots()?;
            if self.space.snapshots.is_none() {
                return Err(RpcError::new(-32000, "snapshot selection unavailable"));
            }
            return Ok(json!(true));
        }
        let name: Name = match request.params.get("name") {
            None if request.method == "snapshot.save" => snapshots::suggest(&snapshots::list()?)?,
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| RpcError::invalid("invalid snapshot name"))?,
            None => return Err(RpcError::invalid("missing snapshot name")),
        };
        if request.method == "snapshot.close" {
            self.close_workflow(&name)?;
            return Ok(json!(true));
        }
        if request.method == "snapshot.delete" {
            snapshots::remove(&name)?;
            self.space.frames.retain(|frame| frame.name != name);
            self.schedule_save();
            self.queue_terminal_redraw();
            self.notify(Kind::Message, "Snapshot deleted", name.as_str(), None);
            return Ok(json!(true));
        }
        if request.method == "snapshot.duplicate" {
            let copy = match request.params.get("copy") {
                None => snapshots::suggest(&snapshots::list()?)?,
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| RpcError::invalid("invalid snapshot name"))?,
            };
            snapshots::save(&copy, &snapshots::load(&name)?)?;
            self.notify(
                Kind::Success,
                "Snapshot duplicated",
                format!("{name} → {copy}"),
                None,
            );
            return Ok(json!({"name":copy}));
        }
        let mut panes = Vec::new();
        if let Some(value) = request.params.get("panes") {
            for id in value
                .as_array()
                .ok_or_else(|| RpcError::invalid("expected pane IDs"))?
            {
                panes.push(
                    id.as_str()
                        .and_then(|s| s.strip_prefix("pane-"))
                        .and_then(|n| n.parse().ok())
                        .and_then(PaneId::from_external)
                        .ok_or_else(|| RpcError::invalid("invalid pane ID"))?,
                );
            }
        }
        if panes.is_empty() {
            panes = self
                .multiplexer
                .as_ref()
                .ok_or_else(|| RpcError::not_found("workspace"))?
                .active_tab_pane_ids();
        }
        self.save_workflow(&name, &self.selected_workflow(&panes)?, false)?;
        Ok(json!({"name":name}))
    }

    fn close_workflow(&mut self, name: &Name) -> Result<()> {
        let index = self
            .space
            .frames
            .iter()
            .rposition(|frame| &frame.name == name)
            .with_context(|| format!("{name} is not open"))?;
        let frame = self.space.frames.remove(index);
        let mut changed = false;
        // A remote pane may be shared by the original and several restored tabs.
        // Never send a close request to its host or close other copies of the group.
        for id in frame.panes.into_iter().rev() {
            let Some(mux) = self.multiplexer.as_mut() else {
                break;
            };
            if mux.pane(id).is_none() {
                continue;
            }
            if mux.pinned(id) {
                if let Some(tab) = frame.restored_tab {
                    changed |= mux.release_shared(id, tab);
                }
                continue;
            }
            if !self
                .space
                .frames
                .iter()
                .any(|other| other.panes.contains(&id))
            {
                self.request_close_pane(id)?;
            }
        }
        if changed {
            self.refresh_membership()?;
        }
        self.schedule_save();
        self.queue_terminal_redraw();
        self.notify(Kind::Message, "Snapshot closed", name.as_str(), None);
        Ok(())
    }

    fn save_workflow(&mut self, name: &Name, workflow: &Workflow, update: bool) -> Result<()> {
        let notice = if update {
            ensure!(
                self.space.expansion(workflow).as_ref() == Some(name),
                "Snapshot group changed"
            );
            snapshots::update(name, workflow)?;
            "Snapshot updated"
        } else {
            snapshots::save(name, workflow)?;
            "Snapshot created"
        };
        self.space
            .track_snapshot(name.clone(), None, workflow.pane_ids());
        self.schedule_save();
        self.queue_terminal_redraw();
        self.notify(Kind::Success, notice, name.as_str(), None);
        Ok(())
    }

    pub(super) fn focus_snapshot(&mut self, ids: &[PaneId]) -> Result<()> {
        let places = self.workflow_placements(&ids.iter().copied().collect());
        if let Some(first) = places.first() {
            let pane = self
                .multiplexer
                .as_ref()
                .map(|m| m.active_pane_id())
                .filter(|id| ids.contains(id))
                .unwrap_or(first.id);
            let target = self
                .focused_window_for_pane(pane)
                .map(Target::App)
                .unwrap_or(Target::Terminal(pane));
            self.space.selected = Some(target.clone());
            self.space_focus(Some(target));
            self.frame_workflow(&places)?;
            self.request_redraw();
        }
        Ok(())
    }

    pub(super) fn selected_workflow(&self, ids: &[PaneId]) -> Result<Workflow> {
        ensure!(
            self.space.visible,
            "switch to Space before saving a snapshot"
        );
        let mux = self.multiplexer.as_ref().context("missing workspace")?;
        let ids = ids.iter().copied().collect::<FxHashSet<_>>();
        let mut apps = FxHashMap::default();
        for (window, id) in &self.window_panes {
            if ids.contains(id)
                && let Some(pid) = self.api.window_pid(window)
                && let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe"))
                && exe.is_absolute()
                && exe.is_file()
            {
                apps.insert(*id, exe);
            }
        }
        let places = self.workflow_placements(&ids);
        ensure!(places.len() == ids.len(), "unknown pane in selection");
        Workflow::capture(mux, places, &apps)
    }

    fn workflow_placements(&self, ids: &FxHashSet<PaneId>) -> Vec<Placement> {
        self.space
            .items
            .iter()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                ids.contains(&id).then_some(Placement {
                    id,
                    position: (item.x, item.y),
                    size: (item.width, item.height),
                })
            })
            .collect()
    }

    pub(super) fn restore_workflow(
        &mut self,
        name: &Name,
        workflow: Workflow,
    ) -> Result<Vec<PaneId>> {
        if !self.space.visible {
            self.toggle_space(false)?;
        }
        self.finish_space_animations()?;
        let mux = self.multiplexer.as_mut().context("missing workspace")?;
        let mut places = workflow.restore(
            mux,
            &self.host,
            self.space.layout_size,
            |area| self.pane_style.inner_area(area),
            |key, id| self.api.snapshot_mirror(key, id),
        )?;
        // Never place a copy over live work. Shift the entire group together.
        let mut right = f64::NEG_INFINITY;
        let mut overlaps = false;
        for item in &mut self.space.items {
            item.moved = true;
            if !matches!(item.target, Target::Terminal(_)) {
                continue;
            }
            let edge = item.x + f64::from(item.width);
            right = right.max(edge);
            overlaps |= places.iter().any(|p| {
                let (x, y) = p.position;
                x < edge
                    && x + f64::from(p.size.0) > item.x
                    && y < item.y + f64::from(item.height)
                    && y + f64::from(p.size.1) > item.y
            });
        }
        if overlaps {
            let left = places
                .iter()
                .map(|p| p.position.0)
                .fold(f64::INFINITY, f64::min);
            for p in &mut places {
                p.position.0 += right + 8. - left;
            }
        }
        let active = mux.active_pane_id();
        let tab = mux.active_tab_id();
        self.dismiss_splash();
        self.sync_space_layout();
        for p in &places {
            if let Some(item) = self
                .space
                .items
                .iter_mut()
                .find(|i| i.target == Target::Terminal(p.id))
            {
                (item.x, item.y) = p.position;
                (item.width, item.height) = p.size;
                item.from = (item.x, item.y, item.width, item.height);
                item.moved = true;
            }
        }
        let target = Target::Terminal(active);
        self.space.selected = Some(target.clone());
        self.space_focus(Some(target));
        self.update_space_placements(true)?;
        self.space
            .track_snapshot(name.clone(), Some(tab), places.iter().map(|p| p.id));
        self.frame_workflow(&places)?;
        self.queue_terminal_redraw();
        self.schedule_save();
        self.request_redraw();
        Ok(places.into_iter().map(|p| p.id).collect())
    }
}
