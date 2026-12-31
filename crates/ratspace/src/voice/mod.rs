//! Local, on-demand audio shared by quick dictation and the Voice component.
mod backend;
mod device;
pub(crate) use device::Device;
mod preview;
mod process;
mod setup;
mod stream;

pub(crate) use backend::Backend;
pub(crate) use setup::Setup;

use anyhow::{Context, Result, ensure};
use process::{Filter, Process};
use serde::Deserialize;
use std::{
    process::Stdio,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};

const RATE: u32 = 16_000;
const SECOND: usize = RATE as usize * 2;
const LIMIT: usize = SECOND * 90;
const STEP: Duration = Duration::from_millis(20);

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub backend: Backend,
    pub vosk_python: String,
    pub vosk_model: String,
    pub recorder: Vec<String>,
    #[serde(default)]
    pub device: String,
    pub provider: Vec<String>,
    pub model: String,
    pub languages: Vec<String>,
    pub partials: bool,
    pub history: usize,
    pub reader: Vec<String>,
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.device.len() <= 512 && !self.device.contains(char::is_control),
            "Invalid voice.device name"
        );
        for (key, argv) in [
            ("recorder", self.recorder.as_slice()),
            ("provider", &self.provider),
            ("reader", &self.reader),
            ("vosk_python", std::slice::from_ref(&self.vosk_python)),
        ] {
            ensure!(
                argv.first().is_some_and(|s| !s.trim().is_empty())
                    && !argv.iter().any(|s| s.contains('\0')),
                "voice.{key} needs a program and optional arguments"
            );
        }
        ensure!(
            !self.languages.is_empty()
                && self.languages.iter().all(|l| !l.is_empty()
                    && l.len() <= 32
                    && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')),
            "voice.languages must contain language codes"
        );
        ensure!(
            self.history <= 100,
            "voice.history must be between 0 and 100"
        );
        Ok(())
    }
}

pub(crate) enum Update {
    Level(u8),
    Progress(String),
    Partial(String),
    Transcribing,
    Finished(Result<String>),
}

pub(crate) struct Task(Sender<()>, std::thread::JoinHandle<()>);

impl Task {
    /// Dropping the handle cancels the recording and any in-flight recognition.
    pub fn record(
        settings: Settings,
        language: String,
        send: impl Fn(Update) + Send + 'static,
    ) -> Result<Self> {
        Self::spawn(move |rx| {
            let result = record(&settings, &language, &rx, &send);
            send(Update::Finished(result));
        })
    }

    pub fn speak(
        command: Vec<String>,
        text: String,
        send: impl Fn(Update) + Send + 'static,
    ) -> Result<Self> {
        Self::play(command, text.into_bytes(), move |result| {
            send(Update::Finished(result))
        })
    }

    pub fn play(
        command: Vec<String>,
        input: Vec<u8>,
        done: impl Fn(Result<String>) + Send + 'static,
    ) -> Result<Self> {
        Self::spawn(move |rx| {
            let result = Filter::new(&command, input, false).and_then(|job| finish(job, &rx));
            done(result);
        })
    }

    fn spawn(work: impl FnOnce(Receiver<()>) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("voice".into())
            .spawn(move || work(rx))?;
        Ok(Self(tx, worker))
    }

    pub fn finished(&self) -> bool {
        self.1.is_finished()
    }

    pub fn stop(&self) {
        let _ = self.0.send(());
    }
}

fn finish(mut filter: Filter, rx: &Receiver<()>) -> Result<String> {
    loop {
        if let Some(text) = filter.poll()? {
            return Ok(clean(&text));
        }
        if !matches!(rx.recv_timeout(STEP), Err(RecvTimeoutError::Timeout)) {
            anyhow::bail!("Cancelled");
        }
    }
}

/// Dictation should never inject a control sequence or submit a shell command.
pub(crate) fn clean(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    clean_into(text, &mut result);
    result
}

fn clean_into(text: &str, result: &mut String) {
    result.clear();
    let mut space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = !result.is_empty();
        } else if !ch.is_control() {
            if space {
                result.push(' ');
                space = false;
            }
            result.push(ch);
        }
    }
}

fn record(
    settings: &Settings,
    language: &str,
    rx: &Receiver<()>,
    send: &impl Fn(Update),
) -> Result<String> {
    let provider = settings.provider_command(language)?;
    let _mic = if let Some(dir) = dirs::runtime_dir() {
        let lock = std::fs::File::options()
            .create(true)
            .append(true)
            .open(dir.join("ratspace-voice.lock"))?;
        lock.try_lock()
            .context("Already recording in another pane")?;
        Some(lock)
    } else {
        None
    };
    let mut stream = (settings.backend == Backend::Vosk)
        .then(|| stream::Stream::new(&provider))
        .transpose()?;
    let mut recorder = Process::spawn(&settings.recorder_command(), Stdio::null(), true)?;
    let start = Instant::now();
    let mut next_level = start + Duration::from_millis(80);
    let mut peak = 0u16;
    let mut last_speech = 0;
    let mut pcm = Vec::with_capacity(SECOND * 4);
    let preview_provider = preview::command(&provider);
    let mut preview = preview::Preview::new();
    let mut chunk = [0; 8192];
    let mut stopping = false;
    loop {
        while let Some(n) = recorder.read(&mut chunk)? {
            ensure!(
                n != 0,
                "Microphone closed. Check PipeWire and voice.recorder"
            );
            let begin = pcm.len() & !1;
            pcm.extend_from_slice(&chunk[..n]);
            let mut chunk_peak = 0;
            for &pair in pcm[begin..].as_chunks::<2>().0 {
                chunk_peak = chunk_peak.max(i16::from_le_bytes(pair).unsigned_abs());
            }
            peak = peak.max(chunk_peak);
            if chunk_peak > 64 {
                last_speech = pcm.len() & !1;
            }
            if pcm.len() >= LIMIT {
                pcm.truncate(LIMIT);
                stopping = true;
                break;
            }
        }
        // Drain the samples captured during the final wait before closing the mic.
        if stopping {
            break;
        }
        let now = Instant::now();
        if now.duration_since(start) >= Duration::from_secs(90) {
            break;
        }
        ensure!(
            !pcm.is_empty() || now.duration_since(start) < Duration::from_secs(4),
            "No audio from microphone. Check PipeWire"
        );
        if now >= next_level {
            send(Update::Level(
                ((f32::from(peak) / 32768.).sqrt() * 12.).min(8.) as u8,
            ));
            peak = 0;
            next_level = now + Duration::from_millis(80);
        }
        if let Some(stream) = &mut stream {
            stream.preview(&pcm, settings.partials, send)?;
        } else if settings.partials {
            preview.pump(&preview_provider, &pcm, last_speech, send)?;
        }
        match rx.recv_timeout(STEP) {
            Ok(()) => stopping = true,
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("Cancelled"),
            Err(RecvTimeoutError::Timeout) => (),
        }
    }
    drop(recorder);
    drop(preview);
    ensure!(
        last_speech > 0 && pcm.len() >= SECOND / 5,
        "No speech detected"
    );
    send(Update::Transcribing);
    let text = if let Some(stream) = stream {
        stream.finish(&pcm, rx)?
    } else {
        finish(Filter::new(&provider, wav(&pcm), true)?, rx)?
    };
    ensure!(!text.is_empty(), "No speech detected");
    Ok(text)
}

fn wav(pcm: &[u8]) -> Vec<u8> {
    let size = (pcm.len() & !1) as u32;
    let mut bytes = Vec::with_capacity(size as usize + 44);
    bytes.extend(b"RIFF");
    bytes.extend((36 + size).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend(RATE.to_le_bytes());
    bytes.extend((RATE * 2).to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend(size.to_le_bytes());
    bytes.extend(&pcm[..size as usize]);
    bytes
}

#[derive(Default)]
pub(crate) struct Wave([u8; 32]);

impl Wave {
    pub fn push(&mut self, level: u8) {
        self.0.rotate_left(1);
        self.0[31] = level.min(8);
    }

    pub fn line(&self, width: usize) -> String {
        const BARS: &[char] = &['·', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        self.0[self.0.len().saturating_sub(width)..]
            .iter()
            .map(|&v| BARS[v as usize])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_matches_pipewire_and_discards_incomplete_samples() {
        let data = wav(&[7, 1, 11, 0, 9]);
        assert_eq!(&data[0..4], b"RIFF");
        assert_eq!(&data[4..8], &40_u32.to_le_bytes());
        assert_eq!(&data[24..28], &16_000_u32.to_le_bytes());
        assert_eq!(&data[40..], &[4, 0, 0, 0, 7, 1, 11, 0]);
    }

    #[test]
    fn transcripts_cannot_submit_or_send_control_keys() {
        assert_eq!(clean("  hello\r\nworld\t\x03!\x1b\0  "), "hello world !");
        assert_eq!(clean("ein\n 🐀  "), "ein 🐀");
        assert_eq!(clean("\x01  a\x1bb \x03  🐀\u{2003}c\r"), "ab 🐀 c");
    }

    #[test]
    fn filter_handles_large_audio_and_limits_text() {
        let (_tx, rx) = mpsc::channel();
        let mut job = Filter::new(&["wc".into(), "-c".into()], vec![0; LIMIT], true).unwrap();
        let text = loop {
            if let Some(t) = job.poll().unwrap() {
                break t;
            }
            std::thread::sleep(STEP);
        };
        assert_eq!(text.trim(), LIMIT.to_string());
        assert!(
            finish(
                Filter::new(&["cat".into()], vec![1; 17_000], true).unwrap(),
                &rx
            )
            .is_err()
        );
    }

    #[test]
    fn validate_and_expand_commands_without_shell_interpretation() {
        let mut settings = crate::config::Config::builtin().unwrap().voice;
        settings.provider = vec!["speech".into(), "--language={language}".into()];
        assert_eq!(
            settings.command("pt-BR").unwrap(),
            ["speech", "--language=pt-BR"]
        );
        settings.languages.clear();
        assert!(settings.validate().is_err());
        settings.languages.push("en".to_string());
        settings.provider.clear();
        assert!(settings.validate().is_err());
    }
}
