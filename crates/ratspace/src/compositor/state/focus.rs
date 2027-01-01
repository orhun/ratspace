//! Keyboard routing and focus transitions between pane shells and app surfaces.

use anyhow::Result;
use smithay::{
    backend::input::{KeyState, Keycode},
    input::keyboard::FilterResult,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::SERIAL_COUNTER,
};

use crate::{
    compositor::input as compositor_input,
    multiplexer::{Multiplexer, MultiplexerAction, PaneId, SplitAxis},
    notifications::appearance::Kind,
    terminal::input,
};

use super::{PaneMode, State, panes::Split};

impl State {
    pub(super) fn splash_action(&mut self, key: crossterm::event::KeyCode) {
        use crossterm::event::KeyCode;
        match key {
            KeyCode::Enter if self.idle() => {
                if !self.remote_shortcut(MultiplexerAction::SpawnTerminal, None)
                    && let Err(error) = self.spawn_tab(None, None)
                {
                    self.stop_with_error(error);
                }
            }
            KeyCode::Enter => self.dismiss_splash(),
            KeyCode::Char('c') => {
                if let Err(error) = self.open_splash_config() {
                    eprintln!("ratspace: open configuration: {error:#}");
                }
            }
            KeyCode::Char('o') => {
                if let Err(error) = self.open_splash_picker() {
                    eprintln!("ratspace: open session picker: {error:#}");
                }
            }
            KeyCode::Char('q') => self.quit_session(),
            _ => {}
        }
    }

    pub(super) fn focused_pane_id(&self) -> Option<PaneId> {
        if self.app_focus.is_some() || self.layer_focus.is_some() {
            return None;
        }
        let mux = self.multiplexer.as_ref()?;
        let id = mux.active_pane_id();
        if self.space.visible && self.space.focus != Some(super::space::Target::Terminal(id)) {
            return None;
        }
        mux.pane(id)?.is_open().then_some(id)
    }

    pub(super) fn fold_component(&mut self, id: PaneId, fold: bool) -> Result<()> {
        if self.focused_pane_id() != Some(id) {
            return Ok(());
        }
        if !self
            .multiplexer
            .as_ref()
            .and_then(|m| m.pane(id))
            .is_some_and(|p| p.data_scope().is_some() && p.collapsed != fold)
        {
            return Ok(());
        }
        self.exit_fullscreen()?;
        let Some(pane) = self.multiplexer.as_mut().and_then(|m| m.pane_mut(id)) else {
            return Ok(());
        };
        pane.collapsed = fold;
        if fold {
            self.space.collapsed.insert(id);
        } else {
            self.space.collapsed.remove(&id);
        }
        self.pane_animations.clear();
        self.resize_terminal()?;
        self.request_redraw();
        Ok(())
    }

    /// Deliver both initial and repeated keys through the same focus checks.
    pub(super) fn send_pane_key(
        &mut self,
        event: crossterm::event::KeyEvent,
    ) -> Result<Option<PaneId>> {
        let Some(id) = self.focused_pane_id() else {
            return Ok(None);
        };
        let Some(pane) = self
            .multiplexer
            .as_mut()
            .and_then(Multiplexer::active_pane_mut)
        else {
            return Ok(None);
        };
        if let Some(r) = pane.remote_mut().filter(|r| r.confirm) {
            use crossterm::event::KeyCode;
            match event.code {
                KeyCode::Char('c') => {
                    if let Some(s) = &r.sender {
                        let _ = s.close(r.id);
                    }
                }
                KeyCode::Char('r') => {
                    self.finish_close_pane(id)?;
                    return Ok(None);
                }
                KeyCode::Esc => {}
                _ => return Ok(None),
            }
            r.confirm = false;
            r.fit();
            self.queue_terminal_redraw();
            return Ok(None);
        }
        if pane.collapsed {
            if event.modifiers.is_empty() && event.code == crossterm::event::KeyCode::Char('e') {
                self.fold_component(id, false)?;
            }
            return Ok(None);
        }
        if event.modifiers.is_empty()
            && event.code == crossterm::event::KeyCode::Char('c')
            && pane.data_scope().is_some()
            && !matches!(
                pane.component_name(),
                Some(
                    "watcher"
                        | "runner"
                        | "prompt-builder"
                        | "remotes"
                        | "sessions"
                        | "snapshots"
                        | "picker"
                        | "clipboard"
                        | "emoji"
                        | "voice"
                )
            )
        {
            self.fold_component(id, true)?;
            return Ok(None);
        }
        if pane.remote().is_some()
            && pane.component_name() == Some("explorer")
            && crate::components::explorer::terminal_key(&event)
        {
            if let Err(error) = self.open_imported_explorer_shell(id) {
                self.notify(
                    Kind::Warning,
                    "Remote terminal unavailable",
                    error.to_string(),
                    Some(id),
                );
            }
            return Ok(None);
        }
        if let Some(r) = pane.remote_mut()
            && r.hold_review_key(event)
        {
            return Ok(None);
        }
        if let Some(terminal) = pane.terminal_mut() {
            if let Some(action) = terminal.vi_key(event) {
                use crate::terminal::vi::Action;
                let repeat = matches!(action, Action::Repeat);
                match action {
                    Action::Exit => {
                        if let Some(r) = pane.remote_mut() {
                            r.end_review();
                        }
                    }
                    Action::Copy => self.copy_selection(),
                    Action::Open(uri) => self.host.open_web_link(id, &uri),
                    _ => {}
                }
                self.queue_terminal_redraw();
                return Ok(repeat.then_some(id));
            }
            let Some(bytes) = input::encode_key(event, terminal) else {
                return Ok(None);
            };
            let scrolled = terminal.scroll_to_bottom();
            pane.write_to_shell(&bytes)?;
            if scrolled {
                self.redraw_terminal()?;
                self.request_redraw();
            }
        } else {
            pane.component_event(crossterm::event::Event::Key(event));
        }
        Ok(Some(id))
    }

    fn cycle_pane_focus(&mut self, direction: isize) -> Result<()> {
        let Some(mux) = &self.multiplexer else {
            return Ok(());
        };
        let Some(id) = mux.adjacent_pane(direction, self.space.visible, |id| {
            self.closing_panes.contains(&id)
        }) else {
            return Ok(());
        };

        if self.space.visible {
            use super::space::Target;
            let target = self
                .focused_window_for_pane(id)
                .map(Target::App)
                .unwrap_or(Target::Terminal(id));
            self.raise_space_pane(&target);
            self.space.selected = Some(target.clone());
            self.space_focus(Some(target));
            self.follow_space_pane();
        } else {
            return self.focus_layout_pane(id);
        }
        self.redraw_terminal()?;
        self.request_redraw();
        Ok(())
    }

    /// Follow the layout in tiled mode and the actual pane geometry in Space.
    fn focus_pane_in_direction(&mut self, axis: SplitAxis, delta: i16) -> Result<()> {
        if self.space.visible {
            if let Some(id) = self.space_neighbor(axis, delta) {
                let app = self.visible_app(id).cloned();
                self.api_focus_target(id, app)
                    .map_err(|e| anyhow::anyhow!(e.message))?;
            }
            return Ok(());
        }
        let Some(mux) = &self.multiplexer else {
            return Ok(());
        };
        let area = self.work_area();
        let skip = |id| {
            self.closing_panes.contains(&id) || mux.pane(id).is_none_or(|pane| !pane.is_open())
        };
        match mux.pane_in_direction(area, axis, delta, skip) {
            Some(id) => self.focus_layout_pane(id),
            None => Ok(()),
        }
    }

    /// Focus a pane of the active tab and the app it shows, outside Space.
    pub(super) fn focus_layout_pane(&mut self, id: PaneId) -> Result<()> {
        let Some(mux) = &self.multiplexer else {
            return Ok(());
        };
        if id == mux.active_pane_id() {
            return Ok(());
        }
        let scrolling = mux.layout_mode() == crate::multiplexer::LayoutMode::Scrolling;
        if scrolling {
            self.begin_pane_animation();
        }
        self.multiplexer.as_mut().unwrap().focus_pane(id);
        if scrolling {
            self.finish_pane_animation();
            self.resize_terminal()?;
        }
        let surface = self.focused_window_for_active_pane();
        if self.app_focus != surface {
            self.set_app_focus(surface);
        }
        self.redraw_terminal()?;
        self.request_redraw();
        Ok(())
    }

    /// Returns the most recently created app surface assigned to the active pane.
    fn focused_window_in_active_pane(&self) -> Option<WlSurface> {
        let active_pane = self.multiplexer.as_ref()?.active_pane_id();
        self.window_panes
            .iter()
            .rev()
            .find_map(|(surface, pane)| (*pane == active_pane).then(|| surface.clone()))
    }

    /// Toggles keyboard focus between the active pane's app and its shell.
    fn toggle_terminal_focus(&mut self) -> Result<()> {
        if let Some(surface) = self
            .app_focus
            .as_ref()
            .map(|surface| self.app_root_surface(surface))
        {
            if let Some(pane) = self.window_pane_id(&surface) {
                self.begin_window_fade(surface, pane, 1.0);
                self.terminal_visible_panes.insert(pane);
            }
            self.set_app_focus(None);
        } else if let Some(surface) = self.focused_window_in_active_pane() {
            if let Some(pane) = self.window_pane_id(&surface) {
                self.begin_window_fade(surface.clone(), pane, 0.0);
                self.terminal_visible_panes.remove(&pane);
            }
            self.set_app_focus(Some(surface));
        } else {
            return Ok(());
        }
        self.redraw_terminal()?;
        self.request_redraw();
        Ok(())
    }

    /// Routes keyboard events to the focused Wayland app or the shell.
    pub(crate) fn process_input_event<I: smithay::backend::input::InputBackend>(
        &mut self,
        event: smithay::backend::input::InputEvent<I>,
    ) {
        use smithay::backend::input::{InputEvent, KeyboardKeyEvent};
        if matches!(&event, InputEvent::Keyboard { event } if event.state() == KeyState::Pressed) {
            self.sync_host_caps_lock();
        }
        self.track_mouse(&event);
        let _ = self.process_input_event_inner(event, false);
        // Pointer events can return early from the dispatcher without a redraw.
        let _ = self.display_handle.flush_clients();
    }

    /// Routes TTY keyboard events and returns a requested virtual terminal switch.
    #[cfg(feature = "tty")]
    pub(crate) fn process_tty_input_event(
        &mut self,
        event: smithay::backend::input::InputEvent<
            smithay::backend::libinput::LibinputInputBackend,
        >,
    ) -> Option<u8> {
        use smithay::{backend::input::InputEvent, reexports::input::DeviceCapability};

        use crate::session::wire::Touch;
        #[cfg(feature = "lock")]
        if self.intercept_locked_input(&event) {
            return None;
        }
        if let Some(touch) = Touch::capture(&event, || None) {
            self.touch_input(touch, true);
            return None;
        }
        if let InputEvent::DeviceAdded { device } = &event
            && device.has_capability(DeviceCapability::Touch)
        {
            self.touch_input(Touch::Available, true);
        }
        match event {
            InputEvent::DeviceAdded { mut device }
                if device.has_capability(DeviceCapability::Keyboard) =>
            {
                if let Some(keyboard) = self.seat.get_keyboard() {
                    device.led_update(keyboard.led_state().into());
                }
                self.keyboards.push(device);
                return None;
            }
            InputEvent::DeviceRemoved { device } => {
                if device.has_capability(DeviceCapability::Touch) {
                    self.touch_input(Touch::Cancel, true);
                }
                self.keyboards.retain(|keyboard| *keyboard != device);
                return None;
            }
            _ => {}
        }
        self.track_mouse(&event);
        let vt_switch = self.process_input_event_inner(event, true);
        let _ = self.display_handle.flush_clients();
        vt_switch
    }

    // Check physical input before dispatch. Touch taps synthesize pointer
    // motion in the inner dispatcher and must keep the touch cursor.
    fn track_mouse<I: smithay::backend::input::InputBackend>(
        &mut self,
        event: &smithay::backend::input::InputEvent<I>,
    ) {
        use smithay::backend::input::InputEvent;
        if self.touchscreen.cursor_active
            && matches!(
                event,
                InputEvent::PointerMotion { .. } | InputEvent::PointerMotionAbsolute { .. }
            )
        {
            self.touchscreen.cursor_active = false;
            self.request_redraw();
        }
    }

    pub(super) fn process_input_event_inner<I: smithay::backend::input::InputBackend>(
        &mut self,
        event: smithay::backend::input::InputEvent<I>,
        allow_vt_switch: bool,
    ) -> Option<u8> {
        use smithay::backend::input::{
            ButtonState, Event, InputEvent, KeyboardKeyEvent, PointerButtonEvent,
        };

        if self.viewer.is_some() {
            if let InputEvent::Keyboard { event } = event {
                return self.process_key(
                    event.key_code(),
                    event.state(),
                    event.time() as u32,
                    allow_vt_switch,
                );
            }
            self.forward_pointer(event);
            return None;
        }
        if self.gravity.is_some() && !matches!(&event, InputEvent::Keyboard { .. }) {
            self.gravity_input(event);
            return None;
        }
        if self.space.tour.is_some()
            && (matches!(&event,InputEvent::PointerButton{event} if event.state()==ButtonState::Pressed)
                || matches!(
                    &event,
                    InputEvent::PointerAxis { .. } | InputEvent::GesturePinchBegin { .. }
                ))
        {
            self.stop_tour(false);
        }
        if self.splash.is_some() {
            if let InputEvent::PointerButton { event: button } = &event
                && button.state() == ButtonState::Pressed
            {
                if button.button_code() == 0x110
                    && let Some(key) = self
                        .pointer_location
                        .and_then(|point| self.splash_key_at(point))
                {
                    self.splash_action(key);
                    return None;
                }
                if !self.idle() {
                    self.dismiss_splash();
                }
            }
            if self.idle()
                && !matches!(
                    &event,
                    InputEvent::Keyboard { .. }
                        | InputEvent::PointerMotion { .. }
                        | InputEvent::PointerMotionAbsolute { .. }
                )
            {
                return None;
            }
        }

        if matches!(&event, InputEvent::PointerButton { event }
            if event.button_code() == 0x110 && event.state() == ButtonState::Released)
            && self.finish_selection()
        {
            return None;
        }
        let event = self.process_overlay_pointer(event)?;
        let event = self.process_layer_pointer(event)?;
        let event = if self.space.visible && self.fullscreen.is_none() {
            self.process_space_pointer(event)?
        } else {
            event
        };
        let event = self.process_pointer(event)?;
        let InputEvent::Keyboard { event, .. } = event else {
            return None;
        };
        self.process_key(
            event.key_code(),
            event.state(),
            Event::time(&event) as u32,
            allow_vt_switch,
        )
    }

    pub(super) fn process_key(
        &mut self,
        key_code: Keycode,
        key_state: KeyState,
        time: u32,
        allow_vt_switch: bool,
    ) -> Option<u8> {
        use crossterm::event::KeyCode;

        if self.viewer.is_some() || self.locked() {
            return self.forward_key(key_code, key_state, time, allow_vt_switch);
        }
        let serial = SERIAL_COUNTER.next_serial();
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        // Defer focus changes until Smithay finishes dispatching the key event.
        let mut component = None;
        let mut popup = None;
        let mut command = None;
        let mut binding_action = None;
        let mut vt_switch = None;
        let mut splash_key = None;
        let mut navigation_key = None;
        let mut snapshot_key = None;
        let before = keyboard.modifier_state();
        let mut link_modifier_changed = false;
        keyboard.input::<(), _>(
            self,
            key_code,
            key_state,
            serial,
            time,
            |state, modifiers, sym| {
                link_modifier_changed =
                    (before.shift || before.ctrl) != (modifiers.shift || modifiers.ctrl);
                let held = compositor_input::held_modifiers(modifiers);
                let down = held.contains(state.bindings.multiplexer.leader);
                let was_down = state.leader_pressed_at.is_some();
                if key_state == KeyState::Released
                    && state.bar_key.is_some_and(|(key, _)| key == key_code)
                {
                    state.bar_key = None;
                }
                let mut bar_key_pressed = false;
                if key_state == KeyState::Pressed {
                    let key = sym
                        .raw_latin_sym_or_raw_current_sym()
                        .and_then(compositor_input::crossterm_key);
                    if let Some(binding) = state.bindings.multiplexer.keys.iter().find(|binding| {
                        binding.action == MultiplexerAction::ShowBar
                            && compositor_input::key_modifier(binding.key).is_none()
                            && Some(binding.key) == key
                            && held.contains(binding.modifiers)
                    }) {
                        state.bar_key = Some((key_code, binding.modifiers));
                        bar_key_pressed = true;
                    }
                }
                let show_status = state.bindings.multiplexer.keys.iter().any(|binding| {
                    binding.action == MultiplexerAction::ShowBar
                        && compositor_input::key_modifier(binding.key)
                            .is_some_and(|modifier| held.contains(binding.modifiers | modifier))
                }) || state
                    .bar_key
                    .is_some_and(|(_, required)| held.contains(required));
                let leader_changed = down != was_down;
                let status_changed = state.set_bar_status(show_status);
                if leader_changed {
                    state.set_leader_down(down);
                }
                if leader_changed || status_changed {
                    if let Err(error) = state.redraw_terminal() {
                        state.stop_with_error(error);
                    }
                    state.request_redraw();
                }
                // Re-resolve the held key when Shift or a lock changes mid-repeat.
                let symbol = sym.modified_sym();
                let event_for = |symbol| {
                    let key = compositor_input::crossterm_key(symbol)?;
                    let mut event = crossterm::event::KeyEvent::new(key, held);
                    event.state.set(
                        crossterm::event::KeyEventState::CAPS_LOCK,
                        modifiers.caps_lock,
                    );
                    Some(event)
                };
                if symbol.is_modifier_key()
                    && let Some(repeat) = &mut state.shell_key_repeat
                {
                    let event = keyboard.with_pressed_keysyms(|keys| {
                        keys.into_iter()
                            .find(|key| key.raw_code() == repeat.key_code)
                            .and_then(|key| event_for(key.modified_sym()))
                    });
                    if let Some(event) = event {
                        repeat.event = event;
                    } else {
                        state.shell_key_repeat = None;
                    }
                }
                if key_state == KeyState::Released {
                    if state
                        .pane_repeat
                        .as_ref()
                        .is_some_and(|repeat| repeat.key_code == key_code)
                    {
                        state.pane_repeat = None;
                    }
                    if state
                        .shell_key_repeat
                        .as_ref()
                        .is_some_and(|repeat| repeat.key_code == key_code)
                    {
                        state.shell_key_repeat = None;
                    }
                    // Pair releases with the original press, even if a shortcut
                    // changed the input mode or keyboard focus in between.
                    return if state.forwarded_keys.remove(&key_code) {
                        FilterResult::Forward
                    } else {
                        if symbol.is_modifier_key() {
                            state.sync_client_modifiers();
                        }
                        FilterResult::Intercept(())
                    };
                }
                if state.space.tour.is_some() && !symbol.is_modifier_key() {
                    let toggle = sym
                        .raw_latin_sym_or_raw_current_sym()
                        .and_then(compositor_input::crossterm_key)
                        .is_some_and(|key| {
                            state.bindings.space.keys.iter().any(|b| {
                                b.action == MultiplexerAction::ToggleTour
                                    && b.key == key
                                    && b.modifiers == held
                            })
                        });
                    let restore = toggle || symbol == smithay::input::keyboard::Keysym::Escape;
                    state.stop_tour(restore);
                    if restore {
                        return FilterResult::Intercept(());
                    }
                }
                if state.jump.is_some() || state.space.bookmark_menu.is_some() {
                    navigation_key = if state.space.bookmark_menu.is_some() {
                        compositor_input::crossterm_key(symbol)
                    } else {
                        sym.raw_latin_sym_or_raw_current_sym()
                            .and_then(compositor_input::crossterm_key)
                    };
                    return FilterResult::Intercept(());
                }
                if (held.is_empty() && state.wire_key(symbol))
                    || (symbol == smithay::input::keyboard::Keysym::Escape
                        && (state.cancel_dictation()
                            || state.cancel_link()
                            || state.clear_marquee()))
                    || (held.is_empty()
                        && symbol == smithay::input::keyboard::Keysym::Delete
                        && state.delete_link())
                {
                    return FilterResult::Intercept(());
                }
                if bar_key_pressed {
                    state.shell_key_repeat = None;
                    return FilterResult::Intercept(());
                }
                if allow_vt_switch
                    && let Some(vt) = compositor_input::vt_switch_target(
                        sym.raw_latin_sym_or_raw_current_sym(),
                        modifiers.ctrl,
                        modifiers.alt,
                    )
                {
                    vt_switch = Some(vt);
                    return FilterResult::Intercept(());
                }
                if state.gravity.is_some() {
                    let key = sym
                        .raw_latin_sym_or_raw_current_sym()
                        .and_then(compositor_input::crossterm_key);
                    if key == Some(KeyCode::Esc) {
                        binding_action = Some(MultiplexerAction::ZeroGravity);
                    } else if let Some(b) = state.bindings.multiplexer.keys.iter().find(|b| {
                        Some(b.key) == key
                            && b.modifiers == held
                            && matches!(
                                b.action,
                                MultiplexerAction::ZeroGravity
                                    | MultiplexerAction::LockScreen
                                    | MultiplexerAction::Detach
                            )
                    }) {
                        binding_action = Some(b.action);
                    }
                    return FilterResult::Intercept(());
                }
                // Keep desktop shortcuts available on the splash and in modal tools.
                if state.attachment.is_some()
                    && let Some(key) = sym
                        .raw_latin_sym_or_raw_current_sym()
                        .and_then(compositor_input::crossterm_key)
                    && let Some(binding) = state.bindings.multiplexer.keys.iter().find(|b| {
                        b.key == key
                            && b.modifiers == held
                            && (matches!(
                                b.action,
                                MultiplexerAction::Detach | MultiplexerAction::ReconnectRemote
                            ) || ((state.splash.is_some() || state.pane_mode.is_some())
                                && b.action.is_screenshot()))
                    })
                {
                    state.shell_key_repeat = None;
                    binding_action = Some(binding.action);
                    return FilterResult::Intercept(());
                }
                if state.space.snapshots.is_some() {
                    let toggle = sym
                        .raw_latin_sym_or_raw_current_sym()
                        .and_then(compositor_input::crossterm_key)
                        .is_some_and(|key| {
                            state.bindings.space.keys.iter().any(|b| {
                                b.action == MultiplexerAction::Snapshots
                                    && b.key == key
                                    && b.modifiers == held
                            })
                        });
                    snapshot_key = if toggle {
                        Some(KeyCode::Esc)
                    } else {
                        compositor_input::crossterm_key(symbol)
                    };
                    return FilterResult::Intercept(());
                }
                if state.splash.is_some() {
                    let key = sym
                        .raw_latin_sym_or_raw_current_sym()
                        .and_then(compositor_input::crossterm_key);
                    splash_key = key.filter(|key| {
                        held.is_empty()
                            && matches!(key, KeyCode::Enter | KeyCode::Char('c' | 'o' | 'q'))
                    });
                    if state.idle()
                        && state.bindings.multiplexer.keys.iter().any(|b| {
                            use MultiplexerAction::*;
                            Some(b.key) == key
                                && b.modifiers == held
                                && matches!(
                                    b.action,
                                    SpawnTerminal | NewPane | NewPaneHome | NewTab | NewTabHome
                                )
                        })
                    {
                        splash_key = Some(KeyCode::Enter);
                    }
                    if splash_key.is_some() || state.idle() {
                        return FilterResult::Intercept(());
                    }
                    // The startup shell is already running. Let other keys reach it.
                    state.dismiss_splash();
                }
                // A nested desktop would run its own leader overlay on the raw
                // press. Keep the modifier mask for ordinary client shortcuts.
                if symbol.is_modifier_key() && down && leader_changed {
                    state.sync_client_modifiers();
                    return FilterResult::Intercept(());
                }
                if symbol.is_modifier_key() || state.exclusive_layer().is_some() {
                    state.forwarded_keys.insert(key_code);
                    return FilterResult::Forward;
                }
                let key_event = event_for(symbol);
                let action = key_event.as_ref().and_then(|event| {
                    let binding_sym = sym.raw_latin_sym_or_raw_current_sym()?;
                    let binding_key = compositor_input::crossterm_key(binding_sym)?;
                    let (canvas, shortcuts) =
                        state.bindings.space.keys.split_at(if state.space.visible {
                            state.bindings.space.keys.len()
                        } else {
                            0
                        });
                    // A custom tile shortcut (e.g. Super+S to split) wins
                    // before falling back to commands that open the overview.
                    let bindings = canvas.iter().chain(&state.bindings.multiplexer.keys).chain(
                        shortcuts.iter().filter(|b| {
                            matches!(
                                b.action,
                                MultiplexerAction::ZoomOut
                                    | MultiplexerAction::ConnectPane
                                    | MultiplexerAction::OrganizeSpace
                                    | MultiplexerAction::Snapshots
                            )
                        }),
                    );
                    if let Some(mode) = state.pane_mode {
                        let modal = match mode {
                            PaneMode::Move => &state.bindings.movement,
                            PaneMode::Resize => &state.bindings.resize,
                        };
                        return mode.action(binding_key, event.modifiers, bindings, modal);
                    }
                    bindings
                        .chain(&state.bindings.terminal)
                        .find(|binding| {
                            binding.action != MultiplexerAction::Detach
                                && binding.key == binding_key
                                && binding.modifiers == event.modifiers
                        })
                        .map(|binding| {
                            component = binding.component.clone();
                            popup = binding.popup;
                            command = binding.command.clone();
                            binding.action
                        })
                        .filter(|action| match action {
                            MultiplexerAction::ToggleViMode => state
                                .focused_pane_id()
                                .and_then(|id| state.multiplexer.as_ref()?.pane(id))
                                .is_some_and(|p| p.can_review()),
                            MultiplexerAction::Copy | MultiplexerAction::Paste => {
                                state.focused_pane_id().is_some()
                            }
                            _ => true,
                        })
                });

                if state.keyboard_link_active() && action != Some(MultiplexerAction::ConnectPane) {
                    if action.is_none() {
                        return FilterResult::Intercept(());
                    }
                    state.cancel_link();
                }
                if (state.pane_mode.is_some()
                    || (state.layer_focus.is_none()
                        && state.space.visible
                        && state.space.focus.is_none()))
                    && action.is_none()
                {
                    return FilterResult::Intercept(());
                }
                // Match compositor bindings before routing keys to the focused app or shell.
                if (state.app_focus.is_some() || state.layer_focus.is_some()) && action.is_none() {
                    if state.layer_focus.is_none()
                        && held == crossterm::event::KeyModifiers::CONTROL
                        && sym
                            .raw_latin_sym_or_raw_current_sym()
                            .and_then(compositor_input::crossterm_key)
                            == Some(KeyCode::Char('v'))
                    {
                        state.offer_staged_paste();
                    }
                    state.forwarded_keys.insert(key_code);
                    return FilterResult::Forward;
                }
                if let Some(action) = action {
                    state.shell_key_repeat = None;
                    state.compose.reset();
                    binding_action = Some(action);
                    return FilterResult::Intercept(());
                }
                let Some(resolved) = state.compose.resolve(symbol) else {
                    state.shell_key_repeat = None;
                    return FilterResult::Intercept(());
                };
                if let Some(event) = if resolved == symbol {
                    key_event
                } else {
                    event_for(resolved)
                } {
                    match state.send_pane_key(event) {
                        Ok(Some(pane)) if state.keyboard_repeat_rate > 0 => {
                            state.shell_key_repeat = Some(super::ShellKeyRepeat {
                                pane,
                                key_code,
                                event,
                                next_repeat: std::time::Instant::now()
                                    + state.keyboard_repeat_delay,
                                interval: std::time::Duration::from_secs_f64(
                                    1.0 / f64::from(state.keyboard_repeat_rate),
                                ),
                            });
                        }
                        Err(error) => {
                            state.stop_with_error(error.context("send keyboard input to pane"))
                        }
                        _ => {}
                    }
                }
                FilterResult::Intercept(())
            },
        );

        if link_modifier_changed {
            if self.refresh_link_hover() {
                self.queue_terminal_redraw();
            } else if self.hovered_terminal.is_some() {
                self.request_redraw();
            }
        }
        if let Some(key) = navigation_key {
            if self.space.bookmark_menu.is_some() {
                self.bookmark_key(key);
            } else {
                self.jump_key(key);
            }
            return vt_switch;
        }
        if let Some(key) = snapshot_key {
            self.snapshot_key(key);
            return vt_switch;
        }
        if self.splash.is_some() && binding_action.is_none() {
            if let Some(key) = splash_key {
                self.splash_action(key);
            }
            return vt_switch;
        }
        if binding_action == Some(MultiplexerAction::ZeroGravity) {
            self.toggle_gravity();
            return None;
        }
        if binding_action == Some(MultiplexerAction::Dictate) {
            if let Err(e) = self.toggle_dictation() {
                self.notify(Kind::Warning, "Voice", e.to_string(), None);
            }
            return None;
        }
        if binding_action == Some(MultiplexerAction::ReconnectRemote) {
            self.reconnect_focused_remote();
            return None;
        }
        if let Some(action) = binding_action
            && action.is_screenshot()
        {
            self.screenshot(action);
            return None;
        }
        if let Some(action @ (MultiplexerAction::ToggleViMode | MultiplexerAction::EditScrollback)) =
            binding_action
            && self.remote_review(action == MultiplexerAction::EditScrollback)
        {
            return None;
        }
        if let Some(action) = binding_action
            && self.remote_shortcut(action, component.as_deref())
        {
            return None;
        }
        // A chosen direction is a NewPane along that axis (instead of the pane's longer side).
        let split_axis = match binding_action {
            Some(MultiplexerAction::SplitRight) => Some(SplitAxis::LeftRight),
            Some(MultiplexerAction::SplitDown) => Some(SplitAxis::TopBottom),
            _ => None,
        };
        let binding_action =
            split_axis.map_or(binding_action, |_| Some(MultiplexerAction::NewPane));
        // Both directory choices use the same layout, focus and camera transitions.
        let (binding_action, shell) = match binding_action {
            Some(MultiplexerAction::SpawnTerminal) => (
                Some(MultiplexerAction::NewPane),
                self.shell_in_active_directory(),
            ),
            Some(MultiplexerAction::NewPaneHome) => (Some(MultiplexerAction::NewPane), None),
            Some(MultiplexerAction::NewTabHome) => (Some(MultiplexerAction::NewTab), None),
            Some(MultiplexerAction::NewPane | MultiplexerAction::NewTab) => {
                (binding_action, self.shell_in_active_directory())
            }
            _ => (binding_action, None),
        };
        if self.fullscreen.is_some()
            && let Some(action) = binding_action
            && !matches!(
                action,
                MultiplexerAction::TogglePaneFullscreen
                    | MultiplexerAction::Copy
                    | MultiplexerAction::Paste
                    | MultiplexerAction::ToggleViMode
                    | MultiplexerAction::ShowBar
                    | MultiplexerAction::IncreasePaneFontSize
                    | MultiplexerAction::DecreasePaneFontSize
                    | MultiplexerAction::ResetPaneFontSize
                    | MultiplexerAction::IncreaseFontSize
                    | MultiplexerAction::DecreaseFontSize
                    | MultiplexerAction::ResetFontSize
            )
            && let Err(error) = self.exit_fullscreen()
        {
            self.stop_with_error(error.context("restore pane layout"));
            return None;
        }
        let mut numbered_tab_changed = false;
        let refresh_space = self.space.visible
            && matches!(
                binding_action,
                Some(
                    MultiplexerAction::NewPane
                        | MultiplexerAction::ToggleComponent
                        | MultiplexerAction::ExecPopup
                        | MultiplexerAction::NewTab
                        | MultiplexerAction::CycleLayout
                        | MultiplexerAction::ToggleFloatingPane
                )
            );
        match binding_action {
            Some(MultiplexerAction::Detach) => {
                self.detach_viewer();
                return None;
            }
            Some(MultiplexerAction::ToggleViMode) => {
                if let Some(terminal) = self
                    .multiplexer
                    .as_mut()
                    .and_then(Multiplexer::active_pane_mut)
                    .and_then(|pane| pane.terminal_mut())
                {
                    terminal.toggle_vi();
                    self.queue_terminal_redraw();
                }
            }
            Some(MultiplexerAction::Copy) => self.copy_selection(),
            Some(MultiplexerAction::Paste) => self.paste_selection(),
            Some(
                action @ (MultiplexerAction::NavigateBack | MultiplexerAction::NavigateForward),
            ) => self.revisit(action == MultiplexerAction::NavigateForward),
            Some(MultiplexerAction::ToggleSpace) => {
                if let Err(error) = self.toggle_space(false) {
                    self.stop_with_error(error.context("switch space"));
                }
            }
            Some(MultiplexerAction::ResizeMode) => self.set_pane_mode(Some(PaneMode::Resize)),
            Some(MultiplexerAction::MoveMode) => self.set_pane_mode(Some(PaneMode::Move)),
            Some(MultiplexerAction::ExitResize | MultiplexerAction::ExitMove) => {
                self.set_pane_mode(None);
            }
            Some(
                action @ (MultiplexerAction::ResizeLeft
                | MultiplexerAction::ResizeRight
                | MultiplexerAction::ResizeUp
                | MultiplexerAction::ResizeDown
                | MultiplexerAction::MoveLeft
                | MultiplexerAction::MoveRight
                | MultiplexerAction::MoveUp
                | MultiplexerAction::MoveDown),
            ) => {
                if let Err(error) = self.adjust_pane(key_code, action) {
                    self.stop_with_error(error.context("adjust pane"));
                }
            }
            Some(
                action @ (MultiplexerAction::PanLeft
                | MultiplexerAction::PanRight
                | MultiplexerAction::PanUp
                | MultiplexerAction::PanDown
                | MultiplexerAction::ZoomIn
                | MultiplexerAction::ZoomOut),
            ) => {
                if let Err(error) = self.control_space_camera(action) {
                    self.stop_with_error(error.context("move space camera"));
                }
            }
            Some(MultiplexerAction::ToggleTour) => self.toggle_tour(),
            Some(MultiplexerAction::Bookmarks) => {
                if let Err(e) = self.open_bookmarks() {
                    eprintln!("ratspace: bookmarks: {e}");
                }
            }
            Some(MultiplexerAction::WindowJump) => {
                if let Err(e) = self.open_jump() {
                    eprintln!("ratspace: window jump: {e}");
                }
            }
            Some(MultiplexerAction::ConnectPane) => {
                if self.ensure_overview() {
                    self.start_keyboard_link();
                }
            }
            Some(MultiplexerAction::Snapshots) => {
                if self.ensure_overview()
                    && let Err(e) = self.open_snapshots()
                {
                    eprintln!("ratspace: snapshots: {e:#}");
                    self.notify(Kind::Warning, "Snapshots unavailable", e.to_string(), None);
                }
            }
            Some(MultiplexerAction::EditScrollback) => {
                if let Some(id) = self.focused_pane_id()
                    && let Some(pane) = self.multiplexer.as_mut().and_then(|mux| mux.pane_mut(id))
                    && pane.terminal().is_some()
                {
                    if let Err(error) = pane.edit_scrollback(&self.host, id, None) {
                        eprintln!("ratspace: edit scrollback: {error:#}");
                        self.notify(
                            Kind::Warning,
                            "Cannot open editor",
                            error.to_string(),
                            Some(id),
                        );
                    }
                    self.queue_terminal_redraw();
                }
            }
            Some(MultiplexerAction::TogglePin) => {
                if let Some(mux) = &self.multiplexer
                    && mux.active_pane().is_some()
                {
                    let pane = mux.active_pane_id();
                    let pin = !mux.pinned(pane);
                    if let Err(error) =
                        self.pin_pane(pane, pin.then_some(crate::multiplexer::Membership::All))
                    {
                        self.notify(
                            Kind::Warning,
                            "Cannot change pin",
                            error.to_string(),
                            Some(pane),
                        );
                    }
                }
            }
            Some(MultiplexerAction::OrganizeSpace) => {
                if self.ensure_overview()
                    && let Err(error) = self.organize_space()
                {
                    self.stop_with_error(error.context("organize space"));
                }
            }
            Some(MultiplexerAction::ResetView) => {
                if self.space.visible
                    && let Err(error) = self.reset_space_camera(false)
                {
                    self.stop_with_error(error.context("reset space camera"));
                }
            }
            Some(MultiplexerAction::TogglePaneFullscreen) => {
                if let Err(error) = self.set_pane_fullscreen(self.fullscreen.is_none()) {
                    self.stop_with_error(error.context("toggle pane fullscreen"));
                }
            }
            Some(MultiplexerAction::ToggleFullscreen) => {
                if self.space.visible
                    && let Some(mux) = self.multiplexer.as_ref().filter(|m| !m.active_tab_empty())
                    && let Err(error) = self.fit_space_selection(mux.active_pane_id(), true)
                {
                    self.stop_with_error(error.context("toggle space fullscreen"));
                }
            }
            Some(MultiplexerAction::Exec) => {
                if let Some(argv) = command {
                    let mut process = std::process::Command::new(&argv[0]);
                    process.args(&argv[1..]);
                    if let Some(cwd) = self
                        .shell_in_active_directory()
                        .map(|s| s.cwd)
                        .or_else(dirs::home_dir)
                    {
                        process.current_dir(cwd);
                    }
                    let pane = self
                        .multiplexer
                        .as_ref()
                        .and_then(|mux| mux.active_pane().map(|_| mux.active_pane_id()));
                    self.host.run_background(pane, process);
                }
            }
            Some(MultiplexerAction::ToggleComponent) => {
                if let Some(name) = component
                    && let Err(error) = self.toggle_component(&name, popup)
                {
                    eprintln!("ratspace: {error:#}");
                    self.notify(Kind::Warning, "Component unavailable", name, None);
                }
            }
            Some(
                action @ (MultiplexerAction::NewRemotePane | MultiplexerAction::NewRemotePaneHome),
            ) => {
                if let Err(error) =
                    self.split_imported_pane(action == MultiplexerAction::NewRemotePaneHome)
                {
                    self.notify(
                        Kind::Warning,
                        "Remote terminal unavailable",
                        error.to_string(),
                        None,
                    );
                }
            }
            Some(MultiplexerAction::NewPane) => {
                if let Err(error) = self.split_active_pane(Split::Shell(shell.as_ref()), split_axis)
                {
                    self.stop_with_error(error.context("split terminal pane"));
                }
            }
            Some(MultiplexerAction::ClosePane) => {
                if let Err(error) = self.close_active_pane() {
                    self.stop_with_error(error.context("close pane"));
                }
            }
            Some(MultiplexerAction::CloseTab) => {
                if let Err(error) = self.close_active_tab() {
                    self.stop_with_error(error.context("close tab"));
                }
            }
            Some(MultiplexerAction::CloseWindow) => self.close_focused_window(),
            Some(MultiplexerAction::ToggleTerminalFocus)
                if self
                    .multiplexer
                    .as_ref()
                    .and_then(Multiplexer::active_pane)
                    .is_some_and(|p| p.is_window_only()) => {}
            Some(MultiplexerAction::ToggleTerminalFocus) => {
                if self.space.visible {
                    let target = if matches!(self.space.focus, Some(super::space::Target::App(_))) {
                        self.multiplexer
                            .as_ref()
                            .map(|mux| super::space::Target::Terminal(mux.active_pane_id()))
                    } else {
                        self.focused_window_in_active_pane()
                            .map(super::space::Target::App)
                    };
                    if let Some(target) = target {
                        let surface = match (&self.space.focus, &target) {
                            (
                                Some(super::space::Target::App(surface)),
                                super::space::Target::Terminal(_),
                            ) => Some((surface.clone(), 1.0)),
                            (_, super::space::Target::App(surface))
                                if self.window_pane_id(surface).is_some_and(|pane| {
                                    self.terminal_visible_panes.contains(&pane)
                                }) =>
                            {
                                Some((surface.clone(), 0.0))
                            }
                            _ => None,
                        };
                        if let Some((surface, to)) = surface
                            && let Some(pane) = self.window_pane_id(&surface)
                        {
                            self.begin_window_fade(surface, pane, to);
                            if to == 1.0 {
                                self.terminal_visible_panes.insert(pane);
                            } else {
                                self.terminal_visible_panes.remove(&pane);
                            }
                        }
                        self.space.selected = Some(target.clone());
                        self.space_focus(Some(target));
                        if let Err(error) = self.redraw_terminal() {
                            self.stop_with_error(error.context("toggle space focus"));
                        }
                        self.request_redraw();
                    }
                } else if let Err(error) = self.toggle_terminal_focus() {
                    self.stop_with_error(error.context("toggle app and terminal focus"));
                }
            }
            Some(
                action @ (MultiplexerAction::NextAttention
                | MultiplexerAction::NextActivity
                | MultiplexerAction::ReturnFromAttention),
            ) => self.navigate_attention(action),
            Some(MultiplexerAction::FocusNextPane) => {
                if let Err(error) = self.cycle_pane_focus(1) {
                    self.stop_with_error(error.context("focus terminal pane"));
                }
            }
            Some(MultiplexerAction::FocusPreviousPane) => {
                if let Err(error) = self.cycle_pane_focus(-1) {
                    self.stop_with_error(error.context("focus terminal pane"));
                }
            }
            Some(
                action @ (MultiplexerAction::FocusLeft
                | MultiplexerAction::FocusRight
                | MultiplexerAction::FocusUp
                | MultiplexerAction::FocusDown),
            ) => {
                let (axis, delta) = match action {
                    MultiplexerAction::FocusLeft => (SplitAxis::LeftRight, -1),
                    MultiplexerAction::FocusRight => (SplitAxis::LeftRight, 1),
                    MultiplexerAction::FocusUp => (SplitAxis::TopBottom, -1),
                    _ => (SplitAxis::TopBottom, 1),
                };
                if let Err(error) = self.focus_pane_in_direction(axis, delta) {
                    self.stop_with_error(error.context("focus terminal pane"));
                }
            }
            Some(MultiplexerAction::NewTab) => {
                if let Err(error) = self.spawn_tab(None, shell.as_ref()) {
                    self.stop_with_error(error.context("create multiplexer tab"));
                }
            }
            Some(MultiplexerAction::NextTab) => {
                if let Err(error) = self.switch_tab(1) {
                    self.stop_with_error(error.context("switch multiplexer tab"));
                }
            }
            Some(MultiplexerAction::PreviousTab) => {
                if let Err(error) = self.switch_tab(-1) {
                    self.stop_with_error(error.context("switch multiplexer tab"));
                }
            }
            Some(MultiplexerAction::CycleLayout) => {
                if let Err(error) = self.cycle_layout() {
                    self.stop_with_error(error.context("change pane layout"));
                }
            }
            Some(MultiplexerAction::ToggleFloatingPane) => {
                if let Err(error) = self.toggle_floating_pane() {
                    self.stop_with_error(error.context("toggle floating pane"));
                }
            }
            Some(MultiplexerAction::ExecPopup) => {
                if let (Some(argv), Some(size)) = (command, popup)
                    && let Err(error) = self.toggle_popup(&argv, size)
                {
                    eprintln!("ratspace: popup: {error:#}");
                    self.notify(Kind::Warning, "Popup unavailable", argv[0].clone(), None);
                }
            }
            Some(
                action @ (MultiplexerAction::IncreaseFontSize
                | MultiplexerAction::DecreaseFontSize
                | MultiplexerAction::ResetFontSize
                | MultiplexerAction::IncreasePaneFontSize
                | MultiplexerAction::DecreasePaneFontSize
                | MultiplexerAction::ResetPaneFontSize),
            ) => {
                if let Err(error) = self.change_font_size(action) {
                    self.stop_with_error(error.context("change terminal font size"));
                }
            }
            Some(action) => {
                if let Some(number) = action.move_to_tab_number() {
                    if let Err(error) = self.move_pane_to_tab(number) {
                        self.stop_with_error(error.context("move pane to tab"));
                    }
                } else if let Some(number) = action.tab_number() {
                    match self.select_numbered_tab(number) {
                        Ok(changed) => numbered_tab_changed = changed,
                        Err(error) => self.stop_with_error(error.context("select tab")),
                    }
                }
            }
            None => {}
        }
        let sync_focus = self.space.visible
            && matches!(
                binding_action,
                Some(
                    MultiplexerAction::NewPane
                        | MultiplexerAction::ToggleComponent
                        | MultiplexerAction::ExecPopup
                        | MultiplexerAction::NewTab
                        | MultiplexerAction::NextTab
                        | MultiplexerAction::PreviousTab
                )
            )
            || (self.space.visible && numbered_tab_changed);
        if sync_focus {
            self.sync_space_focus();
        }
        if refresh_space || (self.space.visible && numbered_tab_changed) {
            self.sync_space_layout();
            if let Err(error) = self.update_space_placements(true) {
                self.stop_with_error(error.context("refresh space layout"));
            }
            self.request_redraw();
        } else if sync_focus {
            if let Err(error) = self.redraw_terminal() {
                self.stop_with_error(error.context("sync space focus"));
            }
            self.request_redraw();
        }
        // A numbered shortcut explicitly chooses a working group, even if
        // the camera was already over one of its panes.
        if self.space.visible
            && binding_action.is_some_and(|a| a.tab_number().is_some())
            && self
                .multiplexer
                .as_ref()
                .is_some_and(|m| !m.active_tab_empty())
        {
            if let Err(e) = self.finish_space_animations().and_then(|_| {
                if self.space.visible {
                    self.toggle_space(false)
                } else {
                    Ok(())
                }
            }) {
                self.stop_with_error(e.context("focus group"));
            }
            return vt_switch;
        }
        if self.space.visible
            && matches!(
                binding_action,
                Some(
                    MultiplexerAction::NextTab
                        | MultiplexerAction::PreviousTab
                        | MultiplexerAction::NewTab
                )
            )
            || (self.space.visible && numbered_tab_changed)
        {
            self.pan_space_tab();
        }
        vt_switch
    }

    /// Keep Space selection and keyboard focus aligned after multiplexer navigation.
    pub(super) fn sync_space_focus(&mut self) {
        let active_pane = self
            .multiplexer
            .as_ref()
            .filter(|mux| !mux.active_tab_empty())
            .map(|mux| mux.active_pane_id());
        let target = self
            .app_focus
            .as_ref()
            .map(|surface| self.app_root_surface(surface))
            .or_else(|| {
                let terminal_selected = active_pane.is_some_and(|pane| {
                    self.space.focus == Some(super::space::Target::Terminal(pane))
                });
                (!terminal_selected)
                    .then(|| self.focused_window_for_active_pane())
                    .flatten()
            })
            .map(super::space::Target::App)
            .or_else(|| active_pane.map(super::space::Target::Terminal));
        self.space.selected = target.clone();
        self.space_focus(target);
    }

    /// Moves keyboard focus between a Wayland app and the shell.
    pub(super) fn set_app_focus(&mut self, surface: Option<WlSurface>) {
        self.pending_hover = None;
        self.compose.reset();
        self.shell_key_repeat = None;
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        let layer = self.exclusive_layer();
        self.layer_focus = layer.clone();
        self.release_popup_grab(layer.as_ref().or(surface.as_ref()));
        keyboard.set_focus(
            self,
            layer.or_else(|| surface.clone()),
            SERIAL_COUNTER.next_serial(),
        );
        self.app_focus = surface;
    }
}
