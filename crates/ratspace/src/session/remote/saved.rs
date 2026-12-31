//! Checkpoints remember subscriptions, never credentials, frames, or sharing permissions.
use super::selection::Selection;
use crate::multiplexer::{PaneId, snapshot::Layout};
use anyhow::{Result, ensure};
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
pub(crate) struct SavedImport {
    pub key: String,
    pub generation: String,
    pub paired: bool,
    pub desktop: bool,
    pub selection: Selection,
    pub mirrors: BTreeMap<PaneId, u64>,
}

impl SavedImport {
    pub fn validate(links: &[Self], layout: Option<&Layout>) -> Result<()> {
        ensure!(
            links.len() <= 16 && links.iter().filter(|l| l.desktop).count() <= 1,
            "invalid saved imports"
        );
        let mut keys = FxHashSet::default();
        let mut local = FxHashSet::default();
        for link in links {
            let _: ratspace_client::Target = link.key.parse()?;
            ensure!(
                keys.insert(&link.key)
                    && !link.generation.is_empty()
                    && link.generation.len() <= 255
                    && !link.generation.chars().any(char::is_control),
                "invalid saved workspace"
            );
            let mut remote = FxHashSet::default();
            for (&id, &n) in &link.mirrors {
                ensure!(
                    n != 0
                        && remote.insert(n)
                        && local.insert(id)
                        && layout.is_some_and(|l| l.is_leaf(id)),
                    "invalid saved remote pane"
                );
            }
        }
        Ok(())
    }
}
