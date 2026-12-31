use super::Settings;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Backend {
    Whisper,
    Vosk,
}

impl Backend {
    pub fn next(self) -> Self {
        match self {
            Self::Whisper => Self::Vosk,
            Self::Vosk => Self::Whisper,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Whisper => "Whisper",
            Self::Vosk => "Vosk",
        }
    }
}

fn expand(value: &str) -> Result<PathBuf> {
    match value.strip_prefix("~/") {
        Some(rest) => Ok(dirs::home_dir()
            .context("Cannot locate home directory")?
            .join(rest)),
        None => Ok(value.into()),
    }
}

pub(super) fn available(name: &str) -> bool {
    let executable = |path: &Path| {
        path.is_file() && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
    };
    if name.contains('/') {
        return executable(Path::new(name));
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|dir| executable(&dir.join(name)))
}

impl Settings {
    pub fn label(&self) -> &str {
        if self.backend == Backend::Whisper
            && let Some(name) = Path::new(&self.provider[0])
                .file_name()
                .and_then(|n| n.to_str())
            && name != "whisper-cli"
        {
            return name;
        }
        self.backend.label()
    }

    pub(super) fn model_path(&self) -> Result<PathBuf> {
        expand(match self.backend {
            Backend::Whisper => &self.model,
            Backend::Vosk => &self.vosk_model,
        })
    }

    pub(super) fn command(&self, language: &str) -> Result<Vec<String>> {
        let path = self.model_path()?;
        if self.backend == Backend::Vosk {
            ensure!(
                path.is_absolute() && path.join("am/final.mdl").is_file(),
                "Missing Vosk model"
            );
            return Ok(vec![
                expand(&self.vosk_python)?.to_string_lossy().into_owned(),
                "-I".into(),
                "-u".into(),
                "-c".into(),
                include_str!("vosk.py").into(),
                path.to_string_lossy().into_owned(),
            ]);
        }
        if self.provider.iter().any(|s| s.contains("{model}")) {
            ensure!(
                path.is_absolute() && path.is_file(),
                "Missing Whisper model"
            );
        }
        Ok(self
            .provider
            .iter()
            .map(|arg| {
                arg.replace("{language}", language)
                    .replace("{model}", &path.to_string_lossy())
            })
            .collect())
    }

    pub(super) fn has_vosk(&self) -> Result<bool> {
        let python = expand(&self.vosk_python)?.to_string_lossy().into_owned();
        if !available(&python) {
            return Ok(false);
        }
        let mut probe = super::Process::spawn(
            &[
                python,
                "-I".into(),
                "-c".into(),
                "import importlib.util,sys;sys.exit(importlib.util.find_spec('vosk') is None)"
                    .into(),
            ],
            std::process::Stdio::null(),
            false,
        )?;
        for _ in 0..100 {
            if let Some(status) = probe.0.try_wait()? {
                return Ok(status.success());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(false)
    }

    pub(super) fn checked_command(&self, language: &str) -> Result<Vec<String>> {
        let command = self.command(language)?;
        ensure!(
            available(&command[0]),
            "{} is not installed or executable",
            command[0]
        );
        if self.backend == Backend::Vosk {
            ensure!(self.has_vosk()?, "Python package vosk is missing");
        }
        Ok(command)
    }

    pub(super) fn provider_command(&self, language: &str) -> Result<Vec<String>> {
        self.checked_command(language).map_err(|error| {
            let other = self.backend.next();
            let hint = if (Self {
                backend: other,
                ..self.clone()
            })
            .checked_command(language)
            .is_ok()
            {
                format!("Press b in Voice to switch to {}", other.label())
            } else {
                "Open Voice and press d for setup".to_owned()
            };
            anyhow::anyhow!("{error}. {hint}")
        })
    }
}
