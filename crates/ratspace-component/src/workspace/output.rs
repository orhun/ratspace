//! Commands use the same linked input as reads. Returning an error from a
//! callback closes the stream and asks the source to stop the command.
use super::{Git, Input, component_id, request};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, Read},
    os::unix::net::UnixStream,
    time::Duration,
};

#[derive(Debug, Deserialize)]
pub struct Exit {
    /// None when the process was terminated by a signal.
    pub code: Option<i32>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

impl Exit {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

#[derive(Debug)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: Exit,
}

/// Blocks are arbitrary bytes. A UTF-8 character may span two blocks.
#[derive(Debug)]
pub enum Chunk<'a> {
    Stdout(&'a [u8]),
    Stderr(&'a [u8]),
}

impl Input {
    /// Run an exact command approved by the source host. No shell is involved.
    pub fn exec<'a>(
        &self,
        program: &str,
        args: impl IntoIterator<Item = &'a str>,
    ) -> io::Result<Output> {
        self.collect(command(program, args))
    }

    /// Receive both pipes as the process writes them. Run this on a worker.
    pub fn exec_stream<'a>(
        &self,
        program: &str,
        args: impl IntoIterator<Item = &'a str>,
        receive: impl FnMut(Chunk<'_>) -> io::Result<()>,
    ) -> io::Result<Exit> {
        self.stream(command(program, args), receive)
    }

    /// Read up to 8 MiB incrementally. Returns true if there were more bytes.
    pub fn read_file_stream(
        &self,
        path: &str,
        mut receive: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<bool> {
        let status = self.stream(
            json!({"op":"stream-file","path":path}),
            |block| match block {
                Chunk::Stdout(data) => receive(data),
                Chunk::Stderr(_) => Err(io::Error::other("unexpected file stream")),
            },
        )?;
        Ok(status.stdout_truncated)
    }

    fn collect(&self, query: Value) -> io::Result<Output> {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let status = self.stream(query, |block| {
            match block {
                Chunk::Stdout(data) => stdout.extend_from_slice(data),
                Chunk::Stderr(data) => stderr.extend_from_slice(data),
            }
            Ok(())
        })?;
        Ok(Output {
            stdout,
            stderr,
            status,
        })
    }

    fn stream(
        &self,
        query: Value,
        receive: impl FnMut(Chunk<'_>) -> io::Result<()>,
    ) -> io::Result<Exit> {
        let path = std::env::var_os("RATSPACE_SOCKET")
            .ok_or_else(|| io::Error::other("missing RATSPACE_SOCKET"))?;
        let (started, mut reader) = request(
            UnixStream::connect(path)?,
            "component.source",
            &json!({"id":component_id()?, "source": self.id, "query":query}),
        )?;
        if started["stream"] != true {
            return Err(io::Error::other("missing source stream"));
        }
        reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(75)))?;
        decode(&mut reader, receive)
    }
}

fn command<'a>(program: &str, args: impl IntoIterator<Item = &'a str>) -> Value {
    let args: Vec<_> = args.into_iter().collect();
    json!({"op":"exec", "program":program, "args":args})
}

impl Git<'_> {
    /// Unstaged changes in tracked files, like plain git diff.
    pub fn diff(&self) -> io::Result<Output> {
        self.0.collect(json!({"op":"git-diff"}))
    }

    pub fn diff_stream(
        &self,
        receive: impl FnMut(Chunk<'_>) -> io::Result<()>,
    ) -> io::Result<Exit> {
        self.0.stream(json!({"op":"git-diff"}), receive)
    }
}

fn decode(
    reader: &mut impl Read,
    mut receive: impl FnMut(Chunk<'_>) -> io::Result<()>,
) -> io::Result<Exit> {
    let mut buffer = vec![0; 32 * 1024 + 1];
    let mut remaining = [8 * 1024 * 1024usize, 1024 * 1024];
    loop {
        let mut size = [0; 4];
        reader.read_exact(&mut size)?;
        let frame = buffer
            .get_mut(..u32::from_le_bytes(size) as usize)
            .ok_or_else(|| io::Error::other("oversized source frame"))?;
        reader.read_exact(frame)?;
        match frame {
            [2, msg @ ..] => {
                return Err(io::Error::other(String::from_utf8_lossy(msg).into_owned()));
            }
            [pipe @ (3 | 4), data @ ..] if !data.is_empty() => {
                let left = &mut remaining[usize::from(*pipe - 3)];
                *left = left
                    .checked_sub(data.len())
                    .ok_or_else(|| io::Error::other("source output limit exceeded"))?;
                receive(if *pipe == 3 {
                    Chunk::Stdout(data)
                } else {
                    Chunk::Stderr(data)
                })?;
            }
            [5, meta @ ..] => return Ok(serde_json::from_slice(meta)?),
            _ => return Err(io::Error::other("invalid source frame")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_oversize_or_incomplete_streams() {
        for bytes in [&[255u8; 4][..], &[2, 0, 0, 0, 3, 7], &[1, 0, 0, 0, 5]] {
            assert!(decode(&mut &bytes[..], |_| Ok(())).is_err());
        }
    }
}
