//! Bounded, read-only operations. This module only runs on workers.
use super::{Query, Reply};
use anyhow::{Context, Result, ensure};
use ratspace_protocol::MAX_SOURCE;
use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
use smithay::reexports::rustix::event::{PollFd, PollFlags, poll};
use std::{
    fs::File,
    io::Read,
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

// Resolve once beneath the pane, then reopen that inode only after
// checking its type. Opening a FIFO or device can block or have effects.
fn beneath(dir: &Path, path: &str, directory: bool) -> Result<File> {
    ensure!(
        (directory && path == ".")
            || (!path.is_empty()
                && Path::new(path)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))),
        "expected a relative path without '..'"
    );
    let fd = openat2(
        File::open(dir)?,
        path,
        OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )?;
    let fd = File::from(fd);
    let meta = fd.metadata()?;
    ensure!(
        if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        },
        "wrong source file type"
    );
    Ok(fd)
}

pub(in crate::api::server) fn open_file(dir: &Path, path: &str) -> Result<File> {
    let fd = beneath(dir, path, false)?;
    Ok(File::open(format!("/proc/self/fd/{}", fd.as_raw_fd()))?)
}

pub(super) fn run(dir: &Path, query: &Query) -> Result<Reply> {
    let mut bytes = vec![0]; // First byte is the result code.
    match query {
        Query::ReadFile { path } => {
            open_file(dir, path)?
                .take(MAX_SOURCE as u64 + 1)
                .read_to_end(&mut bytes)?;
        }
        Query::ReadDir { path } => {
            use std::os::unix::ffi::OsStrExt;
            let fd = beneath(dir, path, true)?;
            for entry in std::fs::read_dir(format!("/proc/self/fd/{}", fd.as_raw_fd()))? {
                let entry = entry?;
                let kind = entry.file_type()?;
                bytes.push(if kind.is_dir() {
                    b'd'
                } else if kind.is_file() {
                    b'f'
                } else {
                    b'?'
                });
                bytes.extend_from_slice(entry.file_name().as_bytes());
                bytes.push(0);
                if bytes.len() > MAX_SOURCE + 1 {
                    break;
                }
            }
        }
        Query::GitStatus => status(dir, &mut bytes)?,
        _ => anyhow::bail!("operation requires a stream"),
    }
    if bytes.len() > MAX_SOURCE + 1 {
        bytes.truncate(MAX_SOURCE + 1);
        bytes[0] = 1;
    }
    Ok(Reply(bytes))
}

fn status(dir: &Path, bytes: &mut Vec<u8>) -> Result<()> {
    let mut child = Command::new("git")
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=all",
        ])
        .process_group(0)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let result = (|| {
        let mut stdout = child.stdout.take().context("missing Git output")?;
        let mut buf = [0; 8192];
        while bytes.len() <= MAX_SOURCE + 1 {
            let time = deadline
                .checked_duration_since(Instant::now())
                .context("Git status timed out")?;
            ensure!(
                poll(
                    &mut [PollFd::new(&stdout, PollFlags::IN)],
                    Some(&time.try_into()?)
                )? > 0,
                "Git status timed out"
            );
            let n = stdout.read(&mut buf)?;
            if n == 0 {
                while Instant::now() < deadline {
                    if let Some(status) = child.try_wait()? {
                        ensure!(
                            status.success(),
                            "Git status failed. Check the source repository"
                        );
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                anyhow::bail!("Git status timed out");
            }
            bytes.extend_from_slice(&buf[..n]);
        }
        Ok(())
    })();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        use rustix::process::{Pid, Signal, kill_process_group};
        if let Some(pid) = Pid::from_raw(child.id() as i32) {
            let _ = kill_process_group(pid, Signal::KILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn reads_are_scoped_and_mark_truncation_at_the_exact_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let read = |path: &str| run(dir, &Query::ReadFile { path: path.into() });
        fs::write(dir.join("a"), vec![7; MAX_SOURCE]).unwrap();
        symlink("a", dir.join("link")).unwrap();
        for path in ["", "/", "../a", "a/../a", "link", "."] {
            assert!(read(path).is_err(), "{path}");
        }
        assert_eq!(read("a").unwrap().0[0], 0);
        fs::write(dir.join("a"), vec![7; MAX_SOURCE + 1]).unwrap();
        let reply = read("a").unwrap();
        assert_eq!(reply.0.len(), MAX_SOURCE + 1);
        assert_eq!(reply.0[0], 1);
    }
}
