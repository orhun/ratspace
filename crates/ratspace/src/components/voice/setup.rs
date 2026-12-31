use super::{Local, Mode, Voice};
use crate::voice::{Device, Settings, Setup};
use anyhow::Result;

#[derive(Default)]
pub(super) struct Check {
    pub model: Option<Setup>,
    pub devices: Vec<Device>,
    pub problems: Vec<String>,
    pub selected: usize,
    pub busy: bool,
    retry: bool,
}

impl Check {
    fn inspect(settings: &Settings) -> Self {
        let mut check = Self::default();
        match settings.setup() {
            Ok(model) => {
                check.problems.clone_from(&model.issues);
                check.model = Some(model);
            }
            Err(error) => check.problems.push(error.to_string()),
        }
        if settings.uses_pipewire() {
            match settings.microphones() {
                Err(error) => check.problems.push(error.to_string()),
                Ok(devices) => {
                    if devices.is_empty() {
                        check.problems.push(
                            "No microphones found. Connect a microphone and press m to retry."
                                .into(),
                        );
                    } else if !settings.device.is_empty()
                        && !devices.iter().any(|d| d.name == settings.device)
                    {
                        check.problems.push(
                            "The selected microphone is unavailable. Press m to choose another."
                                .into(),
                        );
                    }
                    check.devices = devices;
                }
            }
        }
        check
    }

    pub fn select(&mut self, current: &str) {
        self.selected = self
            .devices
            .iter()
            .position(|d| d.name == current)
            .map_or(0, |i| i + 1);
    }

    pub fn label(&self, current: &str) -> String {
        if current.is_empty() {
            return "Default input".into();
        }
        self.devices
            .iter()
            .find(|d| d.name == current)
            .map_or_else(|| current.into(), |d| d.label.clone())
    }
}

impl Voice {
    // Device discovery and the Python package probe must never stall input.
    pub(super) fn check_setup(&mut self) -> Result<()> {
        if self.check.busy {
            self.check.retry = true;
            return Ok(());
        }
        let settings = self.settings.clone();
        let tx = self.events.clone();
        std::thread::Builder::new()
            .name("voice-setup".into())
            .spawn(move || {
                tx.send(Local::Checked(Check::inspect(&settings)));
            })?;
        self.check.busy = true;
        Ok(())
    }

    pub(super) fn checked(&mut self, mut check: Check) {
        if self.check.retry {
            self.check = Check::default();
            if let Err(e) = self.check_setup() {
                self.error(e);
            }
            return;
        }
        check.select(&self.settings.device);
        self.check = check;
    }

    pub(super) fn devices(&mut self) -> Result<()> {
        anyhow::ensure!(
            self.settings.uses_pipewire(),
            "Your custom recorder controls its input. Use pw-record in [voice] for the microphone picker."
        );
        let refresh = self.mode == Mode::Devices || self.check.devices.is_empty();
        self.note.clear();
        self.check.select(&self.settings.device);
        self.set_mode(Mode::Devices);
        if refresh && !self.check.busy {
            self.check_setup()?;
        }
        Ok(())
    }

    pub(super) fn choose_device(&mut self) -> Result<()> {
        let name = self
            .check
            .selected
            .checked_sub(1)
            .and_then(|i| self.check.devices.get(i))
            .map_or("", |d| d.name.as_str())
            .to_owned();
        self.session(None, Some(&name))?;
        self.set_mode(Mode::Ready);
        self.note = format!("Microphone · {}", self.check.label(&name));
        self.check_setup()
    }
}
