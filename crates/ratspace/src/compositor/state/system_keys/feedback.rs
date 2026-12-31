//! Play at the default sink's new level, so mute and output changes apply naturally.
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::mpsc::{SyncSender, sync_channel},
    thread,
};

#[derive(Default)]
pub(super) struct VolumeFeedback(Option<SyncSender<()>>);

impl VolumeFeedback {
    pub(super) fn play(&mut self) {
        // Keep playback off the hardware command worker. A slow sink can have
        // at most one more chirp pending, even when the key is held down.
        if self.0.is_none() {
            let (tx, rx) = sync_channel(1);
            let worker = thread::Builder::new()
                .name("volume-feedback".into())
                .spawn(move || {
                    while rx.recv().is_ok() {
                        play_chirp();
                    }
                });
            if worker.is_err() {
                return;
            }
            self.0 = Some(tx);
        }
        if let Some(tx) = &self.0 {
            let _ = tx.try_send(());
        }
    }
}

fn play_chirp() {
    // 45 ms of mono PCM. pw-play is optional on systems without PipeWire.
    let Ok(mut child) = Command::new("pw-play")
        .args([
            "--media-role=Notification",
            "--latency=10ms",
            "--raw",
            "--rate=24000",
            "--channels=1",
            "--format=s16",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(include_bytes!("volume.pcm"));
    }
    let _ = child.wait();
}
