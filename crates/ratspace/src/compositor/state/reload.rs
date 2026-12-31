//! Apply a complete set of settings to the running desktop, keeping the PTYs,
//! Wayland seat, component processes and viewer connection intact.
use super::{Config, PaneStyle, State, TerminalRenderer, bar, compositor_input};
use crate::notifications::appearance::Kind;
use crate::output::wallpaper::Wallpapers;
use anyhow::{Context, Result};
use smithay::reexports::calloop::LoopHandle;
use std::time::Duration;

/// Prepare fallible file I/O on the API worker before changing the live desktop.
pub(crate) struct Reload {
    config: Config,
    wallpapers: Wallpapers,
}

impl Reload {
    pub(crate) fn load() -> Result<Self> {
        let config = Config::load()?;
        let mut wallpapers = Wallpapers::new(&config.theme);
        wallpapers.load()?;
        Ok(Self { config, wallpapers })
    }

    pub(crate) fn history_entries(&self) -> usize {
        self.config.clipboard.history_entries
    }
}

impl State {
    pub(super) fn reload_display_settings(&mut self) -> Result<()> {
        let config = crate::Config::load()?;
        let bindings = compositor_input::Bindings::resolve(&config.bindings)?;
        if let Some(reload) = &self.tty_pointer {
            reload(&config.pointer)?;
        }
        self.reload_keymap(&config.keyboard)?;
        self.system_keys.cancel_repeat();
        self.keyboard_repeat_rate = config.keyboard.repeat_rate.max(0);
        self.keyboard_repeat_delay =
            Duration::from_millis(config.keyboard.repeat_delay.max(0) as u64);
        self.bindings = bindings;
        #[cfg(feature = "lock")]
        self.locker.configure(config.spacelock)?;
        self.request_redraw();
        Ok(())
    }

    // The viewer resolves passwords locally, using the same keymap as the session.
    pub(super) fn reload_keymap(&mut self, settings: &crate::config::KeyboardConfig) -> Result<()> {
        // A new keymap resets Caps Lock, so skip it on unrelated edits.
        let keyboard_changed =
            settings.layout != self.keyboard_layout || settings.options != self.keyboard_options;
        if keyboard_changed && let Some(keyboard) = self.seat.get_keyboard() {
            let locks = keyboard.modifier_state();
            keyboard
                .set_xkb_config(self, super::xkb_config(settings))
                .with_context(|| {
                    format!(
                        "load keyboard layout {:?} with options {:?}",
                        settings.layout, settings.options
                    )
                })?;
            self.compose.reset();
            self.keyboard_layout.clone_from(&settings.layout);
            self.keyboard_options.clone_from(&settings.options);
            // A new keymap resets the locks, but the viewer and its LEDs keep theirs.
            let mut mods = keyboard.modifier_state();
            mods.caps_lock = locks.caps_lock;
            mods.num_lock = locks.num_lock;
            keyboard.set_modifier_state(mods);
            #[cfg(feature = "lock")]
            self.locker.clear_password();
            self.sync_client_modifiers();
        }
        Ok(())
    }

    pub(super) fn reload_config(
        &mut self,
        Reload {
            mut config,
            mut wallpapers,
        }: Reload,
        handle: &LoopHandle<'static, Self>,
    ) -> Result<()> {
        // Resolve every fallible setting before replacing any live state.
        let bindings = compositor_input::Bindings::resolve(&config.bindings)?;
        let pane_style = PaneStyle::new(&config.compositor.style)?;
        let appearance = crate::portals::Appearance::from_config(&config);
        let old = self
            .terminal_renderer
            .as_ref()
            .context("missing renderer")?;
        let resized = old.default_font_size() != config.font.size;
        let (width, height) = self.output_size;
        let renderer = if old.matches_config(&config, pane_style)? {
            None
        } else {
            let mut renderer = TerminalRenderer::new(width, height, &config, pane_style)?;
            // Space uses its grid font for camera zoom. Keep its world coordinates
            // and any interactive font adjustments across unrelated edits.
            if (self.space.visible || !resized) && old.font_size() != config.font.size {
                renderer.set_space_font_size(old.font_size())?;
            }
            if let Some(splash) = &self.splash {
                renderer.start_splash(width, height, splash.logo_step, splash.star_tick)?;
            }
            Some(renderer)
        };

        let bar_changed = config.bar != self.bar;
        let provider = if bar_changed && self.attachment.is_some() {
            bar::Source::start(handle, &self.host, &config.bar)?
        } else {
            None
        };
        self.reload_keymap(&config.keyboard)?;
        if let Some(reload) = &self.tty_pointer {
            reload(&config.pointer)?;
        } else {
            self.reload_viewer_settings()?;
        }
        if self.detached() {
            wallpapers.unload();
        }
        self.wallpapers = wallpapers;
        if bar_changed {
            self.update_widgets(vec![]);
            self.status_provider = provider;
            self.status_blocks.clear();
            self.status_ready_at = None;
            self.bar = config.bar;
            self.edge_revealed = false;
        }

        // These values identify this particular running host, even if a new
        // configuration overrides or removes the rest of the environment.
        for key in ["RATSPACE_BIN", "RATSPACE_SOCKET"] {
            if let Some(value) = self.host.environment.remove(key) {
                config.env.insert(key.into(), value);
            }
        }
        self.host.environment = config.env;
        self.voice = config.voice;
        self.host.components = config.components;
        self.window_groups = config.window_groups;
        self.max_fps = config.output.max_fps;
        self.detach_on_close = config.compositor.detach_on_close;
        self.bindings = bindings;
        if let Some(mux) = &mut self.multiplexer {
            let retry = self
                .bindings
                .multiplexer
                .shortcut(crate::multiplexer::MultiplexerAction::ReconnectRemote);
            for pane in mux.panes_mut() {
                if let Some(remote) = pane.remote_mut() {
                    remote.update_retry_key(retry.as_deref());
                }
            }
        }
        self.touchpad_scroll_speed = config.pointer.touchpad_scroll_speed;
        let hover_focus = config.pointer.hover_focus;
        if !hover_focus {
            self.pending_hover = None;
        } else if let Some(pending) = &mut self.pending_hover {
            pending.deadline =
                pending.entered_at + Duration::from_millis(config.pointer.hover_focus_delay_ms);
        }
        self.hover_focus_enabled = hover_focus;
        self.hover_focus_delay_ms = config.pointer.hover_focus_delay_ms;
        self.cast.set_pointer(&config.pointer);
        self.terminal_scroll = Default::default();
        self.shell_key_repeat = None;
        self.pane_repeat = None;
        self.keyboard_repeat_delay =
            Duration::from_millis(config.keyboard.repeat_delay.max(0) as u64);
        self.keyboard_repeat_rate = config.keyboard.repeat_rate.max(0);
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.change_repeat_info(
                self.keyboard_repeat_rate,
                config.keyboard.repeat_delay.max(0),
            );
        }

        self.set_leader_down(false);
        self.bar_key = None;
        self.leader_pressed_at = None;
        self.bar_animation = bar::BarAnimation::default();
        self.star_interval = config.theme.space.interval();
        let animations = config.compositor.animations;
        let renderer_changed = renderer.is_some();
        if let Some(renderer) = renderer {
            self.pane_style = pane_style;
            if self.space.visible && resized {
                self.space.mux_font_size = config.font.size;
            }
            self.terminal_renderer = Some(renderer);
        } else if let Some(current) = &mut self.terminal_renderer {
            current.pane_alpha = config.theme.pane_alpha();
            if self.animations.transfer != animations.transfer {
                current.transfers = super::super::transfers::Transfers::new(animations.transfer);
            }
        }
        if renderer_changed || self.animations != animations {
            self.animations = animations;
            self.window_fade = None;
            self.pane_animations.clear();
            self.pending_pane_geometry = None;
            self.floating_exit = None;
            self.tab_transition = None;
            self.fullscreen_zoom = None;
            // Complete the transition on the new renderer so exiting Space
            // restores the correct grid even if the font changed too.
            self.finish_space_animations()?;
        }
        self.alerts.stop();
        self.inbox.configure(config.notifications);
        self.update_portal_appearance(appearance);
        self.update_file_chooser(config.compositor.file_chooser);
        if renderer_changed || bar_changed {
            self.resize_terminal()?;
            self.schedule_save();
        } else {
            self.redraw_terminal()?;
            self.display_handle.flush_clients()?;
        }
        self.notify(Kind::Success, "Config reloaded", "", None);
        Ok(())
    }
}
