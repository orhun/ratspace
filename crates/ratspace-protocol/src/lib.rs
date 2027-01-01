//! Reliable, ordered session streams. Local DMA-BUF viewers use their own socket.
//! All numbers are little endian. Channel zero carries session control. Other
//! channels identify panes within one live host generation.
use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind, Read, Write};

pub mod flow;
pub mod model;
pub mod terminal;

pub const VERSION: u16 = 1;
pub const CELLS: u32 = 1;
pub const GRAPHICS: u32 = 2;
pub const INPUT: u32 = 4;
pub const PORTS: u32 = 8;
pub const COMPONENTS: u32 = 16;
/// An attached viewer can open a numbered tab without an active pane.
pub const NUMBERED_TABS: u32 = 32;
/// Web link targets and on-demand terminal history for native viewers.
pub const TERMINAL: u32 = 64;
/// Open a remote shell and reply with the exact ID after publishing its workspace.
pub const SPAWN: u32 = 128;
/// Bounded source-pane file and Git reads, subject to host policy.
pub const SOURCE_READS: u32 = 256;
/// Extended directory reads, streaming operations and per-request credits.
pub const SOURCE_STREAMS: u32 = 512;
/// Negotiated exclusively on short-lived, authenticated file sockets.
pub const FILE_STREAM: u32 = 2048;
pub const LATENCY: u32 = 1024;
/// The host understands the home-directory option on a shell spawn.
pub const SPAWN_HOME: u32 = 4096;
/// Open a shell at the host Explorer's current selection.
pub const SPAWN_EXPLORER: u32 = 8192;
pub const PICTURE_PATCHES: u32 = 16384;
pub const SPAWN_PROGRAM: u32 = 32768;
pub const CAPABILITIES: u32 = CELLS
    | PICTURE_PATCHES
    | GRAPHICS
    | INPUT
    | PORTS
    | COMPONENTS
    | NUMBERED_TABS
    | TERMINAL
    | SPAWN
    | SPAWN_PROGRAM
    | SPAWN_HOME
    | SPAWN_EXPLORER
    | SOURCE_READS
    | SOURCE_STREAMS
    | LATENCY;
pub const MAX_FRAME: usize = 8 * 1024 * 1024 + 4;
pub const MAX_SOURCE: usize = 512 * 1024;
pub const MAX_CONTROL: usize = 1024 * 1024;
const MAGIC: &[u8; 4] = b"RSPC";

/// Exchange before any application frames. Unknown optional capabilities are ignored.
pub fn hello(out: &mut impl Write, caps: u32) -> io::Result<()> {
    out.write_all(MAGIC)?;
    out.write_all(&VERSION.to_le_bytes())?;
    out.write_all(&caps.to_le_bytes())?;
    out.flush()
}

pub fn negotiate(input: &mut impl Read, caps: u32) -> io::Result<u32> {
    let mut buf = [0; 10];
    input.read_exact(&mut buf)?;
    if &buf[..4] != MAGIC || buf[4..6] != VERSION.to_le_bytes() {
        return Err(io::Error::other("incompatible Ratspace session protocol"));
    }
    let common = u32::from_le_bytes(buf[6..].try_into().unwrap()) & caps;
    if common & CELLS == 0 {
        return Err(io::Error::other("peer does not support cell updates"));
    }
    Ok(common)
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Workspace = 1,
    Grid = 2,
    Input = 3,
    Subscribe = 4,
    Ack = 5,
    Close = 6,
    Notice = 7,
    Port = 8,
    Clipboard = 9,
    Action = 10,
    Stats = 11,
    Component = 12,
    Terminal = 13,
    Source = 14,
    SourceReply = 15,
    SourceCredit = 16,
    Ping = 17,
    File = 18,
    Picture = 19,
}

impl Kind {
    fn parse(n: u8) -> io::Result<Self> {
        use Kind::*;
        Ok(match n {
            1 => Workspace,
            2 => Grid,
            3 => Input,
            4 => Subscribe,
            5 => Ack,
            6 => Close,
            7 => Notice,
            8 => Port,
            9 => Clipboard,
            10 => Action,
            11 => Stats,
            12 => Component,
            13 => Terminal,
            14 => Source,
            15 => SourceReply,
            16 => SourceCredit,
            17 => Ping,
            18 => File,
            19 => Picture,
            _ => return Err(ErrorKind::InvalidData.into()),
        })
    }

    /// Maximum uncompressed payload accepted by the wire codec.
    pub fn limit(self) -> usize {
        match self {
            Self::Picture | Self::Grid | Self::Terminal => MAX_FRAME,
            Self::Ping | Self::Ack | Self::Close => 0,
            Self::Subscribe | Self::Component | Self::Source => 4096,
            Self::File => 128 * 1024,
            Self::SourceCredit => 1,
            Self::SourceReply => MAX_SOURCE + 1,
            _ => MAX_CONTROL,
        }
    }
}

#[derive(Debug)]
pub struct Packet {
    pub kind: Kind,
    pub pane: u64,
    pub bytes: Vec<u8>,
}

impl Packet {
    pub fn new(kind: Kind, pane: u64, bytes: Vec<u8>) -> Self {
        Self { kind, pane, bytes }
    }

    pub fn read(input: &mut impl Read) -> io::Result<Self> {
        let mut h = [0; 17];
        input.read_exact(&mut h)?;
        let kind = Kind::parse(h[0])?;
        let pane = u64::from_le_bytes(h[1..9].try_into().unwrap());
        let n = u32::from_le_bytes(h[9..13].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(h[13..17].try_into().unwrap()) as usize;
        if n > size || size > kind.limit() || (n == 0 && size != 0) {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; n];
        input.read_exact(&mut bytes)?;
        if n < size {
            bytes =
                lz4_flex::block::decompress(&bytes, size).map_err(|_| ErrorKind::InvalidData)?;
            if bytes.len() != size {
                return Err(ErrorKind::InvalidData.into());
            }
        }
        Ok(Self { kind, pane, bytes })
    }

    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let size = self.bytes.len();
        if size > self.kind.limit() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let compressed;
        let mut data = &self.bytes;
        if size >= 512 && worth_compressing(self.kind, data) {
            compressed = lz4_flex::block::compress(data);
            if compressed.len() < size {
                data = &compressed;
            }
        }
        let mut h = [0; 17];
        h[0] = self.kind as u8;
        h[1..9].copy_from_slice(&self.pane.to_le_bytes());
        h[9..13].copy_from_slice(&(data.len() as u32).to_le_bytes());
        h[13..17].copy_from_slice(&(size as u32).to_le_bytes());
        out.write_all(&h)?;
        out.write_all(data)?;
        out.flush()
    }
}

// Bulk reads often carry PNGs or archives. Sample three windows before
// allocating a second full block. Keep compressing mixed and small frames.
fn worth_compressing(kind: Kind, data: &[u8]) -> bool {
    if !matches!(kind, Kind::SourceReply | Kind::File) || data.len() < 128 * 1024 {
        return true;
    }
    const N: usize = 1024;
    let mut scratch = [0; lz4_flex::block::get_maximum_output_size(N)];
    [0, data.len() / 2, data.len() - N]
        .into_iter()
        .any(|offset| {
            lz4_flex::block::compress_into(&data[offset..offset + N], &mut scratch)
                .is_ok_and(|size| size < N)
        })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Subscription {
    /// An empty list means no visible panes.
    pub panes: Vec<u64>,
    pub max_width: u16,
    pub max_height: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiate_version_and_intersection() {
        let mut buf = vec![];
        hello(&mut buf, CELLS | INPUT).unwrap();
        assert_eq!(negotiate(&mut &buf[..], CELLS | GRAPHICS).unwrap(), CELLS);
        buf[4] += 1;
        assert!(negotiate(&mut &buf[..], CAPABILITIES).is_err());
    }

    #[test]
    fn compressed_and_plain_frames_share_a_stream() {
        let mut buf = vec![];
        for n in [8, 40000] {
            Packet::new(Kind::Grid, 7, vec![42; n])
                .write(&mut buf)
                .unwrap();
        }
        assert!(buf.len() < 512);
        let mut input = &buf[..];
        for n in [8, 40000] {
            let p = Packet::read(&mut input).unwrap();
            assert_eq!(p.pane, 7);
            assert_eq!(p.bytes, vec![42; n]);
        }
        assert!(input.is_empty());
    }

    #[test]
    fn source_reply_has_room_for_the_result_code() {
        let mut buf = vec![];
        Packet::new(Kind::SourceReply, 11, vec![1; MAX_SOURCE + 1])
            .write(&mut buf)
            .unwrap();
        let reply = Packet::read(&mut &buf[..]).unwrap();
        assert_eq!(reply.pane, 11);
        assert_eq!(reply.bytes.len(), MAX_SOURCE + 1);
        assert!(
            Packet::new(Kind::SourceReply, 11, vec![1; MAX_SOURCE + 2])
                .write(&mut buf)
                .is_err()
        );
    }

    #[test]
    fn reject_huge_and_truncated_frames() {
        let mut buf = vec![];
        Packet::new(Kind::Grid, 2, vec![0; 64])
            .write(&mut buf)
            .unwrap();
        assert!(Packet::read(&mut &buf[..50]).is_err());
        buf[13..17].fill(255);
        assert!(Packet::read(&mut &buf[..]).is_err());
    }
}
