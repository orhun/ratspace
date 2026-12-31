//! Coalesce bursts off the input queue. A slow component must never block
//! keyboard input, other subscribers, or the PTY reader.
use ratspace_component::ports::{Kind, Update};
use std::sync::{Arc, Mutex};

const CAPACITY: usize = 64;

#[derive(Default, Clone)]
pub(super) struct Inbox(Arc<Mutex<Vec<Update>>>);

impl Inbox {
    /// Returns whether the input worker needs a wakeup, or None for a dropped sample.
    pub(super) fn push(&self, update: Update) -> Option<bool> {
        let mut queue = self.0.lock().unwrap();
        let wake = queue.is_empty();
        match &update {
            Update::Data(next) if next.port.kind == Kind::State => {
                // A signal can depend on the state preceding it. Only coalesce
                // within a run of states, even if the subscriber is overloaded.
                for index in (0..queue.len()).rev() {
                    let Update::Data(prev) = &queue[index] else {
                        break;
                    };
                    if prev.port.kind != Kind::State {
                        break;
                    }
                    if prev.source == next.source && prev.port == next.port {
                        queue.remove(index);
                        break;
                    }
                }
            }
            Update::Disconnected(source) => {
                // Discard stale selections, but keep the context of queued actions.
                let start = queue
                    .iter()
                    .rposition(|old| matches!(old, Update::Data(m) if m.port.kind != Kind::State))
                    .map_or(0, |i| i + 1);
                queue
                    .extract_if(start.., |old| match old {
                        Update::Data(prev) => prev.source == *source,
                        Update::Disconnected(id) => id == source,
                    })
                    .for_each(drop);
            }
            // Leave room for completion signals even during an output burst.
            Update::Data(next) if next.port.kind == Kind::Signal && queue.len() < CAPACITY + 16 => {
            }
            Update::Data(_) if queue.len() >= CAPACITY => return None,
            Update::Data(_) => {}
        }
        queue.push(update);
        Some(wake)
    }

    pub(super) fn take(&self) -> Vec<Update> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratspace_component::ports::{Message, Port};
    use serde_json::json;

    fn sample(port: Port<u64>, n: u64) -> Update {
        Update::Data(Arc::new(Message {
            source: "pane-1".into(),
            port: port.spec(),
            sequence: n,
            data: json!(n),
        }))
    }

    #[test]
    fn signals_observe_the_state_at_the_time_of_the_action() {
        let inbox = Inbox::default();
        inbox.push(sample(Port::state("file"), 1));
        inbox.push(sample(Port::state("file"), 2));
        inbox.push(sample(Port::signal("open"), 3));
        inbox.push(sample(Port::state("file"), 4));
        let sequence: Vec<_> = inbox
            .take()
            .into_iter()
            .filter_map(|update| match update {
                Update::Data(message) => Some(message.sequence),
                _ => None,
            })
            .collect();
        assert_eq!(sequence, [2, 3, 4]);
    }

    #[test]
    fn disconnect_preserves_the_context_of_an_already_queued_action() {
        let inbox = Inbox::default();
        inbox.push(sample(Port::state("file"), 1));
        inbox.push(sample(Port::signal("open"), 2));
        inbox.push(sample(Port::state("file"), 3));
        inbox.push(Update::Disconnected("pane-1".into()));
        assert!(matches!(inbox.take().as_slice(),
            [Update::Data(file), Update::Data(open), Update::Disconnected(_)]
                if file.sequence == 1 && open.sequence == 2));
    }

    #[test]
    fn slow_consumer_keeps_latest_state_and_reports_backpressure() {
        let inbox = Inbox::default();
        for n in 0..CAPACITY {
            assert_eq!(
                inbox.push(sample(Port::stream("sample"), n as u64)),
                Some(n == 0)
            );
        }
        assert_eq!(inbox.push(sample(Port::stream("sample"), 100)), None);
        assert_eq!(inbox.push(sample(Port::signal("done"), 1)), Some(false));
        for n in 1..=100 {
            assert_eq!(inbox.push(sample(Port::state("progress"), n)), Some(false));
        }
        let items = inbox.take();
        assert_eq!(items.len(), CAPACITY + 2);
        assert!(matches!(items.last(), Some(Update::Data(message)) if message.sequence == 100));
        assert_eq!(inbox.push(sample(Port::signal("reset"), 1)), Some(true));
        assert_eq!(inbox.push(sample(Port::signal("reset"), 2)), Some(false));
        assert_eq!(inbox.take().len(), 2);
    }
}
