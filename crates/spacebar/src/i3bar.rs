//! Supervise an i3bar status command and decode its streaming JSON output.

use std::{
    io::{self, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{SyncSender, sync_channel},
    thread,
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use smithay_client_toolkit::reexports::calloop::channel::{self, Channel};

const MAX_FRAME: usize = 256 * 1024;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Block {
    pub full_text: String,
    #[serde(default)]
    pub short_text: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub urgent: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub instance: Option<String>,
    #[serde(default = "default_separator")]
    pub separator: bool,
}

fn default_separator() -> bool {
    true
}

#[derive(Deserialize)]
struct Header {
    version: u32,
    #[serde(default)]
    click_events: bool,
}

pub enum Event {
    Header(bool),
    Blocks(Vec<Block>),
    End(String),
}

/// Owns the provider so it cannot outlive the compositor.
pub struct Provider {
    child: Child,
    clicks: SyncSender<Vec<u8>>,
    clicks_enabled: bool,
}

impl Provider {
    pub fn spawn(command: &[String]) -> Result<Option<(Self, Channel<Event>)>> {
        let Some((program, args)) = command.split_first() else {
            return Ok(None);
        };
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("start status command {program:?}"))?;
        let stdout = child.stdout.take().expect("stdout was piped");
        let mut stdin = child.stdin.take().expect("stdin was piped");
        let (clicks, events) = sync_channel::<Vec<u8>>(32);
        let provider = Self {
            child,
            clicks,
            clicks_enabled: false,
        };
        thread::Builder::new()
            .name("status-clicks".into())
            .spawn(move || {
                let mut first = true;
                while let Ok(event) = events.recv() {
                    let prefix = if first {
                        b"[\n".as_slice()
                    } else {
                        b",\n".as_slice()
                    };
                    if stdin
                        .write_all(prefix)
                        .and_then(|_| stdin.write_all(&event))
                        .and_then(|_| stdin.write_all(b"\n"))
                        .and_then(|_| stdin.flush())
                        .is_err()
                    {
                        break;
                    }
                    first = false;
                }
            })
            .context("start status click writer")?;
        let (sender, receiver) = channel::sync_channel(4);
        thread::Builder::new()
            .name("status-reader".into())
            .spawn(move || {
                if let Err(error) = read_stream(stdout, &sender) {
                    let _ = sender.send(Event::End(format!("{error:#}")));
                } else {
                    let _ = sender.send(Event::End("status command exited".into()));
                }
            })
            .context("start status reader")?;
        Ok(Some((provider, receiver)))
    }

    pub fn enable_clicks(&mut self, enabled: bool) {
        self.clicks_enabled = enabled;
    }

    pub fn click<T: Serialize>(&mut self, event: &T) {
        if !self.clicks_enabled {
            return;
        }
        if let Ok(event) = serde_json::to_vec(event) {
            let _ = self.clicks.try_send(event);
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn next_nonspace(reader: &mut impl Read) -> io::Result<Option<u8>> {
    let mut byte = [0];
    loop {
        if reader.read(&mut byte)? == 0 {
            return Ok(None);
        }
        if !byte[0].is_ascii_whitespace() {
            return Ok(Some(byte[0]));
        }
    }
}

/// Read one object or array, respecting nesting and quoted strings.
fn json_frame(reader: &mut impl Read, first: u8) -> Result<Vec<u8>> {
    let mut data = vec![first];
    let mut depth = 1usize;
    let mut quoted = false;
    let mut escaped = false;
    let mut byte = [0];
    while depth > 0 {
        reader
            .read_exact(&mut byte)
            .context("incomplete status JSON")?;
        let b = byte[0];
        data.push(b);
        if data.len() > MAX_FRAME {
            bail!("status JSON frame exceeds {MAX_FRAME} bytes");
        }
        if quoted {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quoted = false;
            }
        } else {
            match b {
                b'"' => quoted = true,
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                _ => {}
            }
        }
    }
    Ok(data)
}

fn read_stream(stdout: impl Read, sender: &channel::SyncSender<Event>) -> Result<()> {
    let mut reader = BufReader::new(stdout);
    if next_nonspace(&mut reader)? != Some(b'{') {
        bail!("expected i3bar protocol header");
    }
    let header: Header = serde_json::from_slice(&json_frame(&mut reader, b'{')?)
        .context("invalid i3bar protocol header")?;
    if header.version != 1 {
        bail!("unsupported i3bar protocol version {}", header.version);
    }
    if sender.send(Event::Header(header.click_events)).is_err() {
        return Ok(());
    }
    if next_nonspace(&mut reader)? != Some(b'[') {
        bail!("expected status array");
    }
    let mut first = true;
    loop {
        let Some(mut token) = next_nonspace(&mut reader)? else {
            return Ok(());
        };
        if token == b']' {
            return Ok(());
        }
        if !first {
            if token != b',' {
                bail!("expected status array separator");
            }
            token = next_nonspace(&mut reader)?.context("incomplete status array")?;
        }
        if token != b'[' {
            bail!("expected status block array");
        }
        let blocks: Vec<Block> = serde_json::from_slice(&json_frame(&mut reader, b'[')?)
            .context("invalid status blocks")?;
        if sender.send(Event::Blocks(blocks)).is_err() {
            return Ok(());
        }
        first = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{Event, MAX_FRAME, json_frame, read_stream};
    use smithay_client_toolkit::reexports::calloop::channel;

    #[test]
    fn reads_multiple_status_frames_with_escaped_text() {
        let (sender, receiver) = channel::sync_channel(4);
        let stream = br#"{"version":1,"click_events":true}
        [ [{"full_text":"a \\\"[x]\\\""}], [{"full_text":"next"}] ]"#;
        read_stream(&stream[..], &sender).unwrap();
        assert!(matches!(receiver.try_recv().unwrap(), Event::Header(true)));
        let Event::Blocks(first) = receiver.try_recv().unwrap() else {
            panic!("missing first frame")
        };
        assert!(first[0].full_text.contains("[x]"));
        let Event::Blocks(second) = receiver.try_recv().unwrap() else {
            panic!("missing second frame")
        };
        assert_eq!(second[0].full_text, "next");
    }

    #[test]
    fn rejects_unsupported_versions_and_incomplete_frames() {
        let (sender, _receiver) = channel::sync_channel(4);
        assert!(read_stream(&br#"{"version":2}[]"#[..], &sender).is_err());
        assert!(json_frame(&mut &b"\"unfinished"[..], b'[').is_err());
    }

    #[test]
    fn rejects_oversized_frames() {
        let data = vec![b' '; MAX_FRAME];
        assert!(json_frame(&mut &data[..], b'[').is_err());
    }
}
