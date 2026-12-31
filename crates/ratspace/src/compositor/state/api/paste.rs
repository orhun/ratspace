//! Deliver a private paste only to the intended app, on the compositor thread.
use super::{PaneId, Request, RpcError, State, Value, WlSurface, json, server::Paste};
use crate::compositor::input::held_modifiers;
use smithay::{
    backend::input::{KeyState, Keycode},
    input::keyboard::{FilterResult, Keysym},
    utils::SERIAL_COUNTER,
};

impl State {
    // Revalidate after the worker finishes reading a file. A rewire, closed
    // app or newly hidden terminal must never redirect an in-flight paste.
    pub(super) fn check_output(
        &self,
        params: &Value,
        pane: PaneId,
        app: Option<u64>,
    ) -> Result<Option<PaneId>, RpcError> {
        let Some(origin) = params.get("output_from") else {
            return Ok(None);
        };
        let source = origin
            .as_str()
            .and_then(|s| s.strip_prefix("pane-"))
            .and_then(|n| n.parse().ok())
            .and_then(PaneId::from_external)
            .ok_or_else(|| RpcError::invalid("invalid output source"))?;
        let dest = self
            .multiplexer
            .as_ref()
            .and_then(|m| m.pane(source))
            .filter(|p| p.is_open())
            .and_then(|p| p.destination);
        if self.closing_panes.contains(&source)
            || self.closing_panes.contains(&pane)
            || dest != Some(crate::multiplexer::Destination { pane, app })
            || self.visible_app(pane).map(|s| self.api.app_number(s)) != app
        {
            return Err(RpcError::invalid(
                "Output changed. Reconnect the destination",
            ));
        }
        Ok(Some(source))
    }

    pub(super) fn output_pulse(&mut self, source: Option<PaneId>, target: PaneId) {
        if let Some(source) = source
            && let Some(renderer) = &mut self.terminal_renderer
        {
            renderer.transfers.delivery(source, target);
            self.queue_terminal_redraw();
        }
    }

    // The popup owns focus until the user picks a glyph. Recheck its original
    // target so a closed window never sends the selection into the shell below it.
    pub(super) fn choose_emoji(
        &mut self,
        picker: PaneId,
        source: Option<PaneId>,
        params: &Value,
    ) -> Result<Value, RpcError> {
        let text = params["emoji"]
            .as_str()
            .filter(|text| crate::components::valid_icon(text))
            .ok_or_else(|| RpcError::invalid("expected one icon"))?;
        if self.closing_panes.contains(&picker) || self.focused_pane_id() != Some(picker) {
            return Err(RpcError::invalid("Focus the emoji picker first"));
        }
        if params["copy"] == true {
            self.copy_text(text);
            return Ok(json!({}));
        }
        let changed = || RpcError::invalid("Target changed. Use Ctrl+Y to copy");
        let id = source
            .filter(|p| params["source"] == p.external() && !self.closing_panes.contains(p))
            .ok_or_else(changed)?;
        let surface = self.visible_app(id).cloned();
        let app = surface.as_ref().map(|s| self.api.app_number(s));
        if params["app"] != json!(app.map(|n| format!("app-{n}"))) {
            return Err(changed());
        }
        if let (Some(surface), Some(app)) = (surface, app) {
            self.stage_paste(app, Paste::prepare(&json!({"text": text}))?)?;
            if !self.try_paste_app(id, surface, true) {
                self.drop_staged_paste(app);
                self.copy_text(text);
                self.notify(
                    super::Kind::Message,
                    "Selection copied",
                    "Paste it with Ctrl+V",
                    Some(id),
                );
            }
        } else {
            let pane = self
                .multiplexer
                .as_ref()
                .and_then(|m| m.pane(id))
                .filter(|p| p.is_open())
                .ok_or_else(changed)?;
            if let Some(remote) = pane.remote() {
                if remote.component.is_some()
                    || remote.graphical != (params["graphical"] == true)
                    || !remote.send(crossterm::event::Event::Paste(text.into()))
                {
                    return Err(changed());
                }
            } else if pane.terminal().is_some() && pane.has_input_capacity(text.len() + 12) {
                self.stream_input(id, crossterm::event::Event::Paste(text.into()));
            } else {
                return Err(changed());
            }
        }
        Ok(json!({}))
    }

    pub(super) fn api_stage_paste(
        &mut self,
        request: &Request,
        paste: Paste,
    ) -> Result<Value, RpcError> {
        let (pane, surface) = self.app_target(request)?;
        if request.params["pane"] != pane.external() || self.visible_app(pane) != Some(&surface) {
            return Err(RpcError::invalid("App changed. Check the destination"));
        }
        let auto = match request.params.get("auto_paste") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| RpcError::invalid("auto_paste must be a boolean"))?,
        };
        let app = self.api.app_number(&surface);
        let source = self.check_output(&request.params, pane, Some(app))?;
        self.stage_paste(app, paste)?;
        self.output_pulse(source, pane);
        let handoff = request.params["handoff"] == true
            && source.is_some()
            && self.focused_pane_id() == source;
        let requested = auto && !self.detached() && self.try_paste_app(pane, surface, handoff);
        Ok(json!({"staged": true, "paste_requested": requested}))
    }

    pub(super) fn try_paste_app(
        &mut self,
        pane: PaneId,
        surface: WlSurface,
        handoff: bool,
    ) -> bool {
        if self.workspace_focus_blocked()
            || self.splash.is_some()
            || self.popup_grab.is_some()
            || !self.can_auto_paste()
            || self.closing_panes.contains(&pane)
        {
            return false;
        }
        let Some(keyboard) = self.seat.get_keyboard() else {
            return false;
        };
        if keyboard.is_grabbed() || !held_modifiers(&keyboard.modifier_state()).is_empty() {
            return false;
        }
        let moving = self.app_focus.as_ref() != Some(&surface);
        if (moving && !handoff)
            || keyboard.with_pressed_keysyms(|keys| {
                keys.iter().any(|key| {
                    !moving
                        || !matches!(
                            key.raw_syms().first(),
                            Some(&Keysym::Return | &Keysym::KP_Enter)
                        )
                })
            })
        {
            return false;
        }
        let shortcut = keyboard.with_xkb_state(self, |ctx| {
            let xkb = ctx.xkb().lock().unwrap();
            let layout = xkb.active_layout();
            let find = |sym| {
                (8u32..=255).map(Keycode::from).find(|&code| {
                    xkb.raw_syms_for_key_in_layout(code, layout).first() == Some(&sym)
                })
            };
            Some((find(Keysym::Control_L)?, find(Keysym::v)?))
        });
        let Some((ctrl, v)) = shortcut else {
            return false;
        };
        if moving && self.api_focus_target(pane, Some(surface.clone())).is_err() {
            return false;
        }
        if keyboard.current_focus().as_ref() != Some(&surface)
            || self.app_focus.as_ref() != Some(&surface)
            || !self.offer_staged_paste()
        {
            return false;
        }
        let time = self.start_time.elapsed().as_millis() as u32;
        for (code, state) in [
            (ctrl, KeyState::Pressed),
            (v, KeyState::Pressed),
            (v, KeyState::Released),
            (ctrl, KeyState::Released),
        ] {
            keyboard.input::<(), _>(
                self,
                code,
                state,
                SERIAL_COUNTER.next_serial(),
                time,
                |_, _, _| FilterResult::Forward,
            );
        }
        true
    }
}
