//! Retry control messages without ever waiting on a remote writer. Stream
//! samples stay lossy. Their sequence numbers tell the reader about gaps.
use ratspace_component::ports::{Kind, Update};
use std::{cell::RefCell, collections::VecDeque};

const SIGNAL_LIMIT: usize = 64;

#[derive(Default)]
pub(crate) struct Backlog(RefCell<VecDeque<(u64, Update)>>);

impl Backlog {
    pub fn send(&self, id: u64, item: Update, send: impl Fn(u64, &Update) -> bool) -> bool {
        let mut pending = self.0.borrow_mut();
        if pending.is_empty() && send(id, &item) {
            return true;
        }
        match &item {
            Update::Data(next) => match next.port.kind {
                Kind::Stream => return false,
                Kind::Signal if pending.len() >= SIGNAL_LIMIT => return false,
                Kind::Signal => {}
                Kind::State => {
                    // A signal must observe the state that preceded it. Only
                    // replace a stale value after the last such barrier.
                    for i in (0..pending.len()).rev() {
                        let (pane, Update::Data(old)) = &pending[i] else {
                            break;
                        };
                        if old.port.kind != Kind::State {
                            break;
                        }
                        if id == *pane && old.source == next.source && old.port == next.port {
                            pending.remove(i);
                            break;
                        }
                    }
                }
            },
            Update::Disconnected(source) => {
                let barrier = pending.iter().rposition(
                    |(_, u)| matches!(u, Update::Data(m) if m.port.kind == Kind::Signal),
                );
                let mut index = 0;
                pending.retain(|(pane, update)| {
                    let before_signal = barrier.is_some_and(|last| index <= last);
                    index += 1;
                    before_signal
                        || *pane != id
                        || match update {
                            Update::Data(m) => m.source != *source,
                            Update::Disconnected(s) => s != source,
                        }
                });
            }
        }
        // Disconnects are transient too. A stalled destination must not
        // accumulate an unbounded history of removed panes.
        if matches!(item, Update::Disconnected(_)) && pending.len() >= SIGNAL_LIMIT * 2 {
            return false;
        }
        pending.push_back((id, item));
        true
    }

    pub fn flush(&self, mut send: impl FnMut(u64, &Update) -> bool) -> bool {
        let mut pending = self.0.borrow_mut();
        while let Some((id, item)) = pending.front() {
            if !send(*id, item) {
                return false;
            }
            pending.pop_front();
        }
        true
    }

    pub fn forget(&self, id: u64, name: &str) {
        self.0.borrow_mut().retain(|(pane, item)| {
            *pane != id || !matches!(item, Update::Data(m) if m.port.name == name)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratspace_component::ports::{Message, Port};

    fn event(port: Port<u64>, sequence: u64) -> Update {
        Update::Data(
            Message {
                source: "pane-1".into(),
                port: port.spec(),
                sequence,
                data: sequence.into(),
            }
            .into(),
        )
    }

    #[test]
    fn slow_peer_keeps_signal_context_and_retries_the_latest_state() {
        let queue = Backlog::default();
        let full = |_: u64, _: &Update| false;
        const FILE: Port<u64> = Port::state("file");
        for n in 1..100 {
            assert!(queue.send(2, event(FILE, n), full));
        }
        assert!(!queue.send(2, event(Port::stream("log"), 1), full));
        assert!(queue.send(2, event(Port::signal("open"), 100), full));
        assert!(queue.send(2, event(FILE, 101), full));
        assert!(queue.send(3, event(FILE, 102), full));
        queue.forget(3, "file");
        assert!(!queue.flush(full));
        let mut seen = Vec::new();
        assert!(queue.flush(|_, update| {
            let Update::Data(m) = update else {
                unreachable!()
            };
            seen.push(m.sequence);
            true
        }));
        assert_eq!(seen, [99, 100, 101]);
    }
}
