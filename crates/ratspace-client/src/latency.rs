//! One outstanding probe per monitored session. Use the existing writer so an
//! idle viewer doesn't need another thread or a polling loop.
use ratspace_protocol::{Kind, Packet};
use std::{
    io::{self, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Probe {
    start: Instant,
    pending: AtomicU64,
    sample: AtomicU64,
    confirmed: AtomicU64,
}

impl Probe {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            pending: AtomicU64::new(0),
            sample: AtomicU64::new(0),
            confirmed: AtomicU64::new(0),
        }
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_micros() as u64 + 1
    }

    pub fn reply(&self, stamp: u64) {
        if stamp != 0
            && self
                .pending
                .compare_exchange(stamp, 0, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            self.confirmed.store(stamp, Ordering::Relaxed);
            self.sample
                .store(self.now().saturating_sub(stamp).max(1), Ordering::Relaxed);
        }
    }

    pub fn milliseconds(&self) -> Option<u64> {
        let us = self.sample.load(Ordering::Relaxed);
        (us > 0).then(|| us.div_ceil(1000))
    }

    pub fn fresh_stamp(&self) -> u64 {
        self.now()
            .max(self.pending.load(Ordering::Relaxed).saturating_add(1))
    }

    pub fn confirmed(&self, stamp: u64) -> bool {
        self.confirmed.load(Ordering::Relaxed) >= stamp
    }

    fn ping(&self, writer: &mut impl Write) -> io::Result<()> {
        let stamp = self.now();
        match self
            .pending
            .compare_exchange(0, stamp, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => Packet::new(Kind::Ping, stamp, vec![]).write(writer),
            Err(sent) if stamp.saturating_sub(sent) >= TIMEOUT.as_micros() as u64 => {
                Err(io::ErrorKind::TimedOut.into())
            }
            Err(_) => Ok(()),
        }
    }

    pub fn write(&self, rx: mpsc::Receiver<Packet>, writer: &mut impl Write) -> io::Result<()> {
        let mut next = None;
        loop {
            let packet = if let Some(deadline) = next {
                let now = Instant::now();
                if deadline <= now {
                    self.ping(writer)?;
                    next = Some(now + PERIOD);
                    continue;
                }
                match rx.recv_timeout(deadline - now) {
                    Ok(p) => p,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            } else {
                let Ok(p) = rx.recv() else { break };
                p
            };
            if packet.kind == Kind::Ping {
                if packet.pane == 0 {
                    self.ping(writer)?;
                } else {
                    self.pending.store(packet.pane, Ordering::Relaxed);
                    packet.write(writer)?;
                }
                next = Some(Instant::now() + PERIOD);
            } else {
                packet.write(writer)?;
            }
        }
        Ok(())
    }
}

#[test]
fn only_the_matching_reply_completes_a_probe() {
    let probe = Probe::new();
    let mut bytes = vec![];
    probe.ping(&mut bytes).unwrap();
    probe.ping(&mut bytes).unwrap();
    let mut reader = &bytes[..];
    let stamp = Packet::read(&mut reader).unwrap().pane;
    assert!(reader.is_empty());
    let fresh = probe.fresh_stamp();
    probe.reply(stamp + 1);
    assert_eq!(probe.milliseconds(), None);
    probe.reply(stamp);
    assert!(probe.milliseconds().is_some());
    assert!(!probe.confirmed(fresh));
    let (tx, rx) = mpsc::channel();
    tx.send(Packet::new(Kind::Ping, fresh, vec![])).unwrap();
    drop(tx);
    probe.write(rx, &mut Vec::new()).unwrap();
    probe.reply(stamp);
    assert!(!probe.confirmed(fresh));
    probe.reply(fresh);
    assert!(probe.confirmed(fresh));
}
