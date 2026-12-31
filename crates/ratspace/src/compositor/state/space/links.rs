//! Interactive connections. Hit-test the endpoints from the last rendered frame.
mod keyboard;
mod widgets;

use super::{PaneId, State, Target};
use crate::notifications::appearance::Kind;

type Point = (i64, i64);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::compositor) enum Endpoint {
    Pane(PaneId),
    Widget(u64),
}

impl From<PaneId> for Endpoint {
    fn from(id: PaneId) -> Self {
        Self::Pane(id)
    }
}

type Link = (Endpoint, PaneId);

impl Endpoint {
    fn pane(self) -> Option<PaneId> {
        match self {
            Self::Pane(id) => Some(id),
            Self::Widget(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::compositor) struct Handle {
    pub(in crate::compositor) endpoint: Endpoint,
    pub(in crate::compositor) point: Point,
}

impl Handle {
    fn hit(self, x: f64, y: f64) -> bool {
        (self.point.0 as f64 + 0.5 - x).abs() <= 1.5
            && (self.point.1 as f64 + 0.5 - y).abs() <= 0.95
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::compositor) struct Connection {
    source: Handle,
    target: Handle,
    direction: Point,
}

#[derive(Default)]
struct LinkHit {
    header: Option<PaneId>,
    handle: Option<Hover>,
    line: Option<Connection>,
}

#[derive(Default)]
pub(in crate::compositor) struct Guides {
    pub(in crate::compositor) choices: Vec<Choice>,
    pub(in crate::compositor) hover: Option<(Connection, Point, String)>,
}

pub(in crate::compositor) struct Choice {
    pub(in crate::compositor) handle: Handle,
    pub(in crate::compositor) label: Option<String>,
    existing: Option<Link>,
}

impl Connection {
    // Match the exact three legs of draw_step, including reverse and negative coordinates.
    fn contains(self, point: Point) -> bool {
        let transpose = |(x, y)| {
            if self.direction.0 == 0 {
                (y, x)
            } else {
                (x, y)
            }
        };
        let (mut a, mut b) = (transpose(self.source.point), transpose(self.target.point));
        if a.0 > b.0 {
            std::mem::swap(&mut a, &mut b);
        }
        let mid = a.0 + (b.0 - a.0) / 2;
        let (u, v) = transpose(point);
        (a.0..=b.0).contains(&u)
            && ((u < mid && v == a.1)
                || (u > mid && v == b.1)
                || (u == mid && (a.1.min(b.1)..=a.1.max(b.1)).contains(&v)))
    }

    pub(in crate::compositor) fn new(
        (source, a): (impl Into<Endpoint>, Point),
        (target, b): (PaneId, Point),
        vertical: bool,
    ) -> Self {
        let (dx, dy) = if vertical {
            (0, (b.1 - a.1).signum())
        } else {
            ((b.0 - a.0).signum(), 0)
        };
        Self {
            source: Handle {
                endpoint: source.into(),
                point: (a.0 + dx, a.1 + dy),
            },
            target: Handle {
                endpoint: target.into(),
                point: (b.0 - dx, b.1 - dy),
            },
            direction: (dx, dy),
        }
    }

    fn link(self) -> Link {
        (
            self.source.endpoint,
            self.target.endpoint.pane().expect("links end at panes"),
        )
    }

    // Center on the seam between the stroke and the adjacent cell. For
    // one-cell gaps this distinguishes the two ends of the same line.
    fn hit(self, x: f64, y: f64, over: Option<PaneId>) -> Option<(f64, Hover)> {
        let (dx, dy) = self.direction;
        [(self.target, 1.), (self.source, -1.)]
            .into_iter()
            .filter_map(|(end, sign)| {
                if over.is_some_and(|id| Endpoint::Pane(id) != end.endpoint) {
                    return None;
                }
                let u = (end.point.0 as f64 + 0.5 + sign * dx as f64 * 0.5 - x).abs();
                let v = (end.point.1 as f64 + 0.5 + sign * dy as f64 * 0.5 - y).abs();
                (u < 1.0 && v <= 0.65).then_some((
                    u * u + 4. * v * v,
                    Hover {
                        handle: end,
                        connection: Some(self),
                    },
                ))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::compositor) struct Hover {
    pub(in crate::compositor) handle: Handle,
    pub(in crate::compositor) connection: Option<Connection>,
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::compositor) struct Wire {
    // When dragging the source, the fixed end is the receiving component.
    pub(in crate::compositor) from: Handle,
    pub(in crate::compositor) to: Point,
    pub(in crate::compositor) target: Option<Endpoint>,
    // Keep the original connected until the user commits a valid replacement or deletes it.
    pub(in crate::compositor) original: Option<Link>,
    pressed_at: Option<(f64, f64)>,
    keyboard: bool,
}

impl Wire {
    pub(super) fn pointer_drag(self) -> bool {
        !self.keyboard && self.pressed_at.is_some()
    }
    fn start(hover: Hover, pressed_at: (f64, f64)) -> Self {
        let from = match hover.connection {
            Some(c) if c.source == hover.handle => c.target,
            Some(c) => c.source,
            None => hover.handle,
        };
        Self {
            pressed_at: Some(pressed_at),
            keyboard: false,
            from,
            to: hover.handle.point,
            target: None,
            original: hover.connection.map(Connection::link),
        }
    }

    fn moving_source(self) -> bool {
        self.original
            .is_some_and(|(_, target)| self.from.endpoint == Endpoint::Pane(target))
    }

    fn pick_up(&mut self, location: (f64, f64), point: Point) -> bool {
        let Some((x, y)) = self.pressed_at else {
            return false;
        };
        // Use screen pixels so the click tolerance stays the same at every zoom.
        if (x - location.0).hypot(y - location.1) > 5.0 {
            return false;
        }
        self.pressed_at = None;
        self.target = None;
        self.to = point;
        true
    }

    fn picked_link(self) -> Option<Link> {
        self.original.filter(|_| self.pressed_at.is_none())
    }

    fn link(self, end: Endpoint) -> Option<Link> {
        if self.moving_source() || (self.original.is_none() && matches!(end, Endpoint::Widget(_))) {
            Some((end, self.from.endpoint.pane()?))
        } else {
            Some((self.from.endpoint, end.pane()?))
        }
    }
}

fn handles((left, top, w, h): (f64, f64, u16, u16)) -> [Point; 4] {
    let (l, t) = (left.floor() as i64, top.floor() as i64);
    let (r, b) = (l + i64::from(w), t + i64::from(h));
    let (cx, cy) = ((l + r - 1).div_euclid(2), (t + b - 1).div_euclid(2));
    [(l - 1, cy), (r, cy), (cx, t - 1), (cx, b)]
}

/// Place a wire-launched picker on the drop side with a gap so its connector renders.
fn wire_picker_position(
    (left, top, sw, sh): (f64, f64, u16, u16),
    (x, y): (f64, f64),
    (w, h): (u16, u16),
) -> (f64, f64) {
    let (sx, sy) = (left.floor(), top.floor());
    let (sw, sh) = (f64::from(sw), f64::from(sh));
    let (w, h) = (f64::from(w), f64::from(h));
    let (px, py) = if x >= sx + sw {
        (x.max(sx + sw + 2.0), y - h / 2.0)
    } else if x < sx {
        ((x - w).min(sx - w - 2.0), y - h / 2.0)
    } else if y >= sy + sh {
        (x - w / 2.0, y.max(sy + sh + 2.0))
    } else {
        (x - w / 2.0, (y - h).min(sy - h - 2.0))
    };
    (px.round(), py.round())
}

impl State {
    fn link_handle(&self, x: f64, y: f64) -> Option<Handle> {
        if let Some(handle) = self.widget_handle(x, y) {
            return Some(handle);
        }
        let mut nearest = None;
        let mut distance = 5.0;
        // An app shares the position and identity of the shell underneath it.
        for item in self.space.items.iter().rev() {
            let Target::Terminal(pane) = item.target else {
                continue;
            };
            for point in handles(self.space.geometry(item)) {
                let d = (point.0 as f64 + 0.5 - x)
                    .abs()
                    .max(2.0 * (point.1 as f64 + 0.5 - y).abs());
                if d < distance {
                    nearest = Some(Handle {
                        endpoint: pane.into(),
                        point,
                    });
                    distance = d;
                }
            }
        }
        nearest
    }

    fn link_hover(&self, x: f64, y: f64) -> LinkHit {
        let over = match self
            .space
            .at(x, y, &self.window_panes, &self.terminal_visible_panes)
        {
            Some(Target::Terminal(pane)) if self.pane_style.space_frame(false).is_some() => {
                Some(pane)
            }
            Some(_) => return LinkHit::default(),
            None => None,
        };
        let Some(renderer) = &self.terminal_renderer else {
            return LinkHit::default();
        };
        let point = (x.floor() as i64, y.floor() as i64);
        let mut hit = LinkHit {
            header: over.filter(|&id| {
                self.space
                    .item(&Target::Terminal(id))
                    .is_some_and(|item| y.floor() == item.y.floor())
            }),
            ..LinkHit::default()
        };
        let mut nearest = f64::INFINITY;
        // Test the stroke and its ends in one pass. Never inspect strokes
        // through a pane. At crossings, prefer the last line drawn.
        for &c in &renderer.connections {
            if let Some((distance, handle)) = c.hit(x, y, over)
                && distance < nearest
            {
                nearest = distance;
                hit.handle = Some(handle);
                hit.line = Some(c);
            } else if over.is_none() && hit.handle.is_none() && c.contains(point) {
                hit.line = Some(c);
            }
        }
        if over.is_none() && hit.handle.is_none() {
            hit.handle = self.link_handle(x, y).map(|handle| Hover {
                handle,
                connection: None,
            });
        }
        hit
    }

    fn link_destination(&self, location: (f64, f64), x: f64, y: f64) -> Option<Handle> {
        let endpoint = if let Some(h) = self.panel_handle(location) {
            h.endpoint
        } else {
            match self
                .space
                .at(x, y, &self.window_panes, &self.terminal_visible_panes)
            {
                Some(Target::Terminal(id)) => id.into(),
                Some(Target::App(surface)) => self.window_pane_id(&surface)?.into(),
                None => self.link_handle(x, y).filter(|h| h.hit(x, y))?.endpoint,
            }
        };
        self.space
            .guides
            .choices
            .iter()
            .find(|c| c.handle.endpoint == endpoint && c.label.is_some())
            .map(|c| c.handle)
    }

    fn wire_choices(&self, wire: Wire) -> Vec<Choice> {
        let from = wire.from;
        let distance = |&(u, v): &Point| u.abs_diff(from.point.0) + v.abs_diff(from.point.1) * 2;
        let Some(mux) = &self.multiplexer else {
            return vec![];
        };
        // Check the whole upstream set once for every forward drag.
        let mut excluded = rustc_hash::FxHashSet::default();
        let mut stack: Vec<_> = from.endpoint.pane().into_iter().collect();
        while let Some(pane) = stack.pop() {
            if excluded.insert(pane)
                && let Some(p) = mux.pane(pane)
            {
                if wire.moving_source() {
                    stack.extend(
                        mux.panes()
                            .filter_map(|(id, p)| p.sources.contains(&pane).then_some(id)),
                    );
                } else {
                    stack.extend_from_slice(&p.sources);
                }
            }
        }
        let mut choices = Vec::new();
        for item in &self.space.items {
            let Target::Terminal(pane) = item.target else {
                continue;
            };
            if from.endpoint == Endpoint::Pane(pane) {
                continue;
            }
            let point = handles(self.space.geometry(item))
                .into_iter()
                .min_by_key(distance)
                .unwrap();
            let handle = Handle {
                endpoint: pane.into(),
                point,
            };
            let before = choices.len();
            if wire.keyboard
                && let Endpoint::Pane(origin) = from.endpoint
            {
                // Both directions can exist between a component and its terminal.
                for (a, b) in [(origin, pane), (pane, origin)] {
                    if self.connected(a.into(), b) && !mux.pane(b).is_some_and(|p| p.is_dialog()) {
                        let direction = if a == origin { "To" } else { "From" };
                        choices.push(Choice {
                            handle,
                            existing: Some((a.into(), b)),
                            label: Some(format!(
                                " Del disconnect · {direction} {} ",
                                self.notification_title(pane)
                            )),
                        });
                    }
                }
            }
            let Some((source, target)) = wire.link(pane.into()) else {
                continue;
            };
            let label = if self.connected(source, target)
                || (excluded.contains(&pane)
                    && mux.pane(target).is_some_and(|p| p.data_scope().is_some()))
            {
                None
            } else {
                self.endpoint_payload(source, target).map(|payload| {
                    if matches!(source, Endpoint::Widget(_)) {
                        format!(
                            " {} · {payload} ",
                            mux.pane(pane)
                                .and_then(|p| p.component_name())
                                .unwrap_or("Component")
                        )
                    } else {
                        format!(" {} · {payload}  j/k ↵ ", self.notification_title(pane))
                    }
                })
            };
            if choices.len() == before || label.is_some() {
                choices.push(Choice {
                    handle,
                    label,
                    existing: None,
                });
            }
        }
        self.widget_choices(wire, &mut choices);
        // Keep nearby pane targets first so adding bar items does not
        // change the default Enter/Delete action on an existing workflow.
        choices.sort_by_key(|c| {
            (
                c.label.is_none(),
                matches!(c.handle.endpoint, Endpoint::Widget(_)),
                distance(&c.handle.point),
            )
        });
        choices
    }

    pub(in crate::compositor::state) fn link_motion(&mut self, location: (f64, f64)) -> bool {
        let (x, y) = self.space_point(location);
        if let Some((handle, start)) = self.space.widget_press {
            if (start.0 - location.0).hypot(start.1 - location.1) <= 5. {
                return false;
            }
            self.space.widget_press = None;
            self.begin_wire(
                Hover {
                    handle,
                    connection: None,
                },
                start,
            );
        }
        if let Some(mut wire) = self.space.wire {
            if wire.keyboard {
                return true;
            }
            let dest = self.link_destination(location, x, y);
            wire.target = dest.map(|h| h.endpoint);
            wire.to = dest.map_or((x.floor() as i64, y.floor() as i64), |h| h.point);
            if self.space.wire != Some(wire) {
                self.space.wire = Some(wire);
                self.queue_terminal_redraw();
            }
            return true;
        }
        let LinkHit {
            header,
            handle: next,
            line: connection,
        } = if let Some(handle) = self.panel_handle(location) {
            LinkHit {
                header: None,
                handle: Some(Hover {
                    handle,
                    connection: None,
                }),
                line: None,
            }
        } else {
            self.link_hover(x, y)
        };
        self.hover_magnet(header);
        let changed = self.space.guides.hover.as_ref().map(|(c, ..)| *c) != connection;
        if changed {
            self.space.guides.hover = connection.map(|c| {
                let (a, b) = c.link();
                let payload = self
                    .endpoint_payload(a, b)
                    .unwrap_or_else(|| "Pane context".into());
                (
                    c,
                    (x.floor() as i64, y.floor() as i64),
                    format!(
                        "{} → {} · {payload}",
                        self.endpoint_title(a),
                        self.notification_title(b)
                    ),
                )
            });
        }
        if self.space.handle != next || changed {
            self.space.handle = next;
            self.queue_terminal_redraw();
        }
        false
    }

    pub(in crate::compositor::state) fn link_button(
        &mut self,
        location: (f64, f64),
        left: bool,
        pressed: bool,
    ) -> bool {
        let (x, y) = self.space_point(location);
        if self.keyboard_link_active() {
            self.cancel_link();
            return true;
        }
        if let Some(mut wire) = self.space.wire.take() {
            if left && !pressed && wire.pick_up(location, (x.floor() as i64, y.floor() as i64)) {
                if let Some(choice) = self
                    .space
                    .guides
                    .choices
                    .first()
                    .filter(|c| c.label.is_some())
                {
                    wire.target = Some(choice.handle.endpoint);
                    wire.to = choice.handle.point;
                }
                self.space.wire = Some(wire);
            } else if left && let Some(dest) = self.link_destination(location, x, y) {
                self.drop_wire(wire, dest.endpoint);
            } else if left
                && !pressed
                && wire.original.is_none()
                && self
                    .space
                    .at(x, y, &self.window_panes, &self.terminal_visible_panes)
                    .is_none()
                && self.panel_handle(location).is_none()
            {
                match wire.from.endpoint {
                    Endpoint::Pane(id) if !self.can_launch_wire_picker(id) => {}
                    source => self.launch_wire_picker(source, (x, y)),
                }
            } else if left
                && pressed
                && self.panel_handle(location).is_none()
                && let Some(old) = wire.picked_link()
                && self
                    .space
                    .at(x, y, &self.window_panes, &self.terminal_visible_panes)
                    .is_none()
                && self.link_hover(x, y).handle.is_none()
            {
                self.edit_connection(old, None);
            }
            if self.space.wire.is_none() {
                self.space.guides.choices.clear();
            }
            self.queue_terminal_redraw();
            return true;
        }
        if !left || !pressed || self.space.transition.is_some() {
            return false;
        }
        self.space.handle = None;
        let Some(hover) = self.link_hover(x, y).handle else {
            return false;
        };
        if hover.connection.is_none() && !hover.handle.hit(x, y) {
            return false;
        }
        // The extra hit area above a pane's top port can overlap the
        // dashed group handle. Keep the handle draggable along its full width.
        if hover.handle.point.1 != y.floor() as i64 && self.snapshot_at((x, y)).is_some() {
            return false;
        }
        self.begin_wire(hover, location);
        true
    }

    fn can_launch_wire_picker(&self, source: PaneId) -> bool {
        let Some(mux) = &self.multiplexer else {
            return false;
        };
        let Some(origin) = mux.pane(source) else {
            return false;
        };
        if !origin.is_open()
            || self.closing_panes.contains(&source)
            || origin.is_dialog()
            || origin.remote().is_some()
            || origin.component_name().is_some()
        {
            return false;
        }
        !mux.panes().any(|(id, other)| {
            other.is_open()
                && !self.closing_panes.contains(&id)
                && other.component_name().is_some()
                && (other.sources.contains(&source)
                    || other.destination.is_some_and(|d| d.pane == source)
                    || origin.sources.contains(&id)
                    || origin.destination.is_some_and(|d| d.pane == id))
        })
    }

    fn open_wire_picker(&mut self, source: Endpoint) -> Result<PaneId, crate::api::RpcError> {
        use crate::api::RpcError;

        let launch = crate::components::Launch {
            name: "picker",
            confirm: false,
            scope: Default::default(),
            file: None,
            position: None,
        };
        match source {
            Endpoint::Pane(source) => {
                self.open_component_for_pane(launch, source, Some(false))?;
                self.multiplexer
                    .as_ref()
                    .map(|mux| mux.active_pane_id())
                    .ok_or_else(|| RpcError::not_found("picker"))
            }
            Endpoint::Widget(widget) => {
                let name = self
                    .space
                    .widgets
                    .get(widget)
                    .ok_or_else(|| RpcError::not_found("Spacebar item"))?
                    .item
                    .name
                    .clone();
                self.split_component(launch, None, Some(&name))
            }
        }
    }

    fn launch_wire_picker(&mut self, source: Endpoint, drop: (f64, f64)) {
        let source_bounds = source.pane().and_then(|id| {
            self.space
                .item(&Target::Terminal(id))
                .map(|item| self.space.geometry(item))
        });
        let id = match self.open_wire_picker(source) {
            Ok(id) => id,
            Err(error) => {
                self.notify(
                    Kind::Warning,
                    "Could not open Components",
                    error.message,
                    None,
                );
                return;
            }
        };
        if let Some((px, py, w, h)) = self
            .space
            .items
            .iter_mut()
            .find(|item| item.target == Target::Terminal(id))
            .map(|item| {
                let (px, py) = match source_bounds {
                    Some(bounds) => wire_picker_position(bounds, drop, (item.width, item.height)),
                    None => (
                        (drop.0 - f64::from(item.width) / 2.0).round(),
                        (drop.1 - f64::from(item.height) / 2.0).round(),
                    ),
                };
                item.x = px;
                item.y = py;
                item.moved = true;
                (px, py, item.width, item.height)
            })
        {
            let (cols, rows) = self.terminal_size();
            let in_view = px >= self.space.x.floor()
                && py >= self.space.y.floor()
                && px + f64::from(w) <= self.space.x.floor() + f64::from(cols)
                && py + f64::from(h) <= self.space.y.floor() + f64::from(rows);
            if !in_view {
                self.follow_space_pane();
            }
        }
        self.schedule_save();
        if let Err(error) = self.update_space_placements(true) {
            self.stop_with_error(error.context("open wire components picker"));
        }
    }

    fn prepare_wire(&mut self, wire: Wire) {
        self.space.wire = Some(wire);
        self.position_widgets();
        self.space.guides.choices = self.wire_choices(wire);
    }

    fn begin_wire(&mut self, hover: Hover, location: (f64, f64)) {
        self.cancel_space_camera();
        self.space.last_blank_click = None;
        self.space.handle = None;
        let wire = Wire::start(hover, location);
        self.space.guides.hover = None;
        self.prepare_wire(wire);
        self.queue_terminal_redraw();
    }

    fn drop_wire(&mut self, wire: Wire, dest: Endpoint) {
        let Some((source, target)) = wire.link(dest) else {
            return;
        };
        if let Some(old) = wire.original {
            self.edit_connection(old, Some((source, target)));
        } else {
            match self.change_edge(source, target, true) {
                Ok(true) => self.report_edge("Connected", source, target),
                Ok(false) => {}
                Err(error) => self.notify(Kind::Warning, "Invalid connection", error.message, None),
            }
        }
    }

    fn connected(&self, source: Endpoint, target: PaneId) -> bool {
        let source = match source {
            Endpoint::Widget(id) => return self.widget_connected(id, target),
            Endpoint::Pane(id) => id,
        };
        self.multiplexer
            .as_ref()
            .and_then(|m| m.pane(target))
            .is_some_and(|p| p.sources.contains(&source))
            || self
                .multiplexer
                .as_ref()
                .and_then(|m| m.pane(source))
                .and_then(|p| p.destination)
                .is_some_and(|d| d.pane == target)
    }

    fn edit_connection(&mut self, old: Link, new: Option<Link>) {
        if !self.connected(old.0, old.1)
            || old
                .0
                .pane()
                .is_some_and(|p| self.closing_panes.contains(&p))
            || self.closing_panes.contains(&old.1)
        {
            return;
        }
        // Validate and connect first. A rejected drop must leave the graph intact.
        if let Some((source, target)) = new {
            if (source, target) == old {
                return;
            }
            match self.change_edge(source, target, true) {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    self.notify(Kind::Warning, "Invalid connection", error.message, None);
                    return;
                }
            }
        }
        // Replacing a single paste destination already removed its old edge.
        if let Some((source, target)) = new
            && !self.connected(old.0, old.1)
        {
            self.report_edge("Reconnected", source, target);
            return;
        }
        match self.change_edge(old.0, old.1, false) {
            Ok(true) => {
                let (source, target) = new.unwrap_or(old);
                let summary = if new.is_some() {
                    "Reconnected"
                } else {
                    "Disconnected"
                };
                self.report_edge(summary, source, target);
            }
            Ok(false) => {}
            Err(error) => self.notify(Kind::Warning, "Connection changed", error.message, None),
        }
    }

    pub(in crate::compositor::state) fn link_hint(&self) -> Option<&'static str> {
        if self.keyboard_link_active() {
            return None;
        }
        self.space.wire?.picked_link()?;
        Some("Click empty space or Del to disconnect · Esc cancel")
    }

    pub(in crate::compositor::state) fn delete_link(&mut self) -> bool {
        let Some(link) = self.space.wire.and_then(Wire::picked_link) else {
            return false;
        };
        self.cancel_link();
        self.edit_connection(link, None);
        true
    }

    pub(in crate::compositor::state) fn cancel_link(&mut self) -> bool {
        self.space.widget_press = None;
        self.space.handle = None;
        self.space.guides.hover = None;
        self.space.guides.choices.clear();
        if self.space.wire.take().is_none() {
            return false;
        }
        self.queue_terminal_redraw();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_in_either_direction_keeps_the_widget_as_source() {
        let pane = PaneId::first();
        let widget = Endpoint::Widget(17);
        for (endpoint, other) in [(widget, pane.into()), (pane.into(), widget)] {
            let wire = Wire::start(
                Hover {
                    handle: Handle {
                        endpoint,
                        point: (1, 2),
                    },
                    connection: None,
                },
                (0., 0.),
            );
            assert!(wire.link(other) == Some((widget, pane)));
        }
    }

    #[test]
    fn hit_test_follows_the_rendered_elbow_in_both_directions() {
        let a = PaneId::first();
        let b = PaneId::from_external(2).unwrap();
        for (start, end) in [((-6, -3), (3, 2)), ((3, 2), (-6, -3))] {
            let line = Connection::new((a, start), (b, end), false);
            for p in [(-5, -3), (-2, -3), (-2, 0), (-2, 2), (2, 2)] {
                assert!(line.contains(p));
            }
            assert!(!line.contains((0, 0)));
            assert!(!line.contains(start));
        }
    }

    #[test]
    fn dragging_either_end_preserves_the_direction_in_a_one_cell_gap() {
        let source = PaneId::first();
        let target = PaneId::from_external(2).unwrap();
        let other = PaneId::from_external(3).unwrap();
        let c = Connection::new((source, (-2, -3)), (target, (1, -1)), true);
        let drag = |x, y| Wire::start(c.hit(x, y, None).unwrap().1, (x, y));
        let input = drag(1.5, -1.1);
        assert_eq!(input.link(other.into()), Some((source.into(), other)));
        let output = drag(-1.5, -2.0);
        assert_eq!(output.link(other.into()), Some((other.into(), target)));
        assert!(c.hit(-1.5, -2., Some(other)).is_none());
        let c = Connection::new((source, (2, 1)), (target, (4, 1)), false);
        assert_eq!(
            c.hit(3.1, 1.5, None).unwrap().1.handle.endpoint,
            source.into()
        );
        assert_eq!(
            c.hit(3.9, 1.5, None).unwrap().1.handle.endpoint,
            target.into()
        );
    }

    #[test]
    fn clicking_an_endpoint_keeps_the_other_end_and_direction() {
        let a = PaneId::first();
        let b = PaneId::from_external(2).unwrap();
        let c = PaneId::from_external(3).unwrap();
        let link = Connection::new((a, (2, 1)), (b, (8, 1)), false);
        for (x, fixed, expected) in [(3.1, b, (c, b)), (7.9, a, (a, c))] {
            let hover = link.hit(x, 1.5, None).unwrap().1;
            let mut wire = Wire::start(hover, (x, 1.5));
            assert_eq!(wire.picked_link(), None);
            assert!(wire.pick_up((x, 1.5), (x.floor() as i64, 1)));
            assert_eq!(wire.picked_link(), Some((a.into(), b)));
            assert!(!wire.pick_up((x, 1.5), (0, 0)));
            assert_eq!(wire.from.endpoint, fixed.into());
            assert_eq!(wire.link(c.into()), Some((expected.0.into(), expected.1)));
            assert_eq!(wire.to, (x.floor() as i64, 1));
        }
    }

    #[test]
    fn handles_stay_outside_even_and_negative_cell_bounds() {
        assert_eq!(
            handles((-3.5, -1.2, 4, 3)),
            [(-5, -1), (0, -1), (-3, -3), (-3, 1)]
        );
    }

    #[test]
    fn wire_picker_position_stays_clear_of_source_on_every_side() {
        let source = (-10.4, 5.7, 20, 10); // floor => (-11, 5) .. (9, 15)
        let size = (16, 8);
        assert_eq!(
            wire_picker_position(source, (10.0, 10.0), size),
            (11.0, 6.0)
        );
        assert_eq!(
            wire_picker_position(source, (14.0, 10.0), size),
            (14.0, 6.0)
        );
        assert_eq!(
            wire_picker_position(source, (-12.0, 10.0), size),
            (-29.0, 6.0)
        );
        assert_eq!(
            wire_picker_position(source, (0.0, 16.0), size),
            (-8.0, 17.0)
        );
        assert_eq!(wire_picker_position(source, (0.0, 4.0), size), (-8.0, -5.0));
    }
}
