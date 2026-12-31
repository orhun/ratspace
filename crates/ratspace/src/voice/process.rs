//! Run one bounded filter at a time. Neither stdio pipe is shared with the
//! component protocol. Never interpolate a transcript into shell arguments.
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{MemfdFlags, OFlags, fcntl_getfl, fcntl_setfl, memfd_create},
    process::{Pid, Signal, kill_process_group},
};
use std::{
    fs::File,
    io::{ErrorKind, Read, Seek, Write},
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub(super) struct Process(pub(super) Child);

impl Process {
    pub fn spawn(argv: &[String], input: Stdio, output: bool) -> Result<Self> {
        let name = &argv[0];
        let mut command = Command::new(name);
        command
            .args(&argv[1..])
            .process_group(0)
            .stdin(input)
            .stdout(if output {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(Stdio::null())
            .env_remove("RATSPACE_COMPONENT_PROTOCOL");
        // SAFETY: the child performs just the prctl syscall before exec.
        unsafe {
            command.pre_exec(|| {
                rustix::process::set_parent_process_death_signal(Some(Signal::KILL))
                    .map_err(Into::into)
            });
        }
        let child = Self(
            command
                .spawn()
                .with_context(|| format!("Cannot start {name}. Check [voice] and PATH"))?,
        );
        if let Some(fd) = &child.0.stdout {
            fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?;
        }
        if let Some(fd) = &child.0.stdin {
            fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?;
        }
        Ok(child)
    }

    pub fn read(&mut self, buf: &mut [u8]) -> Result<Option<usize>> {
        match self.0.stdout.as_mut().unwrap().read(buf) {
            Ok(n) => Ok(Some(n)),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Keep the leader unreaped until after the group signal to avoid PID reuse.
        if self.0.try_wait().ok().flatten().is_none() {
            if let Some(pid) = Pid::from_raw(self.0.id() as i32) {
                let _ = kill_process_group(pid, Signal::KILL);
            }
            let _ = self.0.wait();
        }
    }
}

pub(super) struct Filter {
    child: Process,
    output: Vec<u8>,
    started: Instant,
    name: String,
}

impl Filter {
    pub fn new(command: &[String], input: Vec<u8>, output: bool) -> Result<Self> {
        // Seekable anonymous memory also works with providers which probe the WAV
        // header. No recording or spoken text goes through a file in /tmp.
        let mut stdin = File::from(memfd_create("voice", MemfdFlags::CLOEXEC)?);
        stdin.write_all(&input)?;
        stdin.rewind()?;
        Ok(Self {
            child: Process::spawn(command, stdin.into(), output)?,
            output: Vec::new(),
            started: Instant::now(),
            name: command[0].clone(),
        })
    }

    // One nonblocking pump for the recorder and the current filter. A slow
    // provider never backs up microphone reads or queues more inference jobs.
    pub fn poll(&mut self) -> Result<Option<String>> {
        ensure!(
            self.started.elapsed() < Duration::from_secs(120),
            "{} timed out",
            self.name
        );
        let child = &mut self.child;
        if child.0.stdout.is_some() {
            let mut buf = [0; 4096];
            loop {
                match child.read(&mut buf)? {
                    Some(0) => {
                        child.0.stdout = None;
                        break;
                    }
                    Some(n) => {
                        ensure!(
                            self.output.len() + n <= 16 * 1024,
                            "Transcript exceeds 16 KiB"
                        );
                        self.output.extend_from_slice(&buf[..n]);
                    }
                    None => return Ok(None),
                }
            }
        }
        let Some(status) = child.0.try_wait()? else {
            return Ok(None);
        };
        if !status.success() {
            if self.name.ends_with("whisper-cli") {
                anyhow::bail!(
                    "Whisper could not transcribe this audio. Press d to check the model or b to switch engines.\n\n{} exited with {status}",
                    self.name
                );
            }
            anyhow::bail!(
                "{} stopped ({status}). Check its command under [voice] in ratspace.toml.",
                self.name
            );
        }
        Ok(Some(String::from_utf8(std::mem::take(&mut self.output))?))
    }
}
