//! Reconnect on the existing network reader. Never replay keystrokes or apply
//! a delta from an old stream to a newly subscribed grid.
use crate::{Change, Client, Message};
use anyhow::{Result, bail};
use std::{sync::mpsc, time::Duration};

pub(super) type Dial = Box<dyn Fn() -> Result<Client> + Send>;

pub(super) fn read(
    mut client: Client,
    dial: Option<Dial>,
    tx: &mpsc::SyncSender<Message>,
    stop: mpsc::Receiver<()>,
) -> Result<()> {
    let mut generation = None;
    loop {
        let error = loop {
            let change = match client.receive() {
                Ok(change) => change,
                Err(error) => break error,
            };
            if let Change::Workspace(meta) = &change {
                generation.get_or_insert_with(|| meta.generation.clone());
            }
            if tx.send(Message::Update(change)).is_err() {
                return Ok(());
            }
        };
        drop(client);
        let (Some(dial), Some(original)) = (
            dial.as_ref(),
            generation.as_deref().filter(|s| !s.is_empty()),
        ) else {
            return Err(error);
        };
        if tx.send(Message::Offline).is_err() {
            return Ok(());
        }
        let mut delay = Duration::from_secs(1);
        loop {
            if !matches!(
                stop.recv_timeout(delay),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                return Ok(());
            }
            delay = (delay * 2).min(Duration::from_secs(30));
            let Ok(mut next) = dial() else { continue };
            next.socket()
                .set_read_timeout(Some(Duration::from_secs(10)))?;
            // The first probe can beat the compositor's first layout.
            let mut first = next.receive();
            if matches!(&first, Ok(Change::Other(p)) if p.kind == ratspace_protocol::Kind::Ping) {
                first = next.receive();
            }
            let Ok(Change::Workspace(meta)) = first else {
                continue;
            };
            if meta.generation != original {
                bail!("The session was replaced. Run ratspace attach again to join it.");
            }
            next.socket().set_read_timeout(None)?;
            if tx
                .send(Message::Resumed(
                    next.sender.clone(),
                    next.socket().try_clone()?,
                    meta,
                ))
                .is_err()
            {
                return Ok(());
            }
            client = next;
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratspace_protocol::{self as wire, Kind, Packet};
    use std::{os::unix::net::UnixStream, thread};

    fn session(generation: &str) -> (Client, UnixStream) {
        let (socket, mut host) = UnixStream::pair().unwrap();
        wire::hello(&mut host, wire::CAPABILITIES).unwrap();
        let client = Client::connect(socket).unwrap();
        wire::negotiate(&mut host, wire::CAPABILITIES).unwrap();
        let m = serde_json::json!({"host":"lab","session":"work","generation":generation,"tabs":[],"panes":[]});
        Packet::new(Kind::Workspace, 0, serde_json::to_vec(&m).unwrap())
            .write(&mut host)
            .unwrap();
        (client, host)
    }

    #[test]
    fn reattaches_only_to_original_generation() {
        let (first, host) = session("original");
        let (tx, rx) = mpsc::sync_channel(4);
        let (_stop, cancel) = mpsc::channel();
        let mut next = ["original", "other"].into_iter();
        let queue = std::sync::Mutex::new(move || session(next.next().unwrap()).0);
        let dial: Dial = Box::new(move || Ok(queue.lock().unwrap()()));
        let worker = thread::spawn(move || read(first, Some(dial), &tx, cancel));
        drop(host);
        let receive = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(receive(), Message::Update(Change::Workspace(_))));
        assert!(matches!(receive(), Message::Offline));
        assert!(matches!(receive(), Message::Resumed(_, _, _)));
        assert!(matches!(receive(), Message::Offline));
        assert!(
            worker
                .join()
                .unwrap()
                .unwrap_err()
                .to_string()
                .contains("replaced")
        );
    }
}
