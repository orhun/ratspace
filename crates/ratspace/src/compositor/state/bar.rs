//! Managed panel lifetime and legacy i3bar overlay animation.
mod outputs;
use crate::config::{BarConfig, BarPosition, BarVisibility};
use std::{
    io::Write,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::mpsc,
};

use std::time::{Duration, Instant};

use super::{Animation, State, status};
use anyhow::{Result, anyhow};
use smithay::reexports::calloop::{LoopHandle, RegistrationToken, channel::Event};
use spacebar::PanelState;

#[derive(Default)]
struct Fade {
    from: f32,
    target: bool,
    clock: Option<Animation>,
}

impl Fade {
    fn value(&self, now: Instant) -> f32 {
        let Some(clock) = self.clock else {
            return if self.target { 1.0 } else { 0.0 };
        };
        let t = clock.progress(now) as f32;
        let eased = t * t * (3.0 - 2.0 * t);
        let target = if self.target { 1.0 } else { 0.0 };
        self.from + (target - self.from) * eased
    }

    fn set(&mut self, target: bool, now: Instant, duration: Duration) -> bool {
        if self.target == target {
            return false;
        }
        self.from = self.value(now);
        self.target = target;
        self.clock = (!duration.is_zero()).then(|| Animation::new(now, duration));
        true
    }

    fn tick(&mut self, now: Instant) -> bool {
        let Some(clock) = self.clock else {
            return false;
        };
        if clock.finished(now) {
            self.clock = None;
        }
        true
    }
}

#[derive(Default)]
pub(super) struct BarAnimation {
    tabs: Fade,
    minimap: Fade,
    status: Fade,
}

pub(super) enum Source {
    I3(StatusSource),
    Layer(Panel),
}

pub(super) struct Panel {
    child: Child,
    feed: Option<outputs::Feed>,
    control: Option<mpsc::SyncSender<PanelState<&'static str>>>,
    sent: PanelState<&'static str>,
    recent: Vec<(super::PaneId, Instant)>,
}

impl Drop for Panel {
    fn drop(&mut self) {
        // The panel has a private process group including any custom providers.
        if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = self.child.wait();
    }
}

impl Source {
    pub(super) fn pid(&self) -> Option<u32> {
        match self {
            Self::Layer(panel) => Some(panel.child.id()),
            Self::I3(_) => None,
        }
    }

    pub(super) fn start(
        handle: &LoopHandle<'static, State>,
        host: &super::PaneHost,
        bar: &BarConfig,
    ) -> Result<Option<Self>> {
        let Some((program, args)) = bar.command.split_first() else {
            return Ok(None);
        };
        if bar.visibility == BarVisibility::Hidden {
            return Ok(None);
        }
        if !bar.layer() {
            return Ok(StatusSource::start(handle, &bar.command)?.map(Self::I3));
        }
        let mut command = if bar.panel.is_some() {
            let mut command = Command::new("/proc/self/exe");
            command.arg("__spacebar").stdin(Stdio::piped());
            command
        } else {
            let mut command = Command::new(program);
            command.args(args).stdin(Stdio::null());
            command
        };
        host.set_workspace_env(&mut command);
        let integrated = bar.panel.as_ref().is_some_and(|cfg| cfg.integration);
        let mut panel = Panel {
            child: command
                .process_group(0)
                .stdout(if integrated {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .spawn()?,
            feed: None,
            control: None,
            sent: PanelState::default(),
            recent: Vec::new(),
        };
        if let Some(pipe) = panel.child.stdout.take() {
            panel.feed = Some(outputs::Feed::listen(handle, pipe)?);
        }
        if let Some(settings) = &bar.panel {
            let mut input = panel.child.stdin.take().unwrap();
            let config =
                serde_json::to_string(&(settings, bar.visibility == BarVisibility::Always))?;
            let (send, recv) = mpsc::sync_channel(4);
            std::thread::Builder::new()
                .name("spacebar-control".into())
                .spawn(move || {
                    if writeln!(input, "{config}").is_err() {
                        return;
                    }
                    for state in recv {
                        let Ok(line) = serde_json::to_string(&state) else {
                            break;
                        };
                        if writeln!(input, "{line}").is_err() {
                            break;
                        }
                    }
                })?;
            panel.control = Some(send);
        }
        Ok(Some(Self::Layer(panel)))
    }
}

/// Keep the event registration and its process alive for exactly the same lifetime.
pub(super) struct StatusSource {
    pub(super) provider: status::Provider,
    handle: LoopHandle<'static, State>,
    token: RegistrationToken,
}

impl Drop for StatusSource {
    fn drop(&mut self) {
        self.handle.remove(self.token);
    }
}

impl StatusSource {
    pub(super) fn start(
        handle: &LoopHandle<'static, State>,
        command: &[String],
    ) -> Result<Option<Self>> {
        let Some((provider, channel)) = status::Provider::spawn(command)? else {
            return Ok(None);
        };
        let token = handle
            .insert_source(channel, |event, _, state| match event {
                Event::Msg(status::Event::Header(clicks)) => {
                    if let Some(Source::I3(source)) = &mut state.status_provider {
                        source.provider.enable_clicks(clicks);
                    }
                }
                Event::Msg(status::Event::Blocks(blocks)) => {
                    if state.status_blocks != blocks {
                        if blocks.is_empty() {
                            state.status_ready_at = None;
                        } else if state.status_blocks.is_empty() {
                            state.status_ready_at = Some(Instant::now());
                        }
                        state.status_blocks = blocks;
                        if state.bar_status_requested() {
                            if let Err(error) = state.redraw_terminal() {
                                state.stop_with_error(error);
                            }
                            state.request_redraw();
                        }
                    }
                }
                Event::Msg(status::Event::End(error)) => {
                    eprintln!("ratspace: {error}");
                    state.status_provider = None;
                    state.status_blocks.clear();
                    state.status_ready_at = None;
                    if state.bar_status_requested() {
                        if let Err(error) = state.redraw_terminal() {
                            state.stop_with_error(error);
                        }
                        state.request_redraw();
                    }
                }
                Event::Closed => {}
            })
            .map_err(|error| anyhow!("watch status command: {error:?}"))?;
        Ok(Some(Self {
            provider,
            handle: handle.clone(),
            token,
        }))
    }
}

impl State {
    // An unavailable optional status program must not prevent starting a desktop.
    pub(super) fn start_status(&self, handle: &LoopHandle<'static, Self>) -> Option<Source> {
        Source::start(handle, &self.host, &self.bar).unwrap_or_else(|error| {
            eprintln!("ratspace: {error:#}");
            None
        })
    }

    pub(super) fn bar_opacities_at(&self, now: Instant) -> (f32, f32) {
        if self.cast.taking_screenshot() || self.fullscreen.is_some() {
            return (0., 0.);
        }
        let tabs = self.notice_visibility(now);
        let status = self.status_ready_at.map_or(0.0, |ready| {
            let t = Animation::new(ready, self.animations.bar_in).progress(now) as f32;
            self.bar_animation
                .status
                .value(now)
                .min(t * t * (3.0 - 2.0 * t))
        });
        if self.bar.visibility == BarVisibility::Hidden {
            return (0., 0.);
        }
        if self.legacy_persistent() || self.edge_revealed {
            return (
                1.,
                if self.status_ready_at.is_some() {
                    1.
                } else {
                    0.
                },
            );
        }
        (tabs, status)
    }

    /// Layout notices expire even if the status bar stays visible.
    pub(super) fn notice_visibility(&self, now: Instant) -> f32 {
        self.bar_animation
            .tabs
            .value(now)
            .max(self.tab_notice.map_or(0.0, |start| {
                if self.animations.enabled {
                    super::notice_opacity(start)
                } else {
                    1.0
                }
            }))
    }

    fn bar_duration(&self, visible: bool) -> Duration {
        if visible {
            self.animations.bar_in
        } else {
            self.animations.bar_out
        }
    }

    pub(super) fn set_leader_down(&mut self, down: bool) {
        let now = Instant::now();
        self.leader_pressed_at = down.then_some(now);
        if self.integrated_panel() {
            return;
        }
        self.bar_animation
            .tabs
            .set(down, now, self.bar_duration(down));
    }

    pub(super) fn integrated_panel(&self) -> bool {
        self.bar.panel.as_ref().is_some_and(|cfg| cfg.integration)
            && matches!(&self.status_provider, Some(Source::Layer(panel)) if panel.control.is_some())
    }

    fn panel_notice(&self) -> Option<&'static str> {
        if let Some(recording) = &self.dictation {
            Some(recording.label())
        } else if self.space.snapshots.is_some() {
            Some("Snapshot")
        } else {
            self.notice.map(|(_, label)| label)
        }
    }

    // Coalesce PTY bursts. Only the start and end of activity cross the
    // panel control channel, never the bytes or individual output revisions.
    pub(super) fn note_background_output(&mut self, pane: super::PaneId, now: Instant) {
        if !self.integrated_panel()
            || !self.bar.panel.as_ref().is_some_and(|p| p.tabs.progress)
            || self.detached()
        {
            return;
        }
        let Some(Source::Layer(panel)) = &mut self.status_provider else {
            return;
        };
        let Some(mux) = &self.multiplexer else { return };
        if mux.pane_is_visible(pane) {
            return;
        }
        let Some(tab) = mux.tab_id_for_pane(pane) else {
            return;
        };
        let until = now + Duration::from_millis(1200);
        if let Some((_, deadline)) = panel.recent.iter_mut().find(|(id, _)| *id == tab) {
            *deadline = until;
        } else {
            panel.recent.push((tab, until));
        }
    }

    pub(super) fn sync_panel(&mut self, now: Instant) {
        if !self.integrated_panel() {
            return;
        }
        let leader = self.leader_pressed_at.is_some();
        let notice = self.panel_notice();
        let Some(Source::Layer(panel)) = &mut self.status_provider else {
            return;
        };
        if !panel.recent.is_empty() {
            let active = self.multiplexer.as_ref().map(|m| m.active_tab_id());
            panel
                .recent
                .retain(|(id, deadline)| *deadline > now && Some(*id) != active);
        }
        let recent = panel.recent.iter().map(|(tab, _)| tab.number());
        if let Some(control) = &panel.control
            && (leader != panel.sent.leader
                || notice != panel.sent.notice
                || !recent.clone().eq(panel.sent.output.iter().copied()))
        {
            let state = PanelState {
                leader,
                notice,
                output: recent.collect(),
            };
            match control.try_send(state.clone()) {
                Ok(()) => panel.sent = state,
                Err(mpsc::TrySendError::Full(_)) => return, // Retry the latest state next tick.
                Err(mpsc::TrySendError::Disconnected(_)) => panel.control = None,
            }
            if self.bar.visibility != BarVisibility::Always {
                self.request_redraw();
            }
        }
    }

    pub(super) fn set_bar_status(&mut self, visible: bool) -> bool {
        self.bar_animation
            .status
            .set(visible, Instant::now(), self.bar_duration(visible))
    }

    pub(super) fn bar_status_requested(&self) -> bool {
        self.bar_animation.status.target || self.legacy_persistent() || self.edge_revealed
    }

    pub(super) fn legacy_persistent(&self) -> bool {
        self.bar.visibility == BarVisibility::Always
            && !self.bar.command.is_empty()
            && !self.bar.layer()
    }

    pub(super) fn legacy_bar_visible(&self) -> bool {
        !self.bar.layer()
            && (self.leader_pressed_at.is_some() || self.legacy_persistent() || self.edge_revealed)
    }

    pub(super) fn panel_visible(&self) -> bool {
        if self.fullscreen.is_some() || self.splash.is_some() || self.attachment.is_none() {
            return false;
        }
        // Keep the panel available until a pending link is dropped, including
        // after releasing the leader with auto-hidden bars.
        if self.integrated_panel() && (self.panel_notice().is_some() || self.space.wire.is_some()) {
            return true;
        }
        if self.space.snapshots.is_some() {
            return false;
        }
        match self.bar.visibility {
            BarVisibility::Always => true,
            BarVisibility::Hidden => false,
            BarVisibility::Leader => {
                self.leader_pressed_at.is_some() || self.bar_animation.status.target
            }
            BarVisibility::Auto => {
                self.edge_revealed
                    || self.bar_animation.status.target
                    || self.minimap_deadline().is_some_and(|t| Instant::now() >= t)
            }
        }
    }

    pub(super) fn panel_height(&self) -> i32 {
        if self.bar.visibility == BarVisibility::Hidden || self.fullscreen.is_some() {
            return 0;
        }
        self.configured_panel_height()
    }

    pub(super) fn configured_panel_height(&self) -> i32 {
        if let Some(cfg) = &self.bar.panel {
            let scale = self
                .output
                .as_ref()
                .map_or(1., |o| o.current_scale().fractional_scale());
            return (f64::from(cfg.theme.height) * scale).round() as i32;
        }
        self.terminal_renderer
            .as_ref()
            .map_or(0, |r| r.tab_cell_height() as i32)
    }

    pub(super) fn update_bar_edge(&mut self, y: f64) {
        if self.bar.visibility != BarVisibility::Auto {
            return;
        }
        let scale = self
            .output
            .as_ref()
            .map_or(1., |o| o.current_scale().fractional_scale());
        let distance = match self.bar.position {
            BarPosition::Top => y * scale,
            BarPosition::Bottom => f64::from(self.output_size.1) - y * scale,
        };
        let visible = distance
            <= if self.edge_revealed {
                f64::from(self.panel_height()) + 2.
            } else {
                2. * scale
            };
        if visible != self.edge_revealed {
            self.edge_revealed = visible;
            if !self.bar.layer() {
                self.queue_terminal_redraw();
            }
            self.request_redraw();
        }
    }

    pub(crate) fn minimap_opacity(&self) -> f32 {
        self.bar_animation.minimap.value(Instant::now())
    }

    pub(super) fn animate_bar(&mut self, now: Instant) {
        let visible = self.minimap_deadline().is_some_and(|start| start <= now);
        let duration = self.bar_duration(visible).min(Duration::from_millis(120));
        let map = &mut self.bar_animation.minimap;
        let changed = map.set(visible, now, duration);
        let fading = map.tick(now);
        let tabs = self.bar_animation.tabs.tick(now);
        let status = self.bar_animation.status.tick(now);
        let tab_notice = self.tab_notice.is_some_and(|started| {
            let elapsed = now.saturating_duration_since(started);
            if self.animations.enabled {
                elapsed < Duration::from_millis(160) || elapsed >= Duration::from_millis(1400)
            } else {
                elapsed >= Duration::from_millis(1800)
            }
        });
        if self.tab_notice.is_some_and(|started| {
            now.saturating_duration_since(started) >= Duration::from_millis(1800)
        }) {
            self.tab_notice = None;
        }
        let status_ready = self.bar_status_requested()
            && self
                .status_ready_at
                .is_some_and(|ready| now.saturating_duration_since(ready) < self.animations.bar_in);
        if changed || fading || tabs || status || status_ready || tab_notice {
            self.request_redraw();
        }
    }

    pub(crate) fn animated_notice_y(&self, height: usize, opacity: f32) -> f64 {
        let y = self.animated_bar_y(height, opacity);
        if self.bar.layer() && self.panel_visible() {
            let inset = f64::from(self.panel_height());
            match self.bar.position {
                BarPosition::Top => y + inset,
                BarPosition::Bottom => y - inset,
            }
        } else {
            y
        }
    }

    /// Animate the overlay from its configured physical screen edge.
    pub(crate) fn animated_bar_y(&self, height: usize, opacity: f32) -> f64 {
        let offset = height as f64 * f64::from(1.0 - opacity.clamp(0.0, 1.0));
        match self.bar.position {
            crate::config::BarPosition::Top => self.bar_y(height) - offset,
            crate::config::BarPosition::Bottom => self.bar_y(height) + offset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Fade;
    use std::time::{Duration, Instant};

    const FADE_IN: Duration = Duration::from_millis(180);

    #[test]
    fn zero_duration_updates_the_overlay_without_scheduling_frames() {
        let now = Instant::now();
        let mut fade = Fade::default();
        for visible in [true, false] {
            assert!(fade.set(visible, now, Duration::ZERO));
            assert_eq!(fade.value(now), if visible { 1.0 } else { 0.0 });
            assert!(!fade.tick(now));
        }
    }

    #[test]
    fn reversing_a_fade_keeps_its_current_value() {
        let start = Instant::now();
        let mut fade = Fade::default();
        fade.set(true, start, FADE_IN);
        let midway = start + FADE_IN / 2;
        let before = fade.value(midway);
        fade.set(false, midway, Duration::from_millis(200));
        assert!((fade.value(midway) - before).abs() < f32::EPSILON);
        assert!(fade.value(midway + FADE_IN / 2) < before);
    }

    #[test]
    fn notice_visibility_tracks_tabs_but_pane_mode_notice_stays_visible() {
        let start = Instant::now();
        let later = start + Duration::from_secs(3);
        assert_eq!(
            super::super::notice_overlay_opacity(start, later, false, 1.0),
            1.0
        );
        assert_eq!(
            super::super::notice_overlay_opacity(start, later, false, 0.4),
            0.4
        );
        assert_eq!(
            super::super::notice_overlay_opacity(start, later, false, 0.0),
            0.0
        );
        assert_eq!(
            super::super::notice_overlay_opacity(start, later, true, 0.0),
            1.0
        );
    }
}
