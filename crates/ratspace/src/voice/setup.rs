//! Model files only. No package manager, privilege escalation or shell scripts.
use super::{
    Backend, Filter, Process, Receiver, RecvTimeoutError, Settings, Task, Update,
    backend::available, finish,
};
use anyhow::{Context, Result, ensure};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::{path::Path, process::Stdio, time::Duration};

struct Model {
    name: &'static str,
    url: &'static str,
    bytes: u64,
    sha256: &'static str,
}

impl Backend {
    fn model(self) -> Model {
        match self {
            Self::Whisper => Model {
                name: "ggml-base.bin",
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin",
                bytes: 147_951_465,
                sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
            },
            Self::Vosk => Model {
                name: "vosk-model-small-en-us-0.15",
                url: "https://alphacephei.com/vosk/models/vosk-model-small-en-us-0.15.zip",
                bytes: 41_205_931,
                sha256: "30f26242c4eb449f948e42cb302dd7a686cb29a3423a8367f99ff41780942498",
            },
        }
    }
}

pub(crate) struct Setup {
    pub description: String,
    pub issues: Vec<String>,
    pub download: bool,
}

impl Settings {
    pub fn setup(&self) -> Result<Setup> {
        let model = self.backend.model();
        let path = self.model_path()?;
        let needs_model = self.backend == Backend::Vosk
            || self.provider.iter().any(|arg| arg.contains("{model}"));
        let mut missing = Vec::new();
        if !available(&self.recorder[0]) {
            missing.push(self.recorder[0].as_str());
        }
        match self.backend {
            Backend::Whisper if !available(&self.provider[0]) => missing.push(&self.provider[0]),
            Backend::Vosk if !self.has_vosk()? => missing.push("vosk (system-wide or in a venv)"),
            _ => {}
        }
        let download = needs_model
            && !path.try_exists()?
            && path.is_absolute()
            && path.file_name().is_some_and(|s| s == model.name);
        let mut issues = Vec::new();
        let description = if !needs_model {
            "Uses your configured command.".into()
        } else if download {
            for tool in ["curl", "sha256sum", "unzip"] {
                if tool == "unzip" && self.backend != Backend::Vosk {
                    continue;
                }
                if !available(tool) {
                    missing.push(tool);
                }
            }
            format!(
                "Download {} ({} MB) from {}?\n\nSave to {}",
                model.name,
                model.bytes.div_ceil(1_000_000),
                model.url.split('/').nth(2).unwrap(),
                path.display()
            )
        } else if self.command(&self.languages[0]).is_ok() {
            format!("Model ready\n{}", path.display())
        } else {
            issues.push(format!(
                "No usable {} model at {}. Check [voice] in ratspace.toml.",
                self.backend.label(),
                path.display()
            ));
            String::new()
        };
        if !missing.is_empty() {
            issues.insert(
                0,
                format!("Install {} and reopen Voice.", missing.join(", ")),
            );
        }
        Ok(Setup {
            issues,
            description,
            download,
        })
    }
}

impl Task {
    pub fn download(settings: Settings, send: impl Fn(Update) + Send + 'static) -> Result<Self> {
        Self::spawn(move |rx| {
            let result = download(&settings, &rx, &send);
            send(Update::Finished(result));
        })
    }
}

fn download(settings: &Settings, rx: &Receiver<()>, send: &impl Fn(Update)) -> Result<String> {
    ensure!(
        settings.setup()?.download,
        "Model already exists or uses a custom path"
    );
    let target = settings.model_path()?;
    let parent = target.parent().context("Invalid model path")?;
    std::fs::create_dir_all(parent)?;
    let dir = tempfile::tempdir_in(parent)?;
    let model = settings.backend.model();
    let file = dir.path().join("download");
    let path = file.to_str().context("Invalid path")?;
    let mut curl = Process::spawn(
        &[
            "curl",
            "--disable",
            "-fsSL",
            "--proto",
            "=https",
            "--max-filesize",
            &model.bytes.to_string(),
            "--max-time",
            "600",
            "-o",
            path,
            model.url,
        ]
        .map(String::from),
        Stdio::null(),
        false,
    )?;
    let mut last = None;
    loop {
        if let Some(status) = curl.0.try_wait()? {
            ensure!(
                status.success(),
                "Download failed ({status}). Check your connection"
            );
            break;
        }
        if let Ok(meta) = file.metadata() {
            let percent = 100 * meta.len() / model.bytes;
            if last != Some(percent) {
                last = Some(percent);
                send(Update::Progress(format!("Downloading… {percent}%")));
            }
        }
        wait(rx)?;
    }
    send(Update::Progress("Verifying model…".into()));
    verify(&file, model.sha256, rx)?;
    let source = if settings.backend == Backend::Vosk {
        send(Update::Progress("Unpacking model…".into()));
        let mut unzip = Process::spawn(
            &["unzip", "-q", path, "-d", dir.path().to_str().unwrap()].map(String::from),
            Stdio::null(),
            false,
        )?;
        loop {
            if let Some(status) = unzip.0.try_wait()? {
                ensure!(status.success(), "Could not unpack model");
                break;
            }
            wait(rx)?;
        }
        dir.path().join(model.name)
    } else {
        file
    };
    ensure!(
        matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)),
        "Cancelled"
    );
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE)?;
    Ok("Model ready".into())
}

fn wait(rx: &Receiver<()>) -> Result<()> {
    ensure!(
        matches!(
            rx.recv_timeout(Duration::from_millis(150)),
            Err(RecvTimeoutError::Timeout)
        ),
        "Cancelled"
    );
    Ok(())
}

fn verify(path: &Path, expected: &str, rx: &Receiver<()>) -> Result<()> {
    let check = Filter::new(
        &["sha256sum".into(), path.to_string_lossy().into_owned()],
        Vec::new(),
        true,
    )?;
    let hash = finish(check, rx)?;
    ensure!(
        hash.split_whitespace().next() == Some(expected),
        "Model checksum mismatch. Download discarded"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_never_overwrites_a_model_or_installs_to_a_custom_name() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = crate::config::Config::builtin().unwrap().voice;
        let model = root.path().join("ggml-base.bin");
        settings.model = model.to_str().unwrap().to_owned();
        assert!(settings.setup().unwrap().download);
        assert!(!model.exists());
        std::fs::write(&model, "existing").unwrap();
        assert!(!settings.setup().unwrap().download);
        let (_tx, rx) = std::sync::mpsc::channel();
        assert!(download(&settings, &rx, &|_| {}).is_err());
        assert_eq!(std::fs::read_to_string(&model).unwrap(), "existing");
        settings.model.push_str(".custom");
        assert!(!settings.setup().unwrap().download);
    }
}
