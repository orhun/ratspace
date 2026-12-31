//! Grant credit after writing each chunk to the SDK. Neither the compositor
//! nor the session input reader waits for a slow component to consume data.
use super::{Approved, Reply, Route, Sample, answer, output};
use anyhow::{Context, Result, ensure};
use ratspace_protocol::{Kind, Packet};
use std::{
    io::Write,
    os::unix::net::UnixStream,
    sync::{
        atomic::AtomicUsize,
        mpsc::{Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

pub(super) const WINDOW: usize = 8;
static WORKERS: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
pub(crate) struct Flows(Vec<Flow>);

struct Flow {
    token: u64,
    credits: async_channel::Sender<()>,
    worker: std::thread::Thread,
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.credits.close();
        self.worker.unpark();
    }
}

impl Flows {
    pub(crate) fn credit(&mut self, packet: Packet) {
        if let Some(i) = self.0.iter().position(|flow| flow.token == packet.pane) {
            if packet.bytes.is_empty() {
                let _ = self.0[i].credits.try_send(());
                self.0[i].worker.unpark();
            } else {
                self.0.swap_remove(i);
            }
        }
    }

    pub(super) fn start(
        &mut self,
        token: u64,
        job: Approved,
        samples: SyncSender<Sample>,
    ) -> Result<()> {
        self.0.retain(|flow| !flow.credits.is_closed());
        ensure!(
            !self.0.iter().any(|flow| flow.token == token),
            "duplicate stream token"
        );
        let slot = super::super::Slot::acquire(&WORKERS, 8).context("source stream queue full")?;
        let (tx, rx) = async_channel::bounded(WINDOW);
        let mut available = WINDOW;
        let worker = std::thread::Builder::new()
            .name("component-stream".into())
            .spawn(move || {
                let _slot = slot;
                let result = output::run(
                    job,
                    |bytes| {
                        if available == 0 {
                            let until = Instant::now() + Duration::from_secs(5);
                            while rx.try_recv().is_err() {
                                ensure!(
                                    !rx.is_closed() && Instant::now() < until,
                                    "component stopped reading"
                                );
                                std::thread::park_timeout(
                                    until.saturating_duration_since(Instant::now()),
                                );
                            }
                        } else {
                            available -= 1;
                        }
                        samples
                            .send(answer(token, Ok(Reply(bytes.to_vec()))))
                            .map_err(|_| anyhow::anyhow!("peer disconnected"))
                    },
                    || rx.is_closed(),
                );
                let _ = samples.send(answer(token, result));
            })?;
        self.0.push(Flow {
            token,
            credits: tx,
            worker: worker.thread().clone(),
        });
        Ok(())
    }
}

pub(super) fn write_frame(socket: &mut UnixStream, data: &[u8]) -> Result<()> {
    socket.write_all(&(data.len() as u32).to_le_bytes())?;
    socket.write_all(data)?;
    Ok(())
}

fn gone(socket: &UnixStream) -> bool {
    use smithay::reexports::rustix::event::{PollFd, PollFlags, poll};
    let mut fds = [PollFd::new(socket, PollFlags::IN)];
    poll(&mut fds, Some(&Default::default())).is_err() || !fds[0].revents().is_empty()
}

pub(super) fn forward(
    socket: &mut UnixStream,
    route: Route,
    rx: Receiver<Result<Route>>,
    token: u64,
) -> Result<()> {
    match route {
        Route::Local(job) => {
            let reader = socket.try_clone()?;
            let reply = output::run(job, |bytes| write_frame(socket, bytes), || gone(&reader))?;
            write_frame(socket, &reply.0)
        }
        Route::Remote(_) => anyhow::bail!("missing stream handshake"),
        Route::Started(sender) => {
            let deadline = Instant::now() + Duration::from_secs(72);
            let result = (|| loop {
                ensure!(
                    Instant::now() < deadline && !gone(socket),
                    "source stream stopped"
                );
                let next = match rx.recv_timeout(Duration::from_millis(100)) {
                    Err(RecvTimeoutError::Timeout) => continue,
                    reply => reply.context("source disconnected")??,
                };
                let Route::Remote(Reply(bytes)) = next else {
                    anyhow::bail!("unexpected source message")
                };
                ensure!(
                    bytes.len() <= output::CHUNK + 1 && matches!(bytes.first(), Some(2..=5)),
                    "invalid source frame"
                );
                write_frame(socket, &bytes)?;
                if matches!(bytes[0], 2 | 5) {
                    return Ok(());
                }
                sender.packet(Packet::new(Kind::SourceCredit, token, vec![]))?;
            })();
            if result.is_err() {
                let _ = sender.packet(Packet::new(Kind::SourceCredit, token, vec![1]));
            }
            result
        }
    }
}
