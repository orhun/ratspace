use super::*;
use crate::session::remote::SavedImport;
use std::collections::BTreeMap;

impl State {
    pub(super) fn watch_profiles(&mut self, tx: channel::Sender<Dispatch>) {
        if self.api.imports.is_empty() {
            self.api.profile_watch = profiles::watch(move |profiles| {
                let _ = tx.send(Dispatch::Profiles(profiles));
            })
            .ok();
            self.api.profiles = profiles::load().unwrap_or_default();
        }
    }

    pub(in crate::compositor::state) fn saved_imports(&self) -> Vec<SavedImport> {
        let mut saved = Vec::new();
        for (key, c) in &self.api.imports {
            let mirrors: BTreeMap<_, _> = self
                .remote_ids(key)
                .into_iter()
                .map(|(remote, local)| (local, remote))
                .collect();
            if mirrors.is_empty() {
                continue;
            }
            saved.push(SavedImport {
                key: key.clone(),
                generation: c.generation.clone(),
                paired: c.paired,
                desktop: c.desktop,
                selection: c.selection.clone(),
                mirrors,
            });
        }
        saved.sort_by(|a, b| a.key.cmp(&b.key));
        saved
    }

    /// Keep each local leaf in place while the usual reader dials in the background.
    pub(in crate::compositor::state) fn restore_imports(
        &mut self,
        imports: Vec<SavedImport>,
        existing: &mut BTreeMap<PaneId, Pane>,
    ) -> Result<()> {
        for saved in imports {
            let tx = self
                .api
                .dispatch
                .clone()
                .context("missing API dispatcher")?;
            self.watch_profiles(tx.clone());
            let mut link =
                Connection::resume(saved.key.clone(), saved.generation, saved.paired, tx)?;
            link.selection = saved.selection;
            link.desktop = saved.desktop;
            let shortcut = self
                .bindings
                .multiplexer
                .shortcut(MultiplexerAction::ReconnectRemote);
            for (id, remote) in saved.mirrors {
                let mut pane = Pane::offline(
                    &saved.key,
                    &link.latest.host,
                    &link.generation,
                    remote,
                    &self.api.profiles,
                );
                if let Some(r) = pane.remote_mut() {
                    r.update_retry_key(shortcut.as_deref());
                }
                existing.insert(id, pane);
            }
            self.api.imports.insert(saved.key, link);
        }
        Ok(())
    }
}
