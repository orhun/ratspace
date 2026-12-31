//! An explicit retry may accept a restarted host. Automatic reconnects never do.
use super::*;
use crate::session::remote::Retry;

impl State {
    pub(in crate::compositor::state::api) fn retry_target(
        &self,
        target: Option<&str>,
    ) -> Result<Retry> {
        let (key, link) = if let Some(key) = target {
            let link = self
                .api
                .imports
                .get(key)
                .context("Workspace is not imported")?;
            ensure!(link.sender.is_none(), "{key} is already connected");
            (key, link)
        } else {
            let mut offline = self.api.imports.iter().filter(|(_, c)| c.sender.is_none());
            let (key, link) = offline.next().context("No offline workspaces")?;
            ensure!(
                offline.next().is_none(),
                "Multiple workspaces are offline. Run `ratspace retry HOST:SESSION`"
            );
            (key.as_str(), link)
        };
        Ok(Retry {
            key: key.to_owned(),
            epoch: link.epoch,
            paired: link.paired,
        })
    }

    pub(in crate::compositor::state::api) fn retry_workspace(
        &mut self,
        opened: Opened,
        epoch: u64,
        tx: channel::Sender<Dispatch>,
    ) -> Result<Value> {
        let key = opened.key.clone();
        let old = self
            .api
            .imports
            .get(&key)
            .filter(|c| c.epoch == epoch)
            .context("Workspace changed while reconnecting")?;
        // The automatic reader may have recovered while the worker was dialing.
        if old.sender.is_some() {
            return Ok(json!({"target": key, "replaced": false}));
        }
        let replaced = old.generation != opened.meta.generation;
        if replaced {
            self.validate_origin(&opened.meta)?;
            Self::validate_workspace(&opened.meta)?;
            let selected = old.selection.selected_ids(&opened.meta);
            ensure!(
                old.selection.all || !selected.is_empty(),
                "The selected panes or tabs no longer exist. Choose a new import in Remotes"
            );
            let mux = self.multiplexer.as_ref().context("workspace unavailable")?;
            let kept = mux
                .panes()
                .filter(|(_, p)| p.remote().is_none_or(|r| r.key != key))
                .count();
            ensure!(kept + selected.len() <= 512, "too many panes to import");
        }

        let mut next = Connection::start(opened, tx)?;
        next.desktop = old.desktop;
        next.selection = old.selection.clone();
        next.catalog_revision = old.catalog_revision + 1;
        if replaced {
            // Do not accidentally subscribe later if a missing ID is reused.
            next.selection
                .panes
                .retain(|id| next.latest.panes.iter().any(|p| p.id == *id));
            next.selection
                .tabs
                .retain(|id| next.latest.tabs.iter().any(|t| t.id == *id));
            // A new host may reuse pane IDs. Discard old mirrors, queued input,
            // approvals and local data connections before projecting new content.
            for id in self.remote_ids(&key).into_values() {
                self.finish_close_pane(id)?;
            }
        } else {
            next.clipboard = old.clipboard;
            if next.clipboard
                && let Some(sender) = &next.sender
            {
                sender.send(ratspace_protocol::Kind::Clipboard, 0, &true)?;
            }
        }
        let meta = next.latest.clone();
        self.api.imports.insert(key.clone(), next);
        self.project(&key, meta, replaced.then_some(&Pick::Workspace))?;
        self.notify(Kind::Success, "Workspace reconnected", &key, None);
        Ok(json!({"target": key, "replaced": replaced}))
    }
}
