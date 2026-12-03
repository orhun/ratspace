//! Keyboard routing and focus transitions between pane shells and app surfaces.

use anyhow::Result;
use smithay::{reexports::wayland_server::protocol::wl_surface::WlSurface, utils::SERIAL_COUNTER};

use crate::{
    compositor::input as compositor_input,
    multiplexer::{Multiplexer, MultiplexerAction},
    terminal::input,
};

use super::State;

impl State {
    /// Focuses the next pane's app, or returns to its shell.
    pub(super) fn focus_next_pane(&mut self) -> Result<()> {
        let changed = self
            .multiplexer
            .as_mut()
            .is_some_and(Multiplexer::focus_next_pane);
        self.update_pane_focus(changed)
    }

    /// Focuses the previous pane's app, or returns to its shell.
    pub(super) fn focus_previous_pane(&mut self) -> Result<()> {
        let changed = self
            .multiplexer
            .as_mut()
            .is_some_and(Multiplexer::focus_previous_pane);
        self.update_pane_focus(changed)
    }

    /// Focuses the active pane's app or shell after pane navigation.
    fn update_pane_focus(&mut self, pane_changed: bool) -> Result<()> {
        let surface = if !pane_changed && self.app_focus.is_some() {
            None
        } else {
            self.focused_window_in_active_pane()
        };
        let focus_changed = self.app_focus != surface;
        if focus_changed {
            self.set_app_focus(surface);
        }
        if pane_changed || focus_changed {
            self.redraw_terminal()?;
            self.request_redraw();
        }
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
        if self.app_focus.is_some() {
            self.terminal_on_top = true;
            self.set_app_focus(None);
        } else if let Some(surface) = self.focused_window_in_active_pane() {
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
        use smithay::backend::input::{Event, InputEvent, KeyState, KeyboardKeyEvent};
        use smithay::input::keyboard::FilterResult;

        let InputEvent::Keyboard { event, .. } = event else {
            return;
        };
        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time(&event) as u32;
        let key_code = event.key_code();
        let key_state = event.state();
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        // Defer focus changes until Smithay finishes dispatching the key event.
        let mut binding_action = None;
        keyboard.input::<(), _>(
            self,
            key_code,
            key_state,
            serial,
            time,
            |state, modifiers, sym| {
                // Consume the release for any shortcut press intercepted earlier.
                if key_state == KeyState::Released && state.suppressed_keys.remove(&key_code) {
                    return FilterResult::Intercept(());
                }
                let key_event = compositor_input::crossterm_key(sym.modified_sym()).map(|key| {
                    let mut key_modifiers = crossterm::event::KeyModifiers::empty();
                    if modifiers.shift {
                        key_modifiers |= crossterm::event::KeyModifiers::SHIFT;
                    }
                    if modifiers.ctrl {
                        key_modifiers |= crossterm::event::KeyModifiers::CONTROL;
                    }
                    if modifiers.alt {
                        key_modifiers |= crossterm::event::KeyModifiers::ALT;
                    }
                    if modifiers.logo {
                        key_modifiers |= crossterm::event::KeyModifiers::SUPER;
                    }
                    crossterm::event::KeyEvent::new(key, key_modifiers)
                });
                let action = (key_state == KeyState::Pressed)
                    .then(|| {
                        let event = key_event.as_ref()?;
                        let binding_sym = sym.raw_latin_sym_or_raw_current_sym()?;
                        let binding_key = compositor_input::crossterm_key(binding_sym)?;
                        state
                            .multiplexer_bindings
                            .iter()
                            .find(|binding| {
                                binding.key == binding_key && binding.modifiers == event.modifiers
                            })
                            .map(|binding| binding.action)
                    })
                    .flatten();

                // Match compositor bindings before routing keys to the focused app or shell.
                if state.app_focus.is_some() && action.is_none() {
                    return FilterResult::Forward;
                }
                if key_state == KeyState::Pressed {
                    if let Some(action) = action {
                        state.suppressed_keys.insert(key_code);
                        binding_action = Some(action);
                        return FilterResult::Intercept(());
                    }
                    let encoded = key_event.and_then(|event| {
                        state
                            .multiplexer
                            .as_ref()
                            .and_then(Multiplexer::active_pane)
                            .filter(|pane| pane.is_open())
                            .and_then(|pane| input::encode_key(event, pane.terminal()))
                    });
                    let write_error = if let Some(bytes) = encoded {
                        state
                            .multiplexer
                            .as_mut()
                            .and_then(Multiplexer::active_pane_mut)
                            .and_then(|pane| pane.write_to_shell(&bytes).err())
                    } else {
                        None
                    };
                    if let Some(error) = write_error {
                        state.stop_with_error(error.context("write keyboard input to shell"));
                    }
                }
                FilterResult::Intercept(())
            },
        );

        match binding_action {
            Some(MultiplexerAction::NewPane) => {
                if let Err(error) = self.split_active_pane() {
                    self.stop_with_error(error.context("split terminal pane"));
                }
            }
            Some(MultiplexerAction::ToggleTerminalFocus) => {
                if let Err(error) = self.toggle_terminal_focus() {
                    self.stop_with_error(error.context("toggle app and terminal focus"));
                }
            }
            Some(MultiplexerAction::FocusNextPane) => {
                if let Err(error) = self.focus_next_pane() {
                    self.stop_with_error(error.context("focus terminal pane"));
                }
            }
            Some(MultiplexerAction::FocusPreviousPane) => {
                if let Err(error) = self.focus_previous_pane() {
                    self.stop_with_error(error.context("focus terminal pane"));
                }
            }
            None => {}
        }
    }

    /// Moves keyboard focus between a Wayland app and the shell.
    pub(super) fn set_app_focus(&mut self, surface: Option<WlSurface>) {
        let keyboard = self.seat.get_keyboard().expect("keyboard was created");
        keyboard.set_focus(self, surface.clone(), SERIAL_COUNTER.next_serial());
        if surface.is_some() {
            self.terminal_on_top = false;
        }
        self.app_focus = surface;
    }
}
