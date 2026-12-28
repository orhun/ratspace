//! Session-scoped in-process portal backend lifecycle on TTY attachments.
use super::State;
use crate::portals::{self, Appearance, Control, Event};
use smithay::reexports::calloop::{EventLoop, channel};
use std::sync::mpsc;

pub(super) struct PortalService {
    generation: u64,
    control: mpsc::SyncSender<Control>,
}

impl State {
    pub(in crate::compositor) fn start_portals(
        &mut self,
        event_loop: &EventLoop<'static, Self>,
    ) -> anyhow::Result<()> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            && !dirs::runtime_dir().is_some_and(|p| p.join("bus").exists())
        {
            return Ok(());
        }
        let (sender, receiver) = channel::sync_channel(64);
        self.portal_events = Some(sender);
        event_loop
            .handle()
            .insert_source(receiver, |event, _, state| match event {
                channel::Event::Msg(Event::Registered(generation)) => {
                    if state
                        .portal
                        .as_ref()
                        .is_some_and(|p| p.generation == generation)
                    {
                        state.host.portal_active = true;
                    }
                }
                channel::Event::Msg(Event::Stopped(generation)) => {
                    if state
                        .portal
                        .as_ref()
                        .is_some_and(|p| p.generation == generation)
                    {
                        state.host.portal_active = false;
                    }
                }
                channel::Event::Msg(Event::Screenshot {
                    id,
                    cancelled,
                    reply,
                }) => state.pick_screenshot(id, cancelled, reply),
                channel::Event::Msg(Event::PickColor {
                    id,
                    cancelled,
                    reply,
                }) => state.pick_color(id, cancelled, reply),
                channel::Event::Msg(Event::Cancel(id)) => state.cancel_portal_capture(id),
                channel::Event::Closed => {}
            })
            .map_err(|error| anyhow::anyhow!("register desktop portal: {}", error.error))?;
        Ok(())
    }

    pub(in crate::compositor::state) fn activate_portals(&mut self) {
        if self.portal.is_some() {
            return;
        }
        let Some(events) = &self.portal_events else {
            return;
        };
        self.portal_generation += 1;
        let generation = self.portal_generation;
        match portals::start(events.clone(), self.appearance, generation) {
            Ok(control) => {
                self.portal = Some(PortalService {
                    generation,
                    control,
                });
            }
            Err(error) => eprintln!("ratspace: start desktop portal: {error}"),
        }
    }

    pub(in crate::compositor::state) fn deactivate_portals(&mut self) {
        self.portal = None;
        self.host.portal_active = false;
    }

    pub(super) fn update_portal_appearance(&mut self, next: Appearance) {
        if next == self.appearance {
            return;
        }
        self.appearance = next;
        if let Some(portal) = &self.portal {
            let _ = portal.control.try_send(Control::Appearance(next));
        }
    }
}
