//! Discover PipeWire inputs without opening the microphone.
use super::{Process, Settings};
use anyhow::{Context, Result, ensure};
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq)]
pub(crate) struct Device {
    pub name: String,
    pub label: String,
}

impl Settings {
    pub fn uses_pipewire(&self) -> bool {
        Path::new(&self.recorder[0])
            .file_name()
            .is_some_and(|s| s == "pw-record")
    }

    pub fn recorder_command(&self) -> Vec<String> {
        if self.device.is_empty() || !self.uses_pipewire() {
            return self.recorder.clone();
        }
        let mut args = vec![
            self.recorder[0].clone(),
            format!("--target={}", self.device),
        ];
        let mut rest = self.recorder[1..].iter();
        while let Some(arg) = rest.next() {
            if arg == "--target" {
                rest.next();
            } else if !arg.starts_with("--target=") {
                args.push(arg.clone());
            }
        }
        args
    }

    pub fn microphones(&self) -> Result<Vec<Device>> {
        ensure!(
            self.uses_pipewire(),
            "Your custom recorder selects its own microphone. Change voice.recorder to use pw-record for device selection."
        );
        let mut process = Process::spawn(&["pw-dump".into()], Stdio::null(), true)
            .context("Install pw-dump to list microphones. You can still try the default input.")?;
        let start = Instant::now();
        let mut data = Vec::new();
        let mut block = [0; 32768];
        loop {
            ensure!(
                start.elapsed() < Duration::from_secs(2),
                "PipeWire did not respond. Press m to retry."
            );
            match process.read(&mut block)? {
                Some(0) => break,
                Some(n) => {
                    ensure!(
                        data.len() + n <= 8 * 1024 * 1024,
                        "PipeWire device list is too large"
                    );
                    data.extend_from_slice(&block[..n]);
                }
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        ensure!(
            !data.is_empty(),
            "Cannot reach PipeWire. Check that it is running, then press m to retry."
        );
        parse(&data)
    }
}

fn parse(data: &[u8]) -> Result<Vec<Device>> {
    let objects: Vec<serde_json::Value> =
        serde_json::from_slice(data).context("Cannot read the PipeWire device list")?;
    let mut inputs = Vec::new();
    for object in objects {
        let props = &object["info"]["props"];
        if !matches!(
            props["media.class"].as_str(),
            Some("Audio/Source" | "Audio/Source/Virtual")
        ) {
            continue;
        }
        let Some(name) = props["node.name"]
            .as_str()
            .filter(|n| !n.is_empty() && n.len() <= 512 && !n.contains(char::is_control))
        else {
            continue;
        };
        let label = ["node.description", "node.nick"]
            .into_iter()
            .find_map(|k| props[k].as_str().filter(|s| !s.is_empty()))
            .unwrap_or(name);
        inputs.push(Device {
            name: name.into(),
            label: super::clean(label),
        });
    }
    inputs.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(inputs)
}

#[test]
fn inputs_ignore_sinks_and_replace_only_the_configured_target() {
    let devices = parse(br#"[
        {"info":{"props":{"media.class":"Audio/Source","node.name":"mic.usb","node.description":"USB mic"}}},
        {"info":{"props":{"media.class":"Audio/Sink","node.name":"speakers"}}}
    ]"#).unwrap();
    assert_eq!(
        devices,
        [Device {
            name: "mic.usb".into(),
            label: "USB mic".into()
        }]
    );
    let mut settings = crate::config::Config::builtin().unwrap().voice;
    settings.recorder = ["pw-record", "--target", "old", "--raw", "-"]
        .map(String::from)
        .to_vec();
    assert_eq!(settings.recorder_command(), settings.recorder);
    settings.device = devices[0].name.clone();
    assert_eq!(
        settings.recorder_command(),
        ["pw-record", "--target=mic.usb", "--raw", "-"]
    );
    settings.recorder[0] = "custom".into();
    assert_eq!(settings.recorder_command(), settings.recorder);
}
