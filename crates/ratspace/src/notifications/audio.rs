//! Audio belongs to the viewing desktop. A sender can silence an alert,
//! but never choose a command or a file on the recipient's machine.
use super::{Notification, clean};
use crate::{
    config::{NotificationConfig, Sound},
    voice::Task,
};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};

const CHIME: &[u8] = include_bytes!("space.pcm");

struct Clip {
    command: Vec<String>,
    input: Vec<u8>,
}

fn playback(
    settings: &NotificationConfig,
    reader: &[String],
    notice: &Notification,
) -> Result<Option<Clip>> {
    let player = || {
        vec![
            "pw-play".into(),
            "--media-role=Notification".into(),
            "--latency=20ms".into(),
        ]
    };
    match settings.sound {
        Sound::Off => Ok(None),
        Sound::Space => {
            let mut player = player();
            player.extend(
                ["--raw", "--rate=24000", "--channels=1", "--format=s16", "-"].map(String::from),
            );
            Ok(Some(Clip {
                command: player,
                input: CHIME.to_vec(),
            }))
        }
        Sound::File => {
            settings.validate()?;
            let mut player = player();
            let path = &settings.sound_file;
            player.push(match path.strip_prefix("~/") {
                Some(file) => dirs::home_dir()
                    .context("Cannot locate home directory")?
                    .join(file)
                    .to_string_lossy()
                    .into_owned(),
                None => path.clone(),
            });
            Ok(Some(Clip {
                command: player,
                input: Vec::new(),
            }))
        }
        Sound::Voice => {
            let text = [notice.summary.as_str(), notice.body.as_str()]
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join(". ");
            let text = clean(if text.is_empty() { &notice.app } else { &text }, 240);
            Ok(Some(Clip {
                command: reader.to_vec(),
                input: text.into_bytes(),
            }))
        }
    }
}

pub fn play(
    settings: &NotificationConfig,
    reader: &[String],
    notice: &Notification,
    done: impl Fn(Result<()>) + Send + 'static,
) -> Result<Option<Task>> {
    let Some(clip) = playback(settings, reader, notice)? else {
        return Ok(None);
    };
    Task::play(clip.command, clip.input, move |result| {
        done(result.map(drop))
    })
    .map(Some)
}

#[derive(Default)]
pub(crate) struct Alerts {
    playing: Option<Task>,
    last: Option<Instant>,
    paused: bool,
}

impl Alerts {
    pub fn focus(&mut self, focused: bool) {
        self.paused = !focused;
        if !focused {
            self.stop();
        }
    }

    pub fn stop(&mut self) {
        self.playing = None;
    }

    pub fn notify(
        &mut self,
        settings: &NotificationConfig,
        reader: &[String],
        notice: &Notification,
    ) {
        // Never queue a backlog of speech or launch a player per progress update.
        if self.paused
            || settings.silent()
            || self
                .last
                .is_some_and(|last| last.elapsed() < Duration::from_millis(800))
            || self.playing.as_ref().is_some_and(|task| !task.finished())
        {
            return;
        }
        self.last = Some(Instant::now());
        self.playing = play(settings, reader, notice, |_| {}).ok().flatten();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_configured_file_is_passed_to_the_player() {
        let mut settings = NotificationConfig::default();
        let notice = Notification {
            summary: "Build complete".into(),
            body: "--help\n$(echo hi)".into(),
            ..Default::default()
        };
        let Clip {
            command: argv,
            input: data,
        } = playback(&settings, &[], &notice).unwrap().unwrap();
        assert_eq!(argv[0], "pw-play");
        assert_eq!(data, CHIME);
        settings.sound = Sound::File;
        settings.sound_file = "--help".into();
        assert!(playback(&settings, &[], &notice).is_err());
        settings.sound_file = "/tmp/star chime.ogg".into();
        let Clip {
            command: argv,
            input: data,
        } = playback(&settings, &[], &notice).unwrap().unwrap();
        assert_eq!(argv.last(), Some(&settings.sound_file));
        assert!(data.is_empty());
        settings.sound = Sound::Voice;
        let reader = ["reader".into(), "--stdin".into()];
        let Clip {
            command: argv,
            input: data,
        } = playback(&settings, &reader, &notice).unwrap().unwrap();
        assert_eq!(argv, reader);
        assert_eq!(data, b"Build complete. --help $(echo hi)");
        settings.sound = Sound::Off;
        assert!(playback(&settings, &[], &notice).unwrap().is_none());
    }
}
