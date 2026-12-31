//! Machine controls belong to the display with the keyboard. Never forward a
//! media key to a remote host or let a session request a local command.
mod feedback;

use super::{
    State,
    compositor_input::{self, SystemBinding},
};
use crate::multiplexer::MultiplexerAction;
use smithay::{
    backend::input::Keycode,
    input::keyboard::{Keysym, ModifiersState},
};
use std::{
    process::Command,
    sync::{
        Arc,
        mpsc::{SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct SystemKeys {
    held: Vec<Keycode>,
    repeat: Option<(Keycode, usize, Instant)>,
    worker: Option<SyncSender<SystemBinding>>,
}

impl SystemKeys {
    pub(super) fn cancel_repeat(&mut self) {
        self.repeat = None;
    }

    pub(super) fn release(&mut self, key: Keycode) -> bool {
        if self.repeat.is_some_and(|(code, ..)| code == key) {
            self.cancel_repeat();
        }
        let Some(index) = self.held.iter().position(|&held| held == key) else {
            return false;
        };
        self.held.swap_remove(index);
        true
    }

    // Serialize short hardware commands so quick taps stay in order. Don't
    // accumulate repeats when the audio service or backlight helper stalls.
    fn run(&mut self, binding: &SystemBinding) {
        if self.worker.is_none() {
            let (tx, rx) = sync_channel::<SystemBinding>(4);
            let result = std::thread::Builder::new()
                .name("system-keys".into())
                .spawn(move || {
                    let mut feedback = feedback::VolumeFeedback::default();
                    for binding in rx {
                        let args = &binding.command;
                        let mut command = Command::new(&args[0]);
                        command.args(&args[1..]);
                        if super::PaneHost::wait_background(command) && binding.volume_feedback {
                            feedback.play();
                        }
                    }
                });
            if let Err(err) = result {
                eprintln!("ratspace: start system key worker: {err}");
                return;
            }
            self.worker = Some(tx);
        }
        if let Some(worker) = &self.worker {
            let _ = worker.try_send(binding.clone());
        }
    }
}

impl State {
    pub(super) fn lock_shortcut(&self, mods: &ModifiersState, sym: Option<Keysym>) -> bool {
        let held = compositor_input::held_modifiers(mods);
        self.bindings.multiplexer.keys.iter().any(|b| {
            b.action == MultiplexerAction::LockScreen
                && b.modifiers == held
                && sym.and_then(compositor_input::crossterm_key) == Some(b.key)
        })
    }

    #[cfg(not(feature = "lock"))]
    pub(crate) fn locked(&self) -> bool {
        false
    }

    #[cfg(not(feature = "lock"))]
    pub(super) fn lock_screen(&mut self, _after_lock: Option<Arc<[String]>>) {
        // Never run a lock-required command (such as suspend) without a lock.
        eprintln!("ratspace: screen locking requires the `lock` build feature");
    }

    pub(super) fn system_key(&mut self, key: Keycode, index: usize) {
        if self.system_keys.held.contains(&key) {
            return;
        }
        self.system_keys.held.push(key);
        self.system_keys.cancel_repeat();
        let binding = &self.bindings.system[index];
        if binding.lock {
            self.lock_screen(Some(binding.command.clone()));
        } else {
            self.system_keys.run(binding);
            if binding.repeat && self.keyboard_repeat_rate > 0 {
                self.system_keys.repeat =
                    Some((key, index, Instant::now() + self.keyboard_repeat_delay));
            }
        }
    }

    pub(in crate::compositor) fn tick_system_keys(&mut self) -> Option<Duration> {
        let (_, index, deadline) = self.system_keys.repeat.as_mut()?;
        let now = Instant::now();
        if *deadline > now {
            return Some(*deadline - now);
        }
        let binding = &self.bindings.system[*index];
        let mods = self.seat.get_keyboard()?.modifier_state();
        if binding.modifiers != compositor_input::held_modifiers(&mods) {
            self.system_keys.cancel_repeat();
            return None;
        }
        let step = Duration::from_secs_f64(1.0 / f64::from(self.keyboard_repeat_rate.clamp(1, 15)));
        *deadline = now + step;
        // The worker holds one extra reference until the command exits.
        if Arc::strong_count(&binding.command) == 1 {
            self.system_keys.run(binding);
        }
        Some(step)
    }
}
