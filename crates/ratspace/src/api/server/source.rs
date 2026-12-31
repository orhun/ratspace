//! Route component reads using a live connection. The owner resolves the
//! directory. Neither a workspace socket nor a shell command crosses the wire.
mod output;
mod pending;
pub(crate) use pending::PendingReads;
mod queue;
mod read;
pub(super) use read::open_file;
mod transfer;
pub(super) use transfer::Flows;

use super::{
    Dispatch, Request, Response,
    stream::{self, Sample},
};
use crate::config::RemoteRead;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ratspace_protocol::{Kind, Packet};
use serde::{Deserialize, Serialize};
use serde_json::json;
use smithay::reexports::calloop::channel::Sender;
use std::{
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::mpsc::{self, SyncSender},
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Query {
    GitStatus,
    GitDiff,
    StreamFile { path: String },
    Exec { program: String, args: Vec<String> },
    ReadDir { path: String },
    ReadFile { path: String },
}

impl Query {
    pub(crate) fn extended(&self) -> bool {
        !matches!(self, Self::GitStatus | Self::ReadFile { .. })
    }

    pub(crate) fn streaming(&self) -> bool {
        matches!(
            self,
            Self::Exec { .. } | Self::StreamFile { .. } | Self::GitDiff
        )
    }

    pub(crate) fn approve(
        self,
        dir: PathBuf,
        config: &crate::config::Components,
        remote: bool,
    ) -> Result<Approved> {
        let permission = match &self {
            Self::GitStatus => RemoteRead::GitStatus,
            Self::ReadDir { .. } => RemoteRead::ReadDir,
            Self::GitDiff => RemoteRead::GitDiff,
            Self::ReadFile { .. } | Self::StreamFile { .. } => RemoteRead::ReadFile,
            Self::Exec { program, args } => {
                let executable = config.command(program, args)?;
                return Ok(Approved {
                    dir,
                    query: self,
                    executable: Some(executable),
                });
            }
        };
        ensure!(
            !remote || config.remote_reads.contains(&permission),
            "source host has not enabled this operation in components.remote_reads"
        );
        Ok(Approved {
            dir,
            query: self,
            executable: None,
        })
    }
}

/// Constructed only by the machine that owns the pane.
pub(crate) struct Approved {
    dir: PathBuf,
    query: Query,
    executable: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Read {
    pub token: u64,
    pub query: Query,
}

pub(crate) struct Lookup {
    pub component: u64,
    pub pid: u32,
    pub source: String,
    pub read: Read,
    pub deadline: Instant,
    pub answer: SyncSender<Result<Route>>,
}

pub(crate) enum Route {
    Local(Approved),
    Started(ratspace_client::Sender),
    Remote(Reply),
}

/// On the wire only a status byte precedes the raw bytes, so an exact-limit
/// read always fits. Base64 is confined to the local JSON API worker.
pub(crate) struct Reply(pub Vec<u8>);

impl Reply {
    fn json(self) -> Result<serde_json::Value> {
        match self.0.as_slice() {
            [status @ (0 | 1), data @ ..] => {
                Ok(json!({"bytes": STANDARD.encode(data), "truncated": *status == 1}))
            }
            [2, error @ ..] if error.len() <= 1024 => anyhow::bail!(
                "{}",
                crate::notifications::clean(&String::from_utf8_lossy(error), 256)
            ),
            _ => anyhow::bail!("invalid source reply"),
        }
    }
}

pub(super) fn handle(
    req: Request,
    pid: u32,
    tx: &Sender<Dispatch>,
    mut socket: UnixStream,
) -> Result<()> {
    let result = (|| {
        let component = req
            .numeric_id("pane")
            .map_err(|e| anyhow::anyhow!(e.message))?;
        let source = req.params["source"]
            .as_str()
            .context("missing source")?
            .to_owned();
        let query = serde_json::from_value(req.params["query"].clone())?;
        let read = Read {
            token: crate::session::remote::Launch::next_token(),
            query,
        };
        ensure!(
            serde_json::to_vec(&read)?.len() <= 4096,
            "source query too large"
        );
        let streaming = read.query.streaming();
        let token = read.token;
        let (answer, rx) = mpsc::sync_channel(if streaming { transfer::WINDOW + 2 } else { 1 });
        let timeout = Duration::from_secs(if streaming { 75 } else { 14 });
        tx.send(Dispatch::Source(Lookup {
            component,
            pid,
            source,
            read,
            deadline: Instant::now() + timeout,
            answer,
        }))
        .map_err(|_| anyhow::anyhow!("workspace unavailable"))?;
        let route = rx
            .recv_timeout(timeout)
            .context("source disconnected or timed out")??;
        if streaming {
            super::write_response(
                &mut socket,
                &Response::success(req.id.clone(), json!({"stream":true})),
            )?;
            if let Err(e) = transfer::forward(&mut socket, route, rx, token) {
                transfer::write_frame(&mut socket, &error_bytes(&e))?;
            }
            return Ok(None);
        }
        let reply = match route {
            Route::Started(_) => anyhow::bail!("unexpected stream"),
            Route::Local(Approved { dir, query, .. }) => {
                let (send, receive) = mpsc::sync_channel(1);
                queue::schedule(dir, query, move |result| {
                    let _ = send.try_send(result);
                })?;
                receive.recv_timeout(timeout)??
            }
            Route::Remote(reply) => reply,
        };
        reply.json().map(Some)
    })();
    let response = match result {
        Ok(Some(value)) => Response::success(req.id, value),
        Ok(None) => return Ok(()),
        Err(e) => Response::error(req.id, -32000, e.to_string()),
    };
    super::write_response(&mut socket, &response)
}

/// Called by the peer reader. Resolve permissions on the event loop, then
/// move filesystem work off both the event loop and the input path.
pub(super) fn serve(
    id: u64,
    packet: Packet,
    tx: &Sender<Dispatch>,
    samples: &SyncSender<Sample>,
    flows: &mut Flows,
) -> Result<()> {
    let Read { token, query } = serde_json::from_slice(&packet.bytes)?;
    let result = (|| -> Result<()> {
        let (reply, rx) = mpsc::sync_channel(1);
        stream::dispatch(tx, id, stream::Message::Source(packet.pane, query, reply))?;
        let approved = rx.try_recv().context("source operations unavailable")??;
        if approved.query.streaming() {
            return flows.start(token, approved, samples.clone());
        }
        let Approved { dir, query, .. } = approved;
        let samples = samples.clone();
        queue::schedule(dir, query, move |result| {
            let _ = samples.send(answer(token, result));
        })
    })();
    if let Err(e) = result {
        samples
            .send(answer(token, Err(e)))
            .map_err(|_| anyhow::anyhow!("peer disconnected"))?;
    }
    Ok(())
}

fn error_bytes(e: &anyhow::Error) -> Vec<u8> {
    let mut bytes = vec![2];
    bytes.extend(e.to_string().bytes().take(1024));
    bytes
}

fn answer(token: u64, result: Result<Reply>) -> Sample {
    let bytes = match result {
        Ok(reply) => reply.0,
        Err(e) => error_bytes(&e),
    };
    Sample::Source(Packet::new(Kind::SourceReply, token, bytes))
}
