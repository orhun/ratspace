//! Encode the local tour stream off the display thread. Timestamp gaps
//! represent unchanged or dropped frames, so slow encoders preserve timing.
use crate::api::server::recording::{END, FPS, HOLD};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub(in crate::api::cli) fn save(
    socket: UnixStream,
    file: &Path,
    params: &Value,
    json_output: bool,
) -> Result<()> {
    let path = std::path::absolute(file)?;
    ensure!(!path.try_exists()?, "{} already exists", file.display());
    let tmp = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile_in(path.parent().context("missing output directory")?)?;
    ensure!(
        Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .status()
            .context("install FFmpeg to record tours")?
            .success(),
        "FFmpeg unavailable"
    );
    let (meta, mut stream) = ratspace_component::workspace::request(socket, "tour.record", params)?;
    stream
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(10)))?;
    let (w, h): (i32, i32) = serde_json::from_value(meta["size"].clone())?;
    crate::output::shared::check_size(w, h)?;
    ensure!(meta["fps"] == FPS, "unsupported tour frame rate");
    let mut ffmpeg = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            &format!("{w}x{h}"),
            "-framerate",
            &FPS.to_string(),
            "-i",
            "pipe:0",
            "-an",
        ])
        .args([
            "-filter_threads",
            "1",
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
            "-c:v",
            "libx264",
            "-threads",
            "2",
            "-preset",
            "veryfast",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(tmp.path())
        .stdin(Stdio::piped())
        .spawn()?;
    let result = encode(
        &mut stream,
        ffmpeg.stdin.take().unwrap(),
        (w * h * 4) as usize,
    );
    drop(stream);
    let status = ffmpeg.wait()?;
    ensure!(status.success(), "FFmpeg failed to encode the tour");
    let frames = result?;
    tmp.persist_noclobber(&path)?;
    if json_output {
        println!("{}", json!({"path":path,"frames":frames,"fps":FPS}));
    } else {
        println!("Saved {}", file.display());
    }
    Ok(())
}

fn encode(mut stream: impl Read, mut out: impl Write, len: usize) -> Result<u64> {
    let mut pixels = vec![0; len];
    let mut written = 0;
    let mut have_frame = false;
    loop {
        let mut bytes = [0; 8];
        stream
            .read_exact(&mut bytes)
            .context("tour recording interrupted")?;
        let header = u64::from_le_bytes(bytes);
        let index = header & !(END | HOLD);
        ensure!(
            index >= written && index - written <= FPS * 60,
            "invalid tour frame timestamp"
        );
        if have_frame {
            for _ in written..index {
                out.write_all(&pixels)?;
            }
            written = index;
        } else {
            ensure!(
                header & (END | HOLD) == 0,
                "no frames received from the viewer"
            );
        }
        if header & END != 0 {
            return Ok(written);
        }
        if header & HOLD == 0 {
            stream.read_exact(&mut pixels)?;
            have_frame = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_keeps_still_frames_and_dropped_frame_timing() {
        let mut data = vec![];
        for (index, pixels) in [
            (0, Some(12)),
            (2 | HOLD, None),
            (3, Some(14)),
            (5 | END, None),
        ] {
            data.extend(index.to_le_bytes());
            data.extend(pixels);
        }
        let mut out = vec![];
        assert_eq!(encode(&data[..], &mut out, 1).unwrap(), 5);
        assert_eq!(out, [12, 12, 12, 14, 14]);
        assert!(encode(&data[..data.len() - 1], Vec::new(), 1).is_err());
    }
}
