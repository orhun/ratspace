//! One local recorder. The compositor only reads changed frames when the
//! socket worker is ready. FFmpeg and the destination file belong to the CLI.
use super::{
    Dispatch, Message, REQUEST_TIMEOUT, Request, Transport, wait_for_reply, write_response,
};
use anyhow::{Context, Result};
use smithay::{
    backend::renderer::element::memory::MemoryRenderBuffer, reexports::calloop::channel,
};
use std::{io::Write, os::unix::net::UnixStream, sync::mpsc, time::Instant};

pub(crate) const FPS: u64 = 24;
pub(crate) const END: u64 = 1 << 63;
pub(crate) const HOLD: u64 = 1 << 62;

enum Packet {
    Pixels(u64, MemoryRenderBuffer),
    Hold(u64),
    End(u64),
}

pub(crate) struct Recorder {
    frames: mpsc::SyncSender<Packet>,
    ready: mpsc::Receiver<()>,
    start: Instant,
    next: u64,
    pub dirty: bool,
    failed: bool,
}

impl Recorder {
    fn index(&self) -> u64 {
        (self.start.elapsed().as_micros() * u128::from(FPS) / 1_000_000) as u64
    }

    pub fn capture(&mut self, read: impl FnOnce() -> Option<MemoryRenderBuffer>) -> Result<()> {
        let index = self.index();
        if index < self.next || (!self.dirty && index - self.next < FPS) {
            return Ok(());
        }
        match self.ready.try_recv() {
            Ok(()) => {}
            Err(mpsc::TryRecvError::Empty) => return Ok(()),
            Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("recorder disconnected"),
        }
        let packet = if self.dirty {
            let Some(buffer) = read() else {
                self.failed = true;
                anyhow::bail!("could not capture the display");
            };
            self.dirty = false;
            Packet::Pixels(index, buffer)
        } else {
            Packet::Hold(index)
        };
        self.frames
            .try_send(packet)
            .map_err(|_| anyhow::anyhow!("recorder disconnected"))?;
        self.next = index + 1;
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // EOF without a final timestamp tells the client to discard a failed capture.
        if self.failed {
            return;
        }
        // The second slot is reserved for the final timestamp.
        let _ = self
            .frames
            .try_send(Packet::End(self.index().max(self.next)));
    }
}

pub(super) fn serve(
    request: Request,
    sender: channel::Sender<Dispatch>,
    mut stream: UnixStream,
) -> Result<()> {
    let (frames, rx) = mpsc::sync_channel(2);
    let (permit, ready) = mpsc::sync_channel(1);
    permit.send(())?;
    let (reply, answer) = mpsc::sync_channel(1);
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let recorder = Recorder {
        frames,
        ready,
        start: Instant::now(),
        next: 0,
        dirty: true,
        failed: false,
    };
    sender
        .send(Dispatch::Call(Message {
            request,
            reply,
            deadline,
            transport: Transport::Record(recorder),
        }))
        .map_err(|_| anyhow::anyhow!("compositor unavailable"))?;
    let response = wait_for_reply(answer, Some(deadline)).context("compositor did not respond")?;
    write_response(&mut stream, &response)?;
    if response.error.is_some() {
        return Ok(());
    }
    for packet in rx {
        match packet {
            Packet::Pixels(index, mut pixels) => {
                stream.write_all(&index.to_le_bytes())?;
                pixels.render().draw(|bytes| {
                    stream.write_all(bytes)?;
                    Ok::<_, std::io::Error>(vec![])
                })?;
            }
            Packet::Hold(index) => stream.write_all(&(index | HOLD).to_le_bytes())?,
            Packet::End(index) => {
                stream.write_all(&(index | END).to_le_bytes())?;
                break;
            }
        }
        let _ = permit.send(());
    }
    Ok(())
}
