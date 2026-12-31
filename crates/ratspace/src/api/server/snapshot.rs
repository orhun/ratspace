//! Resolve snapshot sources on the socket worker, away from input and rendering.
use super::{Dispatch, wait_for_reply};
use crate::{
    multiplexer::snapshot::Workflow,
    session::{
        Name,
        remote::{Opened, Retry},
        snapshots,
    },
};
use anyhow::{Context, Result, ensure};
use smithay::reexports::calloop::channel;
use std::{
    sync::{Arc, mpsc},
    time::Instant,
};

pub(crate) struct RemoteInfo {
    pub meta: Arc<ratspace_client::model::Workspace>,
    pub retry: Option<Retry>,
}

impl RemoteInfo {
    pub(super) fn lookup(
        key: &str,
        sender: &channel::Sender<Dispatch>,
        deadline: Instant,
    ) -> Result<Option<Self>> {
        let (reply, rx) = mpsc::sync_channel(1);
        sender
            .send(Dispatch::Remote(key.to_owned(), reply))
            .map_err(|_| anyhow::anyhow!("compositor unavailable"))?;
        wait_for_reply(rx, Some(deadline)).context("remote lookup timed out")
    }
}

pub(crate) struct Restore {
    pub name: Name,
    pub workflow: Workflow,
    pub opened: Vec<(Opened, Option<u64>)>,
    pub sender: channel::Sender<Dispatch>,
}

impl Restore {
    pub(super) fn prepare(
        name: Name,
        sender: &channel::Sender<Dispatch>,
        deadline: Instant,
    ) -> Result<Self> {
        let workflow = snapshots::load(&name)?;
        let mut opened = Vec::new();
        let targets = workflow
            .remotes()
            .map(|(key, _, _)| key)
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(targets.len() <= 16, "too many remote workspaces");
        for key in targets {
            ensure!(Instant::now() < deadline, "snapshot restore timed out");
            let cached = RemoteInfo::lookup(key, sender, deadline)?;
            let retry = match cached {
                Some(RemoteInfo { retry: None, .. }) => continue,
                Some(info) => info.retry,
                None => None,
            };
            ensure!(
                !workflow.manual_import,
                "Shared snapshot. Connect to {key} first or import the file with --trust-remotes"
            );
            let connection = match &retry {
                Some(old) => Opened::with_transport(key, old.paired),
                None => Opened::new(key),
            }
            .with_context(|| format!("Cannot reconnect to {key}"))?;
            opened.push((connection, retry.map(|old| old.epoch)));
        }
        Ok(Self {
            name,
            workflow,
            opened,
            sender: sender.clone(),
        })
    }
}
