//! Authorize the requesting component and route only its current inputs.
use super::{PaneId, State};
use crate::api::server::source::{Approved, Lookup, Query, Route};
use anyhow::{Context, Result, ensure};
use ratspace_protocol::{COMPONENTS, INPUT, SOURCE_READS};
use std::time::Instant;

const REQUIRED: u32 = SOURCE_READS | INPUT | COMPONENTS;

impl State {
    pub(super) fn resolve_input(&mut self, lookup: Lookup) {
        let answer = lookup.answer.clone();
        if let Err(e) = self.route_input(lookup) {
            let _ = answer.try_send(Err(e));
        }
    }

    fn route_input(&mut self, lookup: Lookup) -> Result<()> {
        let now = Instant::now();
        ensure!(now < lookup.deadline, "source request expired");
        let mux = self.multiplexer.as_ref().context("workspace unavailable")?;
        let component = PaneId::from_external(lookup.component)
            .and_then(|id| mux.pane(id))
            .filter(|p| {
                p.is_open() && p.component_name().is_some() && p.process_id() == Some(lookup.pid)
            })
            .context("only the running component can inspect its inputs")?;
        let pane = component
            .sources
            .iter()
            .find(|id| id.external() == lookup.source)
            .and_then(|id| mux.pane(*id))
            .filter(|p| p.is_open())
            .context("source is no longer connected")?;
        let Some(remote) = pane.remote() else {
            let dir = pane
                .working_directory()
                .context("source directory unavailable")?;
            let _ = lookup
                .answer
                .try_send(Ok(Route::Local(lookup.read.query.approve(
                    dir,
                    &self.host.components,
                    false,
                )?)));
            return Ok(());
        };
        ensure!(!remote.dimmed(), "source is offline");
        self.api
            .check_host_budget(&remote.key, super::imports::Operation::Read)?;
        let link = self
            .api
            .imports
            .get_mut(&remote.key)
            .context("source unavailable")?;
        ensure!(
            link.capabilities & REQUIRED == REQUIRED
                && (!lookup.read.query.extended()
                    || link.capabilities & ratspace_protocol::SOURCE_STREAMS != 0),
            "update Ratspace on the source host to read component inputs"
        );
        let sender = link.sender.as_ref().context("source is offline")?;
        link.reads.start(sender, remote.id, lookup)
    }

    pub(super) fn authorize_read(&self, caps: u32, id: u64, query: Query) -> Result<Approved> {
        ensure!(
            caps & REQUIRED == REQUIRED
                && (!query.extended() || caps & ratspace_protocol::SOURCE_STREAMS != 0),
            "unsupported source operation"
        );
        let pane = PaneId::from_external(id)
            .and_then(|id| self.multiplexer.as_ref()?.pane(id))
            .filter(|p| p.remote().is_none() && p.is_open())
            .context("source pane unavailable")?;
        let dir = pane
            .working_directory()
            .context("source directory unavailable")?;
        query.approve(dir, &self.host.components, true)
    }
}
