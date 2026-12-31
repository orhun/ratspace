use super::{Lookup, Reply, Route};
use anyhow::Result;
use ratspace_protocol::{Kind, Packet};
use std::{sync::mpsc::SyncSender, time::Instant};

struct Pending {
    streaming: bool,
    token: u64,
    deadline: Instant,
    answer: SyncSender<Result<Route>>,
}

/// A peer reader routes blocks directly to the waiting API worker. Large
/// outputs never schedule one compositor wake-up per block.
#[derive(Clone, Default)]
pub(crate) struct PendingReads(std::sync::Arc<std::sync::Mutex<Vec<Pending>>>);

impl PendingReads {
    pub fn active(&self, now: Instant) -> usize {
        let mut pending = self.0.lock().unwrap();
        pending.retain(|p| p.deadline > now);
        pending.len()
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    pub fn start(&self, sender: &ratspace_client::Sender, pane: u64, lookup: Lookup) -> Result<()> {
        let mut pending = self.0.lock().unwrap();
        sender.send(Kind::Source, pane, &lookup.read)?;
        let streaming = lookup.read.query.streaming();
        if streaming {
            let _ = lookup.answer.try_send(Ok(Route::Started(sender.clone())));
        }
        pending.push(Pending {
            streaming,
            token: lookup.read.token,
            deadline: lookup.deadline,
            answer: lookup.answer,
        });
        Ok(())
    }

    pub fn deliver(&self, packet: Packet) {
        let mut pending = self.0.lock().unwrap();
        let Some(index) = pending.iter().position(|q| q.token == packet.pane) else {
            return;
        };
        let item = &pending[index];
        let more = item.streaming && matches!(packet.bytes.first(), Some(3 | 4));
        let delivered = item.deadline > Instant::now()
            && item
                .answer
                .try_send(Ok(Route::Remote(Reply(packet.bytes))))
                .is_ok();
        if !more || !delivered {
            pending.swap_remove(index);
        }
    }
}
