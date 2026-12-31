//! Local display security boundary. A session (including a remote session)
//! cannot see password input, set the lock image or authorize an unlock.
use super::State;
use crate::session::wire::Request;
use anyhow::{Result, anyhow};
use rustix::time::{self, ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags};
use smithay::input::keyboard::xkb::compose;
use smithay::{
    backend::{
        allocator::Fourcc,
        input::{InputBackend, InputEvent, Keycode},
        renderer::element::memory::MemoryRenderBuffer,
    },
    input::keyboard::Keysym,
    reexports::calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic},
    utils::{Rectangle, Transform},
};
use spacelock::{Config, Lock, Scene};
use std::{
    collections::HashSet,
    os::fd::OwnedFd,
    sync::Arc,
    time::{Duration, Instant},
};

struct Screen {
    lock: Lock,
    after_lock: Option<Arc<[String]>>,
    compose: Option<compose::State>,
    scene: Scene,
    pixels: MemoryRenderBuffer,
    size: (i32, i32),
    next: Instant,
}

impl Screen {
    fn new(config: &Config, size: (i32, i32)) -> Self {
        let scene = Scene::new(size.0, size.1);
        let pixels =
            MemoryRenderBuffer::new(Fourcc::Argb8888, scene.size(), 1, Transform::Normal, None);
        let compose = super::compose::Compose::new_state();
        Self {
            compose,
            after_lock: None,
            lock: Lock::from_config(config),
            scene,
            pixels,
            size,
            next: Instant::now(),
        }
    }

    fn draw(&mut self, size: (i32, i32)) {
        if self.size != size {
            self.size = size;
            self.scene.resize(size.0, size.1);
            self.pixels.render().resize(self.scene.size());
        }
        self.lock.draw(&mut self.scene);
        self.pixels
            .render()
            .draw::<_, std::convert::Infallible>(|dst| {
                dst.copy_from_slice(self.scene.bytes());
                Ok(vec![Rectangle::from_size(self.scene.size().into())])
            })
            .unwrap();
        self.next = Instant::now() + self.lock.frame_interval();
    }
}

pub(super) struct Locker {
    config: Config,
    screen: Option<Box<Screen>>,
    timer: Option<Arc<OwnedFd>>,
    last: Duration,
    // A held key's release can reveal the last character of a password.
    suppressed: HashSet<Keycode>,
}

// BOOTTIME includes suspend. A timerfd wakes a quiescent display on resume.
fn now() -> Duration {
    time::clock_gettime(ClockId::Boottime).try_into().unwrap()
}

impl Locker {
    pub(super) fn configure(&mut self, config: Config) -> Result<()> {
        self.config = config;
        self.arm()
    }

    pub(super) fn new(config: Config) -> Self {
        Self {
            config,
            screen: None,
            timer: None,
            last: now(),
            suppressed: HashSet::new(),
        }
    }

    fn deadline(&self) -> Option<Duration> {
        (self.config.idle_seconds != 0)
            .then(|| self.last + Duration::from_secs(self.config.idle_seconds.into()))
    }

    fn arm(&self) -> Result<()> {
        if let Some(fd) = &self.timer {
            time::timerfd_settime(
                fd,
                TimerfdTimerFlags::ABSTIME,
                &Itimerspec {
                    it_interval: Default::default(),
                    it_value: self.deadline().unwrap_or_default().try_into()?,
                },
            )?;
        }
        Ok(())
    }

    pub(super) fn clear_password(&mut self) {
        if let Some(screen) = &mut self.screen {
            screen.lock.clear();
            if let Some(compose) = &mut screen.compose {
                compose.reset();
            }
        }
    }

    pub(super) fn suppress_release(&mut self, key: Keycode) -> bool {
        self.suppressed.remove(&key)
    }
}

impl State {
    pub(in crate::compositor) fn install_lock_timer(
        &mut self,
        event_loop: &EventLoop<'static, Self>,
    ) -> Result<()> {
        let fd = Arc::new(time::timerfd_create(
            TimerfdClockId::Boottime,
            TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK,
        )?);
        event_loop
            .handle()
            .insert_source(
                Generic::new(fd.clone(), Interest::READ, Mode::Level),
                |_, fd, state| {
                    let _ = rustix::io::read(&**fd, &mut [0u8; 8]);
                    if !state.locked() {
                        if state.locker.deadline().is_some_and(|due| now() >= due) {
                            state.lock_screen(None);
                        } else if let Err(e) = state.locker.arm() {
                            eprintln!("spacelock: idle timer: {e}");
                            state.lock_screen(None);
                        }
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow!("register lock timer: {e:?}"))?;
        self.locker.timer = Some(fd);
        self.locker.last = now();
        self.locker.arm()
    }

    pub(crate) fn locked(&self) -> bool {
        self.locker.screen.is_some()
    }

    pub(super) fn lock_screen(&mut self, after_lock: Option<Arc<[String]>>) {
        if self.locked() {
            return;
        }
        self.silence_voice();
        self.system_keys.cancel_repeat();
        self.cancel_touches();
        let mut screen = Box::new(Screen::new(&self.locker.config, self.output_size));
        screen.after_lock = after_lock;
        screen.draw(self.output_size);
        self.locker.screen = Some(screen);
        // Release modifiers and pointer grabs in the host, including on an
        // imported machine. The local XKB state still processes key releases.
        self.forward(Request::Focus(false));
        self.request_redraw();
    }

    pub(super) fn lock_key(&mut self, sym: Keysym) {
        let Some(screen) = &mut self.locker.screen else {
            return;
        };
        let mut key = sym;
        if let Some(state) = &mut screen.compose {
            if matches!(
                sym,
                Keysym::Escape | Keysym::Return | Keysym::KP_Enter | Keysym::BackSpace
            ) {
                state.reset();
            } else if state.feed(sym) == compose::FeedResult::Accepted {
                match state.status() {
                    compose::Status::Composing => return,
                    compose::Status::Composed => {
                        key = state.keysym().unwrap_or(sym);
                        state.reset();
                    }
                    compose::Status::Cancelled => {
                        state.reset();
                        return;
                    }
                    compose::Status::Nothing => {}
                }
            }
        }
        screen.lock.press(key, None);
    }

    /// Check the deadline before accepting input too. A wake event and the
    /// idle timer can arrive in either order in the same dispatch batch.
    pub(crate) fn intercept_locked_input<B: InputBackend>(
        &mut self,
        event: &InputEvent<B>,
    ) -> bool {
        if matches!(
            event,
            InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }
        ) {
            return false;
        }
        if !self.locked() {
            let at = now();
            if self.locker.deadline().is_some_and(|due| at >= due) {
                self.lock_screen(None);
            } else {
                self.locker.last = at;
            }
        }
        self.locked() && !matches!(event, InputEvent::Keyboard { .. })
    }

    /// Suspend only after the display has accepted an opaque lock frame.
    pub(crate) fn lock_frame_presented(&mut self) {
        if let Some(args) = self
            .locker
            .screen
            .as_mut()
            .and_then(|s| s.after_lock.take())
        {
            let mut command = std::process::Command::new(&args[0]);
            command.args(&args[1..]);
            super::PaneHost::launch_background(command);
        }
    }

    pub(crate) fn lock_frame(&self) -> Option<(&MemoryRenderBuffer, (i32, i32))> {
        let screen = self.locker.screen.as_ref()?;
        Some((&screen.pixels, screen.scene.size()))
    }

    /// Called only on a graphical viewer. No animation clock or buffers
    /// exist on the session host or while the display is unlocked.
    pub(in crate::compositor) fn tick_lock(&mut self) -> Option<Duration> {
        let screen = self.locker.screen.as_mut()?;
        if screen.next <= Instant::now() {
            if screen.lock.poll() {
                self.locker.last = now();
                if let Err(e) = self.locker.arm() {
                    eprintln!("spacelock: idle timer: {e}");
                    return Some(Duration::from_secs(1));
                }
                self.locker.screen = None;
                if let Some(kb) = self.seat.get_keyboard() {
                    self.locker.suppressed = kb.pressed_keys();
                    self.forward(Request::CapsLock(kb.modifier_state().caps_lock));
                }
                self.resume_view();
                self.forward(Request::Focus(self.host_clipboard_focus().unwrap_or(true)));
                self.request_redraw();
                return None;
            }
            screen.draw(self.output_size);
            let delay = screen.next.saturating_duration_since(Instant::now());
            self.request_redraw();
            return Some(delay);
        }
        Some(screen.next.saturating_duration_since(Instant::now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compositor::input as compositor_input, multiplexer::MultiplexerAction};

    #[test]
    fn lock_screen_matches_the_desktop_wordmark() {
        assert_eq!(spacelock::LOGO, crate::ui::LOGO);
    }

    #[test]
    fn default_lock_shortcut_is_unambiguous_in_space() {
        use crossterm::event::{KeyCode, KeyModifiers};
        let config = crate::Config::builtin().unwrap();
        let bindings = compositor_input::Bindings::resolve(&config.bindings).unwrap();
        let chord = bindings
            .multiplexer
            .keys
            .iter()
            .chain(&bindings.space.keys)
            .filter(|b| {
                b.key == KeyCode::Char('l')
                    && b.modifiers == KeyModifiers::SUPER | KeyModifiers::SHIFT
            })
            .map(|b| b.action)
            .collect::<Vec<_>>();
        assert_eq!(chord, [MultiplexerAction::LockScreen]);
        assert_eq!(config.spacelock.idle_seconds, 300);
        assert_eq!(config.spacelock.shader, [spacelock::Shader::Random]);
        assert_eq!(config.spacelock.animation, [spacelock::Animation::Random]);
    }

    #[test]
    fn idle_deadline_tracks_activity_and_can_be_disabled() {
        let mut locker = Locker::new(Config::default());
        locker.last = Duration::from_secs(40);
        assert_eq!(locker.deadline(), Some(Duration::from_secs(340)));
        locker.config.idle_seconds = 0;
        assert_eq!(locker.deadline(), None);
    }

    #[test]
    fn lock_image_follows_output_resize() {
        let mut screen = Screen::new(&Config::default(), (1920, 1080));
        screen.draw((1024, 768));
        assert_eq!(screen.scene.size(), (720, 540));
    }
}
