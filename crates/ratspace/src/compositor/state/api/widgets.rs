//! Spacebar sources feed typed component inputs without becoming terminal panes.
use super::super::space::links::Endpoint;
use super::{PaneId, RpcError, State, Value, json};
use crate::{
    multiplexer::{Multiplexer, Pane},
    notifications::appearance::Kind,
};
use ratspace_component::ports::{Message, Port, PortSpec, Update};
use spacebar::Widget;
use std::sync::Arc;

const STATE: Port<Value> = Port::state("spacebar");
const TEXT: Port<String> = Port::state("text");
const CHANGE: Port<Value> = Port::signal("changed");
const REFRESH: Port<()> = Port::signal("refresh");

#[derive(Default)]
pub(in crate::compositor) struct Widgets {
    pub(in crate::compositor) items: Vec<Entry>,
    serial: u64,
}

pub(in crate::compositor) struct Entry {
    pub(in crate::compositor) id: u64,
    pub(in crate::compositor) item: Widget,
    pub(in crate::compositor) point: Option<(i64, i64)>,
    sequence: u64,
}

impl Widgets {
    pub(in crate::compositor) fn get(&self, id: u64) -> Option<&Entry> {
        self.items.iter().find(|w| w.id == id)
    }

    pub(in crate::compositor) fn named(&self, name: &str) -> Option<&Entry> {
        self.items
            .binary_search_by(|w| w.item.name.as_str().cmp(name))
            .ok()
            .map(|i| &self.items[i])
    }

    // Panel reports are sorted by widget name. Compare hit regions independently
    // of live data, including the case where a clipped or removed item disappears.
    fn moved(&self, next: &[Widget]) -> bool {
        self.items.len() != next.len()
            || self
                .items
                .iter()
                .zip(next)
                .any(|(a, b)| a.item.name != b.name || a.item.range != b.range)
    }

    // Names survive reordering, clipping, Space zoom and panel restarts.
    // A fresh sample seeds state without replaying a change signal.
    fn replace(&mut self, items: Vec<Widget>) -> Vec<(u64, bool)> {
        let mut updates = vec![];
        let mut previous = std::mem::replace(&mut self.items, Vec::with_capacity(items.len()))
            .into_iter()
            .peekable();
        for item in items {
            if item.name.is_empty()
                || item.name.len() > 256
                || item.name.chars().any(char::is_control)
            {
                continue;
            }
            while previous.next_if(|w| w.item.name < item.name).is_some() {}
            let slot = if let Some(mut slot) = previous.next_if(|w| w.item.name == item.name) {
                let changed = slot.item.value != item.value;
                if changed || slot.item.text != item.text || slot.item.owner != item.owner {
                    slot.sequence = slot.sequence.wrapping_add(1);
                    updates.push((slot.id, changed));
                }
                if slot.item.range != item.range {
                    slot.point = None;
                }
                slot.item = item;
                slot
            } else {
                self.serial += 1;
                updates.push((self.serial, false));
                Entry {
                    id: self.serial,
                    item,
                    sequence: 1,
                    point: None,
                }
            };
            self.items.push(slot);
        }
        updates
    }
}

impl Entry {
    // Live summaries and pinned notification counts can refer to a different
    // inbox pane. A notification from either one would feed back into both.
    fn inbox_summary(&self, mux: &Multiplexer) -> bool {
        self.item.name.split('.').next() == Some("notifications")
            || self
                .item
                .owner
                .as_deref()
                .and_then(|owner| owner.strip_prefix("pane-"))
                .and_then(|n| n.parse().ok())
                .and_then(PaneId::from_external)
                .and_then(|id| mux.pane(id))
                .is_some_and(|p| matches!(p.component_name(), Some("notifications" | "activity")))
    }

    fn accepts(&self, id: PaneId, pane: &Pane) -> bool {
        pane.remote().is_none()
            && self
                .item
                .owner
                .as_deref()
                .is_none_or(|s| s != id.external())
    }

    fn payload(&self) -> Value {
        json!({"widget":self.item.name,"text":self.item.text,"value":self.item.value})
    }

    pub(super) fn input(&self) -> Value {
        json!({
            "id": format!("spacebar:{}", self.item.name),
            "title": format!("Spacebar · {}", self.item.name),
            "component": "spacebar",
            "cwd": null,
            "data": null,
            "state": {"spacebar": self.payload(), "text": self.item.text}
        })
    }

    fn send(&self, id: PaneId, pane: &Pane, inputs: &[PortSpec], changed: bool) -> bool {
        if !self.accepts(id, pane) {
            return false;
        }
        let mut sent = false;
        for input in inputs {
            let data = match input.name.as_str() {
                "spacebar" if *input == STATE.spec() => self.payload(),
                "text" if *input == TEXT.spec() => Value::String(self.item.text.clone()),
                "changed" if changed && *input == CHANGE.spec() => self.payload(),
                "refresh"
                    if changed && *input == REFRESH.spec() && !inputs.contains(&CHANGE.spec()) =>
                {
                    Value::Null
                }
                _ => continue,
            };
            sent |= pane.deliver(Update::Data(Arc::new(Message {
                source: format!("spacebar:{}", self.item.name),
                port: input.clone(),
                sequence: self.sequence,
                data,
            })));
        }
        sent
    }
}

impl State {
    pub(in crate::compositor::state) fn update_widgets(&mut self, items: Vec<Widget>) {
        let geometry = self.space.widgets.moved(&items);
        let updates = self.space.widgets.replace(items);
        if geometry {
            let widgets = &self.space.widgets;
            if let Some(renderer) = &mut self.terminal_renderer {
                renderer
                    .transfers
                    .retain_widgets(|id| widgets.get(id).is_some());
            }
            if self.space.visible {
                self.position_widgets();
                self.prune_widget_handles();
            }
        }
        if !geometry && updates.is_empty() {
            return;
        }
        let widgets = &self.space.widgets;
        let Some(mux) = &self.multiplexer else { return };
        let mut redraw = geometry && (self.space.wire.is_some() || self.space.handle.is_some());
        let mut notices = Vec::new();
        for (target, pane) in mux.panes() {
            if pane.widget_sources.is_empty() {
                continue;
            }
            let notify = matches!(pane.component_name(), Some("notifications" | "activity"));
            redraw |= geometry;
            for &(id, changed) in &updates {
                let Some(widget) = widgets.get(id) else {
                    continue;
                };
                if pane.widget_sources.contains(&widget.item.name)
                    && !(notify && widget.inbox_summary(mux))
                    && widget.send(target, pane, self.api.ports.inputs_for(target), changed)
                {
                    if notify && changed && !notices.iter().any(|(key, _, _, _)| *key == id) {
                        notices.push((
                            id,
                            widget.item.name.clone(),
                            widget.item.text.clone(),
                            target,
                        ));
                    }
                    if self.space.visible
                        && let Some(renderer) = &mut self.terminal_renderer
                    {
                        renderer.transfers.delivery(Endpoint::Widget(id), target);
                    }
                }
            }
        }
        for (_, name, text, target) in notices {
            self.notify(
                Kind::Message,
                &format!("Spacebar · {name}"),
                text,
                Some(target),
            );
        }
        if redraw && self.space.visible {
            self.queue_terminal_redraw();
        }
    }

    pub(super) fn replay_widgets(&self, id: PaneId) {
        if let Some(pane) = self.multiplexer.as_ref().and_then(|m| m.pane(id)) {
            for name in &pane.widget_sources {
                if let Some(widget) = self.space.widgets.named(name) {
                    widget.send(id, pane, self.api.ports.inputs_for(id), false);
                }
            }
        }
    }

    pub(in crate::compositor::state) fn widget_payload(
        &self,
        id: u64,
        target: PaneId,
    ) -> Option<&'static str> {
        let mux = self.multiplexer.as_ref()?;
        let pane = mux.pane(target)?;
        let widget = self.space.widgets.get(id)?;
        if matches!(pane.component_name(), Some("notifications" | "activity"))
            && widget.inbox_summary(mux)
        {
            return None;
        }
        if !pane.is_open() || self.closing_panes.contains(&target) || !widget.accepts(target, pane)
        {
            return None;
        }
        let inputs = self.api.ports.inputs_for(target);
        if inputs.contains(&CHANGE.spec()) {
            Some("On change")
        } else if inputs.contains(&TEXT.spec()) {
            Some("Text")
        } else if inputs.contains(&STATE.spec()) {
            Some("Live value")
        } else if inputs.contains(&REFRESH.spec()) {
            Some("Refresh")
        } else {
            None
        }
    }

    pub(in crate::compositor::state) fn update_widget_link(
        &mut self,
        name: &str,
        target: PaneId,
        connect: bool,
    ) -> Result<bool, RpcError> {
        let widget = self.space.widgets.named(name);
        if connect {
            let w = widget.ok_or_else(|| RpcError::not_found("Spacebar item"))?;
            if self.widget_payload(w.id, target).is_none() {
                return Err(RpcError::invalid(
                    "Choose a local component that accepts Spacebar data",
                ));
            }
        }
        let pane = self
            .multiplexer
            .as_mut()
            .and_then(|m| m.pane_mut(target))
            .ok_or_else(|| RpcError::not_found("component"))?;
        if pane.widget_sources.iter().any(|s| s == name) == connect {
            return Ok(false);
        }
        if connect {
            if pane.widget_sources.len() >= 32 {
                return Err(RpcError::invalid("Too many Spacebar inputs"));
            }
            pane.widget_sources.push(name.to_owned());
            let widget = widget.unwrap();
            widget.send(target, pane, self.api.ports.inputs_for(target), false);
            if let Some(renderer) = &mut self.terminal_renderer {
                renderer
                    .transfers
                    .delivery(Endpoint::Widget(widget.id), target);
            }
        } else {
            pane.widget_sources.retain(|s| s != name);
            pane.deliver(Update::Disconnected(format!("spacebar:{name}")));
            if let Some(w) = widget
                && let Some(renderer) = &mut self.terminal_renderer
            {
                renderer
                    .transfers
                    .disconnect(Endpoint::Widget(w.id), target);
            }
        }
        pane.invalidate();
        self.schedule_save();
        self.queue_terminal_redraw();
        Ok(true)
    }

    pub(in crate::compositor::state) fn notify_widget(
        &mut self,
        summary: &str,
        name: &str,
        target: PaneId,
    ) {
        self.notify(
            Kind::Message,
            summary,
            format!("Spacebar · {name} → {}", self.notification_title(target)),
            Some(target),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_and_disappearing_items_preserve_the_other_connections() {
        let mut widgets = Widgets::default();
        let item = |name: &str| Widget {
            name: name.into(),
            range: Some([10, 20]),
            ..Default::default()
        };
        widgets.replace(vec![item("battery"), item("clock")]);
        let next = vec![item("activity"), item("battery"), item("clock")];
        assert!(widgets.moved(&next));
        assert_eq!(widgets.replace(next), [(3, false)]);
        assert_eq!(widgets.named("clock").unwrap().id, 2);
        assert!(widgets.replace(vec![item("clock")]).is_empty());
        assert!(!widgets.moved(&[item("clock")]));
        assert!(widgets.get(1).is_none());
        assert_eq!(widgets.named("clock").unwrap().id, 2);
    }

    #[test]
    fn only_a_changed_reading_triggers_a_signal() {
        let mut widgets = Widgets::default();
        let mut battery = Widget {
            name: "battery".into(),
            text: "52% 1h45".into(),
            value: json!({"percent":52}),
            ..Widget::default()
        };
        assert_eq!(widgets.replace(vec![battery.clone()]), [(1, false)]);
        battery.range = Some([120, 170]);
        assert!(widgets.replace(vec![battery.clone()]).is_empty());
        battery.text = "52% 1h44".into();
        assert_eq!(widgets.replace(vec![battery.clone()]), [(1, false)]);
        battery.value["percent"] = 51.into();
        assert_eq!(widgets.replace(vec![battery.clone()]), [(1, true)]);
        assert!(widgets.replace(vec![battery.clone()]).is_empty());
        assert!(widgets.moved(&[]));
        widgets.replace(vec![]);
        assert_eq!(widgets.replace(vec![battery]), [(2, false)]);
    }
}
