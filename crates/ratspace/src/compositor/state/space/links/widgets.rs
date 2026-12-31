//! A panel output is anchored to the viewport, unlike a pane in world coordinates.
use super::{Choice, Endpoint, Handle, PaneId, State, Wire};
use crate::{api::RpcError, config::BarPosition};
use smithay::reexports::wayland_server::Resource;

impl State {
    pub(in crate::compositor::state) fn position_widgets(&mut self) {
        if self.space.widgets.items.is_empty() {
            return;
        }
        let visible = self.integrated_panel() && self.panel_visible();
        let top = self.bar.position == BarPosition::Top;
        let (cw, ch) = self.space_cell_size().unwrap_or((1., 1.));
        let height = self
            .bar
            .panel
            .as_ref()
            .map_or(0., |p| f64::from(p.theme.height));
        let screen = self
            .output
            .as_ref()
            .and_then(|o| self.desktop.output_geometry(o))
            .map_or(0., |g| f64::from(g.size.h));
        let row = if top {
            (height / ch).ceil() as i64
        } else {
            ((screen - height) / ch).floor() as i64 - 1
        };
        let (x, y) = (self.space.x.floor() as i64, self.space.y.floor() as i64);
        for w in &mut self.space.widgets.items {
            w.point = w.item.range.filter(|_| visible).map(|[a, b]| {
                (
                    x + ((f64::from(a) + f64::from(b)) / (2. * cw)).floor() as i64,
                    y + row,
                )
            });
        }
        let widgets = &self.space.widgets;
        let update = |handle: &mut Handle| {
            if let Endpoint::Widget(id) = handle.endpoint
                && let Some(point) = widgets.get(id).and_then(|w| w.point)
            {
                handle.point = point;
            }
        };
        if let Some(wire) = &mut self.space.wire {
            update(&mut wire.from);
            for choice in &mut self.space.guides.choices {
                update(&mut choice.handle);
                if wire.selected(choice) && matches!(choice.handle.endpoint, Endpoint::Widget(_)) {
                    wire.to = choice.handle.point;
                }
            }
        }
        if let Some(hover) = &mut self.space.handle {
            update(&mut hover.handle);
        }
    }

    // A live item can disappear in the middle of a drag. Never drop its
    // connection on the next widget that happens to occupy the same pixels.
    pub(in crate::compositor::state) fn prune_widget_handles(&mut self) {
        let widgets = &self.space.widgets;
        let gone = |endpoint| matches!(endpoint, Endpoint::Widget(id) if widgets.get(id).is_none_or(|w| w.point.is_none()));
        self.space
            .guides
            .choices
            .retain(|c| !gone(c.handle.endpoint));
        if self
            .space
            .widget_press
            .is_some_and(|(h, _)| gone(h.endpoint))
            || self.space.handle.is_some_and(|h| gone(h.handle.endpoint))
            || self
                .space
                .wire
                .is_some_and(|w| gone(w.from.endpoint) || w.target.is_some_and(gone))
        {
            self.cancel_link();
            self.queue_terminal_redraw();
        }
    }

    pub(in crate::compositor::state) fn panel_handle(&self, point: (f64, f64)) -> Option<Handle> {
        if self.space.widgets.items.is_empty()
            || !self.space.visible
            || self.fullscreen.is_some()
            || self.space.snapshots.is_some()
        {
            return None;
        }
        let height = f64::from(self.bar.panel.as_ref()?.theme.height);
        let edge = match self.bar.position {
            BarPosition::Top => point.1,
            BarPosition::Bottom => {
                f64::from(self.desktop.output_geometry(self.output.as_ref()?)?.size.h) - point.1
            }
        };
        if edge > height {
            return None;
        }
        let (surface, offset, _) = self.layer_at_pointer(point)?;
        if !surface
            .client()?
            .get_data::<crate::compositor::state::ClientState>()?
            .managed_panel
        {
            return None;
        }
        let x = point.0 - offset.x;
        let widget = self.space.widgets.items.iter().find(|w| {
            w.item
                .range
                .is_some_and(|[a, b]| x >= f64::from(a) && x < f64::from(b))
        })?;
        Some(Handle {
            endpoint: Endpoint::Widget(widget.id),
            point: widget.point?,
        })
    }

    pub(super) fn widget_handle(&self, x: f64, y: f64) -> Option<Handle> {
        self.space
            .widgets
            .items
            .iter()
            .filter_map(|w| {
                Some(Handle {
                    endpoint: Endpoint::Widget(w.id),
                    point: w.point?,
                })
            })
            .filter(|handle| handle.hit(x, y))
            .min_by(|a, b| {
                (a.point.0 as f64 + 0.5 - x)
                    .abs()
                    .total_cmp(&(b.point.0 as f64 + 0.5 - x).abs())
            })
    }

    pub(super) fn widget_connected(&self, id: u64, target: PaneId) -> bool {
        self.space.widgets.get(id).is_some_and(|w| {
            self.multiplexer
                .as_ref()
                .and_then(|m| m.pane(target))
                .is_some_and(|p| p.widget_sources.contains(&w.item.name))
        })
    }

    pub(super) fn widget_choices(&self, wire: Wire, choices: &mut Vec<Choice>) {
        let Some(target) = wire.from.endpoint.pane() else {
            return;
        };
        if wire.original.is_some() && !wire.moving_source() {
            return;
        }
        for w in &self.space.widgets.items {
            let Some(point) = w.point else { continue };
            let endpoint = Endpoint::Widget(w.id);
            let name = &w.item.name;
            let existing = self.widget_connected(w.id, target);
            let label = if existing && wire.keyboard {
                format!(" Del disconnect · {name} ")
            } else if !existing && let Some(payload) = self.widget_payload(w.id, target) {
                format!(" Spacebar · {name} → {payload}  ↵ ")
            } else {
                continue;
            };
            choices.push(Choice {
                handle: Handle { endpoint, point },
                existing: existing.then_some((endpoint, target)),
                label: Some(label),
            });
        }
    }

    pub(super) fn endpoint_payload(&self, source: Endpoint, target: PaneId) -> Option<String> {
        match source {
            Endpoint::Pane(id) => self.link_payload(id, target),
            Endpoint::Widget(id) => self.widget_payload(id, target).map(str::to_owned),
        }
    }

    pub(super) fn endpoint_title(&self, source: Endpoint) -> String {
        match source {
            Endpoint::Pane(id) => self.notification_title(id),
            Endpoint::Widget(id) => self.space.widgets.get(id).map_or_else(
                || "Spacebar".into(),
                |w| format!("Spacebar · {}", w.item.name),
            ),
        }
    }

    pub(super) fn change_edge(
        &mut self,
        source: Endpoint,
        target: PaneId,
        connect: bool,
    ) -> Result<bool, RpcError> {
        match source {
            Endpoint::Pane(id) => self.update_link(id, target, connect),
            Endpoint::Widget(id) => {
                let name = self
                    .space
                    .widgets
                    .get(id)
                    .ok_or_else(|| RpcError::not_found("Spacebar item"))?
                    .item
                    .name
                    .clone();
                self.update_widget_link(&name, target, connect)
            }
        }
    }

    pub(super) fn report_edge(&mut self, summary: &str, source: Endpoint, target: PaneId) {
        match source {
            Endpoint::Pane(id) => self.notify_connection(summary, id, target),
            Endpoint::Widget(id) => {
                if let Some(w) = self.space.widgets.get(id) {
                    self.notify_widget(summary, &w.item.name.clone(), target)
                }
            }
        }
    }
}
