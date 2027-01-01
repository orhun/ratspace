//! Version 2 uses JSON lines for input and length-prefixed binary updates for display.
//! A reset starts with blank cells. Other updates depend on the previous update in order.
#[cfg(feature = "sdk")]
use crossterm::event::Event;
use ratatui_core::{
    buffer::{Buffer, Cell},
    layout::Rect,
    style::{Color, Modifier},
};
#[cfg(feature = "sdk")]
use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind, Read, Write};

pub const VERSION: &str = "2";
pub const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
/// Largest grid accepted by a component during a resize.
pub const MAX_CELLS: u32 = 262_144;
pub const MAX_CONFIG: usize = 16 * 1024;
const MAX_COMPACT: usize = 160;

/// Keep component labels short, including those received from a remote host.
pub fn compact_line(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(MAX_COMPACT));
    if text.contains(char::is_control) {
        text = text.replace(char::is_control, " ");
    }
    text.truncate(text.trim_end().len());
    text
}

const MAX_FRAME: usize = 8 * 1024 * 1024;

#[cfg(feature = "sdk")]
#[derive(Serialize, Deserialize)]
pub enum Request {
    Restore(serde_json::Value),
    Input(Event),
    Tick,
    Updates(Vec<crate::ports::Update>),
}

pub(super) fn area(width: u16, height: u16) -> io::Result<Rect> {
    if width == 0 || height == 0 || u32::from(width) * u32::from(height) > MAX_CELLS {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Rect::new(0, 0, width, height))
}

// Stable tags independent of the Rust enum layout. Indexed and RGB carry extra bytes.
const COLORS: [Color; 17] = {
    use Color::*;
    [
        Reset,
        Black,
        Red,
        Green,
        Yellow,
        Blue,
        Magenta,
        Cyan,
        Gray,
        DarkGray,
        LightRed,
        LightGreen,
        LightYellow,
        LightBlue,
        LightMagenta,
        LightCyan,
        White,
    ]
};

fn write_color(out: &mut Vec<u8>, color: Color) {
    match color {
        Color::Indexed(i) => out.extend([17, i]),
        Color::Rgb(r, g, b) => out.extend([18, r, g, b]),
        c => out.push(COLORS.iter().position(|v| *v == c).unwrap() as u8),
    }
}

fn take<const N: usize>(input: &mut &[u8]) -> io::Result<[u8; N]> {
    let (bytes, rest) = input.split_first_chunk().ok_or(ErrorKind::InvalidData)?;
    *input = rest;
    Ok(*bytes)
}

fn read_color(data: &mut &[u8]) -> io::Result<Color> {
    match take::<1>(data)?[0] {
        17 => Ok(Color::Indexed(take::<1>(data)?[0])),
        18 => Ok(Color::from(take::<3>(data)?)),
        n => COLORS
            .get(n as usize)
            .copied()
            .ok_or(ErrorKind::InvalidData.into()),
    }
}

/// Reuse both the encoded packet and the last rendered buffer between draws.
/// A bounded, premultiplied RGBA image placed inside a component's own grid.
/// The image is independent of text deltas. Only changes cross the pipe.
#[derive(Clone)]
pub struct Image {
    pub area: Rect,
    pub width: u16,
    pub height: u16,
    pub pixels: std::sync::Arc<[u8]>,
}

thread_local! {
    static IMAGE: std::cell::RefCell<Option<Image>>=const{std::cell::RefCell::new(None)};
}

/// Call once per render to show an image. Omitting it clears the previous image.
pub fn draw_image(image: Image) {
    IMAGE.with(|slot| slot.replace(Some(image)));
}

impl Image {
    fn valid(&self, grid: Rect) -> bool {
        !self.area.is_empty()
            && self.area.intersection(grid) == self.area
            && self.width > 0
            && self.height > 0
            && self.pixels.len() <= 6 * 1024 * 1024
            && self.pixels.len() as u64 == u64::from(self.width) * u64::from(self.height) * 4
    }
}

#[derive(Default)]
#[doc(hidden)]
pub struct Encoder {
    config: serde_json::Value,
    config_changed: bool,
    compact: String,
    compact_changed: bool,
    previous: Buffer,
    image: Option<Image>,
    bytes: Vec<u8>,
}

impl Encoder {
    #[cfg(any(feature = "sdk", test))]
    pub(super) fn set_compact(&mut self, value: Option<String>) {
        let text = compact_line(value.unwrap_or_default());
        if self.compact != text {
            self.compact = text;
            self.compact_changed = true;
        }
    }

    pub fn set_config(&mut self, config: serde_json::Value) {
        if self.config != config {
            self.config = config;
            self.config_changed = true;
        }
    }

    pub fn send(&mut self, out: &mut impl Write, next: &mut Buffer) -> io::Result<()> {
        self.send_frame(out, next, false)
    }

    /// The caller must guarantee the viewer has the preceding picture for this pane.
    pub fn send_frame(
        &mut self,
        out: &mut impl Write,
        next: &mut Buffer,
        patches: bool,
    ) -> io::Result<()> {
        let Rect { width, height, .. } = next.area;
        area(width, height)?;
        let reset = self.previous.area != next.area;
        let old = &self.previous.content;
        let changed = |i: usize| {
            let prev = if reset { &Cell::EMPTY } else { &old[i] };
            &next.content[i] != prev
        };
        let packet = &mut self.bytes;
        packet.clear();
        packet.extend(width.to_le_bytes());
        packet.extend(height.to_le_bytes());
        let image = IMAGE.with(|slot| slot.take());
        let changed_image = match (&self.image, &image) {
            (None, None) => false,
            (Some(a), Some(b)) => {
                reset
                    || a.area != b.area
                    || a.width != b.width
                    || a.height != b.height
                    || !std::sync::Arc::ptr_eq(&a.pixels, &b.pixels)
            }
            _ => true,
        };
        // Bit 0 resets cells, bit 1 replaces the image, bit 2 clears it.
        let flag = match (&image, changed_image) {
            (_, false) => 0,
            (None, true) => 4,
            _ => 2,
        };
        packet.push(u8::from(reset) | flag);
        // Bit 3 carries a settings delta, even when the cells didn't change.
        if std::mem::take(&mut self.config_changed) {
            let bytes = serde_json::to_vec(&self.config)?;
            if bytes.len() > MAX_CONFIG {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "component settings exceed 16 KiB",
                ));
            }
            packet[4] |= 8;
            packet.extend((bytes.len() as u16).to_le_bytes());
            packet.extend(bytes);
        }
        // Bit 4 is negotiated through RATSPACE_COMPONENT_SPACEBAR. An empty
        // string clears a previously published summary.
        if std::mem::take(&mut self.compact_changed) {
            packet[4] |= 16;
            packet.push(self.compact.len() as u8);
            packet.extend_from_slice(self.compact.as_bytes());
        }
        if flag == 2
            && let Some(im) = &image
        {
            if !im.valid(next.area) {
                return Err(ErrorKind::InvalidInput.into());
            }
            for n in [
                im.area.x,
                im.area.y,
                im.area.width,
                im.area.height,
                im.width,
                im.height,
            ] {
                packet.extend(n.to_le_bytes());
            }
            // Compare whole scanlines with memcmp. Motion near either edge
            // falls back to the existing full frame without building a diff.
            if patches
                && !reset
                && let Some(old) = self.image.as_ref()
                && old.width == im.width
                && old.height == im.height
                && let Some((start, end)) = changed_rows(old, im)
            {
                packet[4] |= 32;
                packet.extend((start as u32).to_le_bytes());
                packet.extend(((end - start) as u32).to_le_bytes());
                packet.extend_from_slice(&im.pixels[start..end]);
            } else {
                packet.extend_from_slice(&im.pixels);
            }
        }
        self.image = image;
        let mut i = 0;
        while i < next.content.len() {
            if !changed(i) {
                i += 1;
                continue;
            }
            let start = i;
            let first = &next.content[i];
            packet.extend((start as u32).to_le_bytes());
            let count = packet.len();
            packet.extend([0; 4]);
            write_color(packet, first.fg);
            write_color(packet, first.bg);
            write_color(packet, first.underline_color);
            packet.extend(first.modifier.bits().to_le_bytes());
            // Keep cell boundaries, including trailing cells of wide graphemes.
            loop {
                let cell = &next.content[i];
                if cell.symbol() != " " {
                    let bytes = cell.symbol().as_bytes();
                    if bytes.contains(&0) || bytes.len() > MAX_FRAME.saturating_sub(packet.len()) {
                        return Err(ErrorKind::InvalidData.into());
                    }
                    packet.extend_from_slice(bytes);
                }
                packet.push(0);
                i += 1;
                if i == next.content.len()
                    || !changed(i)
                    || next.content[i].style() != first.style()
                {
                    break;
                }
            }
            packet[count..count + 4].copy_from_slice(&((i - start) as u32).to_le_bytes());
        }
        if !reset && !changed_image && packet.len() == 5 {
            return Ok(());
        }
        if packet.len() > MAX_FRAME {
            return Err(ErrorKind::InvalidData.into());
        }
        out.write_all(&(packet.len() as u32).to_le_bytes())?;
        out.write_all(packet)?;
        out.flush()?;
        std::mem::swap(&mut self.previous, next);
        Ok(())
    }
}

/// Decoded off the compositor thread. A delta only allocates cells it changes.
pub struct Update {
    pub compact: Option<String>,
    pub config: Option<serde_json::Value>,
    pub image: Option<Option<Image>>,
    area: Rect,
    full: Option<Buffer>,
    cells: Vec<(usize, Cell)>,
}

impl Update {
    pub fn size(&self) -> (u16, u16) {
        (self.area.width, self.area.height)
    }

    pub fn apply(self, target: &mut Option<Buffer>) -> io::Result<()> {
        if let Some(full) = self.full {
            *target = Some(full);
            return Ok(());
        }
        let buffer = target
            .as_mut()
            .filter(|b| b.area == self.area)
            .ok_or(ErrorKind::InvalidData)?;
        for (index, cell) in self.cells {
            buffer.content[index] = cell;
        }
        Ok(())
    }
}

pub fn read_frame(reader: &mut impl Read, scratch: &mut Vec<u8>) -> io::Result<Update> {
    read_picture(reader, scratch, None)
}

fn changed_rows(old: &Image, new: &Image) -> Option<(usize, usize)> {
    let pitch = usize::from(new.width) * 4;
    let mut rows = old
        .pixels
        .chunks_exact(pitch)
        .zip(new.pixels.chunks_exact(pitch));
    let Some(top) = rows.position(|(a, b)| a != b) else {
        return Some((0, 0));
    };
    let bottom = rows
        .rposition(|(a, b)| a != b)
        .map_or(top + 1, |i| top + i + 2);
    ((bottom - top) * pitch + 8 < new.pixels.len()).then_some((top * pitch, bottom * pitch))
}

/// Apply a negotiated picture patch to the last frame on the same connection.
pub fn read_picture(
    reader: &mut impl Read,
    scratch: &mut Vec<u8>,
    base: Option<&Image>,
) -> io::Result<Update> {
    let mut prefix = [0; 4];
    reader.read_exact(&mut prefix)?;
    let len = u32::from_le_bytes(prefix) as usize;
    if len > MAX_FRAME {
        return Err(ErrorKind::InvalidData.into());
    }
    scratch.resize(len, 0);
    reader.read_exact(scratch)?;
    let mut data = scratch.as_slice();
    let area = area(
        u16::from_le_bytes(take(&mut data)?),
        u16::from_le_bytes(take(&mut data)?),
    )?;
    // Build complete frames here so resize allocation stays off the compositor thread.
    let [flags] = take::<1>(&mut data)?;
    let config = if flags & 8 != 0 {
        let len = usize::from(u16::from_le_bytes(take(&mut data)?));
        if len > MAX_CONFIG {
            return Err(ErrorKind::InvalidData.into());
        }
        Some(serde_json::from_slice(
            data.split_off(..len).ok_or(ErrorKind::InvalidData)?,
        )?)
    } else {
        None
    };
    let compact = if flags & 16 != 0 {
        let [len] = take::<1>(&mut data)?;
        let bytes = data
            .split_off(..usize::from(len))
            .ok_or(ErrorKind::InvalidData)?;
        let text = std::str::from_utf8(bytes).map_err(|_| ErrorKind::InvalidData)?;
        if text.len() > MAX_COMPACT || text.contains(char::is_control) {
            return Err(ErrorKind::InvalidData.into());
        }
        Some(text.to_owned())
    } else {
        None
    };
    let image = match flags & !25 {
        0 => None,
        4 => Some(None),
        2 | 34 => {
            let mut field = || take::<2>(&mut data).map(u16::from_le_bytes);
            let rect = Rect::new(field()?, field()?, field()?, field()?);
            let (width, height) = (field()?, field()?);
            let len = u64::from(width) * u64::from(height) * 4;
            if len > 6 * 1024 * 1024 {
                return Err(ErrorKind::InvalidData.into());
            }
            let pixels = if flags & 32 != 0 {
                let base = base
                    .filter(|im| {
                        im.width == width
                            && im.height == height
                            && im.pixels.len() == len as usize
                            && flags & 1 == 0
                    })
                    .ok_or(ErrorKind::InvalidData)?;
                let start = u32::from_le_bytes(take(&mut data)?) as usize;
                let count = u32::from_le_bytes(take(&mut data)?) as usize;
                let end = start
                    .checked_add(count)
                    .filter(|end| *end <= len as usize)
                    .ok_or(ErrorKind::InvalidData)?;
                let patch = data.split_off(..count).ok_or(ErrorKind::InvalidData)?;
                let mut pixels = base.pixels.clone();
                if count > 0 {
                    std::sync::Arc::make_mut(&mut pixels)[start..end].copy_from_slice(patch);
                }
                pixels
            } else {
                data.split_off(..len as usize)
                    .ok_or(ErrorKind::InvalidData)?
                    .into()
            };
            let im = Image {
                area: rect,
                width,
                height,
                pixels,
            };
            if !im.valid(area) {
                return Err(ErrorKind::InvalidData.into());
            }
            Some(Some(im))
        }
        _ => return Err(ErrorKind::InvalidData.into()),
    };
    let mut full = (flags & 1 != 0).then(|| Buffer::empty(area));
    let mut cells = Vec::new();
    let mut end = 0;
    while !data.is_empty() {
        let start = u32::from_le_bytes(take(&mut data)?);
        let count = u32::from_le_bytes(take(&mut data)?);
        if start < end || start >= area.area() || count == 0 || count > area.area() - start {
            return Err(ErrorKind::InvalidData.into());
        }
        end = start + count;
        let mut base = Cell::EMPTY;
        base.fg = read_color(&mut data)?;
        base.bg = read_color(&mut data)?;
        base.underline_color = read_color(&mut data)?;
        base.modifier = Modifier::from_bits(u16::from_le_bytes(take(&mut data)?))
            .ok_or(ErrorKind::InvalidData)?;
        for i in start..end {
            let n = data
                .iter()
                .position(|b| *b == 0)
                .ok_or(ErrorKind::InvalidData)?;
            let mut cell = base.clone();
            if n > 0 {
                let symbol = std::str::from_utf8(&data[..n]).map_err(|_| ErrorKind::InvalidData)?;
                if symbol.chars().any(char::is_control) {
                    return Err(ErrorKind::InvalidData.into());
                }
                cell.set_symbol(symbol);
            }
            data = &data[n + 1..];
            if let Some(buffer) = full.as_mut() {
                buffer.content[i as usize] = cell;
            } else {
                cells.push((i as usize, cell));
            }
        }
    }
    Ok(Update {
        compact,
        config,
        area,
        full,
        cells,
        image,
    })
}

#[cfg(test)]
mod tests;
