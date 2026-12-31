//! Feed one recognizer for the whole recording. Never block microphone reads
//! on model loading or a full pipe. The 90-second PCM buffer bounds the backlog.
use super::{Process, Receiver, RecvTimeoutError, STEP, Update, clean_into};
use anyhow::{Context, Result, ensure};
use std::{
    io::{ErrorKind, Write},
    process::Stdio,
    time::{Duration, Instant},
};

pub(super) struct Stream {
    child: Process,
    sent: usize,
    line: Vec<u8>,
    latest: String,
    next: String,
    changed: bool,
}

impl Stream {
    pub fn new(command: &[String]) -> Result<Self> {
        Ok(Self {
            child: Process::spawn(command, Stdio::piped(), true)?,
            sent: 0,
            line: Vec::new(),
            latest: String::new(),
            next: String::new(),
            changed: false,
        })
    }

    fn line(&mut self) -> Result<()> {
        clean_into(std::str::from_utf8(&self.line)?, &mut self.next);
        self.changed |= self.next != self.latest;
        std::mem::swap(&mut self.latest, &mut self.next);
        self.line.clear();
        Ok(())
    }

    fn pump(&mut self, pcm: &[u8], finishing: bool) -> Result<bool> {
        let end = pcm.len() & !1;
        if let Some(stdin) = self.child.0.stdin.as_mut() {
            if self.sent < end {
                match stdin.write(&pcm[self.sent..end]) {
                    Ok(n) => self.sent += n,
                    Err(e)
                        if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                    Err(e) => {
                        return Err(e).context("Vosk stopped. Check the Python package and model");
                    }
                }
            }
            if finishing && self.sent == end {
                self.child.0.stdin = None;
            }
        }
        let mut buf = [0; 4096];
        if self.child.0.stdout.is_some() {
            // Yield to microphone input, cancellation and the finish deadline
            // even if the recognizer keeps writing complete partial results.
            for _ in 0..4 {
                let Some(n) = self.child.read(&mut buf)? else {
                    break;
                };
                if n == 0 {
                    self.child.0.stdout = None;
                    if !self.line.is_empty() {
                        self.line()?;
                    }
                    break;
                }
                for &byte in &buf[..n] {
                    if byte == b'\n' {
                        self.line()?;
                    } else {
                        ensure!(self.line.len() < 16 * 1024, "Transcript exceeds 16 KiB");
                        self.line.push(byte);
                    }
                }
            }
        }
        if self.child.0.stdout.is_none()
            && let Some(status) = self.child.0.try_wait()?
        {
            ensure!(
                finishing && self.sent == end && status.success(),
                "Vosk stopped. Check the Python package and model"
            );
            return Ok(true);
        }
        Ok(false)
    }

    pub fn preview(&mut self, pcm: &[u8], partials: bool, send: &impl Fn(Update)) -> Result<()> {
        self.changed = false;
        self.pump(pcm, false)?;
        if partials && self.changed {
            send(Update::Partial(self.latest.clone()));
        }
        Ok(())
    }

    pub fn finish(mut self, pcm: &[u8], rx: &Receiver<()>) -> Result<String> {
        let start = Instant::now();
        while !self.pump(pcm, true)? {
            ensure!(start.elapsed() < Duration::from_secs(30), "Vosk timed out");
            if !matches!(rx.recv_timeout(STEP), Err(RecvTimeoutError::Timeout)) {
                anyhow::bail!("Cancelled");
            }
        }
        Ok(self.latest)
    }
}

#[test]
fn finishing_drains_multiple_batches_and_keeps_the_last_unterminated_line() {
    let stream = Stream::new(&[
        "sh".into(),
        "-c".into(),
        "cat >/dev/null; yes interim | head -n 3000; printf '  final  words'".into(),
    ])
    .unwrap();
    let (_tx, rx) = std::sync::mpsc::channel();
    assert_eq!(stream.finish(&[0; 3200], &rx).unwrap(), "final words");
}
