//! Reattach exactly the remote panes saved in a workflow.
use super::*;
use crate::api::server::Restore;

impl State {
    pub(in crate::compositor::state::api) fn restore_snapshot(
        &mut self,
        restore: Restore,
    ) -> Result<Value> {
        ensure!(
            !self.workspace_focus_blocked(),
            "workspace focus is temporarily unavailable"
        );
        let Restore {
            name,
            workflow,
            opened,
            sender,
        } = restore;
        // A host can restart or a pane can disappear while another host is
        // connecting. Check every source before changing layout or subscriptions.
        let mut sources = FxHashMap::<String, Vec<u64>>::default();
        for (key, generation, id) in workflow.remotes() {
            let current = self.api.imports.get(key);
            ensure!(
                current.is_none_or(|link| link.generation == generation),
                "{key} restarted. The original pane is no longer available"
            );
            let meta = if let Some(link) = current.filter(|link| link.sender.is_some()) {
                link.latest.as_ref()
            } else {
                let (open, epoch) = opened
                    .iter()
                    .find(|(open, _)| open.key == key)
                    .with_context(|| format!("{key} disconnected. Try again"))?;
                ensure!(
                    current.map(|c| c.epoch) == *epoch,
                    "{key} changed. Try again"
                );
                &open.meta
            };
            Self::validate_workspace(meta)?;
            ensure!(
                meta.generation == generation,
                "{key} restarted. The original pane is no longer available"
            );
            ensure!(
                meta.panes.iter().any(|p| p.id == id)
                    && meta.tabs.iter().any(|t| t.panes.contains(&id)),
                "pane-{id} is no longer open on {key}"
            );
            sources.entry(key.to_owned()).or_default().push(id);
        }

        let mut fresh = Vec::new();
        let result = (|| {
            for (open, epoch) in opened {
                if self
                    .api
                    .imports
                    .get(&open.key)
                    .is_some_and(|c| c.sender.is_some())
                {
                    continue;
                }
                if let Some(epoch) = epoch {
                    self.retry_workspace(open, epoch, sender.clone())?;
                } else {
                    let key = open.key.clone();
                    self.start_import(open, sender.clone(), false)?;
                    fresh.push(key);
                }
            }
            self.restore_workflow(&name, workflow)
        })();
        let panes = match result {
            Ok(panes) => panes,
            Err(error) => {
                for key in fresh {
                    let _ = self.disconnect_workspace(&key);
                }
                return Err(error);
            }
        };
        for (key, ids) in sources {
            let link = self
                .api
                .imports
                .get_mut(&key)
                .context("workspace disconnected")?;
            let meta = link.latest.clone();
            for id in ids {
                link.selection.add(&Pick::Pane(id), &meta);
            }
            // Populate port state and connections without importing sibling panes.
            self.project(&key, meta, None)?;
        }
        self.notify(Kind::Success, "Snapshot restored", name.as_str(), None);
        Ok(json!({"name":name,"panes":panes.iter().map(|id|id.external()).collect::<Vec<_>>()}))
    }
}

impl super::super::WorkspaceApi {
    pub(in crate::compositor::state) fn snapshot_mirror(&self, key: &str, id: u64) -> Result<Pane> {
        let link = self.imports.get(key).context("workspace disconnected")?;
        let meta = &link.latest;
        let info = meta
            .panes
            .iter()
            .find(|p| p.id == id)
            .context("remote pane closed")?;
        Ok(Pane::imported(
            key,
            &meta.host,
            &meta.generation,
            info,
            link.sender.clone().context("workspace offline")?,
            &self.profiles,
        ))
    }
}
