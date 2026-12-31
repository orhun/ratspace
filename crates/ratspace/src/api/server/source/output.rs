//! Streaming operations only run on bounded workers. Both pipes must drain
//! even after hitting their individual limits, or the child can deadlock.
use super::{Approved, Query, Reply, read};
use anyhow::{Context, Result, ensure};
use smithay::reexports::rustix::event::{PollFd, PollFlags, poll};
use std::{
    io::Read,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub(super) const CHUNK: usize = 32 * 1024;
const STDOUT: usize = 8 * 1024 * 1024;
const STDERR: usize = 1024 * 1024;

#[derive(Default, serde::Serialize)]
struct Finish {
    code: Option<i32>,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

struct Process {
    child: Child,
    reaped: bool,
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        use rustix::process::{Pid, Signal, kill_process_group};
        if let Some(pid) = Pid::from_raw(self.child.id() as i32) {
            let _ = kill_process_group(pid, Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn run(
    job: Approved,
    mut send: impl FnMut(&[u8]) -> Result<()>,
    cancelled: impl Fn() -> bool,
) -> Result<Reply> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let check = || {
        ensure!(!cancelled(), "component disconnected");
        ensure!(Instant::now() < deadline, "source operation timed out");
        Ok::<_, anyhow::Error>(())
    };
    let _lease = if matches!(job.query, Query::Exec { .. }) {
        crate::session::command_slot()?
    } else {
        crate::session::source_slot(Instant::now() + Duration::from_secs(8))?
    };
    check()?;
    let mut finish = Finish::default();
    let mut left = [STDOUT, STDERR];
    let mut buf = vec![0; CHUNK + 1];
    let mut drain = |pipe: usize, input: &mut dyn Read| -> Result<bool> {
        buf[0] = 3 + pipe as u8;
        let n = input.read(&mut buf[1..])?;
        let keep = left[pipe].min(n);
        if keep != 0 {
            send(&buf[..=keep])?;
            left[pipe] -= keep;
        }
        if n > keep {
            if pipe == 0 {
                finish.stdout_truncated = true;
            } else {
                finish.stderr_truncated = true;
            }
        }
        Ok(n != 0)
    };
    if let Query::StreamFile { path } = &job.query {
        let mut file = read::open_file(&job.dir, path)?.take(STDOUT as u64 + 1);
        while drain(0, &mut file)? {
            check()?;
        }
        finish.code = Some(0);
    } else {
        let mut command = match job.query {
            Query::Exec { args, .. } => {
                let mut cmd = Command::new(job.executable.context("command not approved")?);
                cmd.args(args);
                cmd
            }
            Query::GitDiff => {
                let mut cmd = Command::new("git");
                cmd.env_remove("GIT_DIR")
                    .env_remove("GIT_WORK_TREE")
                    .env_remove("GIT_INDEX_FILE")
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .args([
                        "--no-optional-locks",
                        "-c",
                        "core.fsmonitor=false",
                        "diff",
                        "--no-color",
                        "--no-ext-diff",
                        "--no-textconv",
                        "--ignore-submodules=all",
                        "--",
                    ]);
                cmd
            }
            _ => anyhow::bail!("expected a streaming query"),
        };
        let mut process = Process {
            child: command
                .current_dir(job.dir)
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
            reaped: false,
        };
        let mut stdout = process.child.stdout.take().unwrap();
        let mut stderr = process.child.stderr.take().unwrap();
        let mut open = [true, true];
        while open[0] || open[1] {
            check()?;
            let mut fds = [
                PollFd::new(&stdout, PollFlags::IN),
                PollFd::new(&stderr, PollFlags::IN),
            ];
            let range = usize::from(!open[0])..(1 + usize::from(open[1]));
            poll(
                &mut fds[range],
                Some(&Duration::from_millis(100).try_into()?),
            )?;
            let out = open[0] && !fds[0].revents().is_empty();
            let err = open[1] && !fds[1].revents().is_empty();
            if out {
                open[0] = drain(0, &mut stdout)?;
            }
            if err {
                open[1] = drain(1, &mut stderr)?;
            }
        }
        loop {
            check()?;
            if let Some(status) = process.child.try_wait()? {
                finish.code = status.code();
                // Reaped, so its process ID is no longer ours to signal.
                process.reaped = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let mut bytes = vec![5];
    serde_json::to_writer(&mut bytes, &finish)?;
    Ok(Reply(bytes))
}
