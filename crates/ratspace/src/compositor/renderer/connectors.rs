//! Draw component links below panes, then join them to each pane's own frame.

pub(super) mod rat;
mod route;

use crate::config::TransferStyle;
use route::Route;

use ratatui::{
    buffer::{Buffer, CellDiffOption, CellWidth},
    layout::Rect,
    style::Color,
    symbols::merge::MergeStrategy,
};
use std::{num::NonZeroU16, time::Instant};

use super::{Multiplexer, Pane, PaneId, Space, TerminalRenderer};
use crate::compositor::state::space::{
    SpaceItem, Target,
    links::{Connection, Endpoint},
};

/// Inclusive cell bounds. Keep off-screen endpoints signed until rasterization.
#[derive(Clone, Copy)]
struct Bounds {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl Bounds {
    fn new(left: i64, top: i64, width: u16, height: u16) -> Self {
        Self {
            left,
            top,
            right: left + i64::from(width) - 1,
            bottom: top + i64::from(height) - 1,
        }
    }

    fn transpose(self) -> Self {
        Self {
            left: self.top,
            top: self.left,
            right: self.bottom,
            bottom: self.right,
        }
    }
}

impl From<Rect> for Bounds {
    fn from(rect: Rect) -> Self {
        Self::new(rect.x.into(), rect.y.into(), rect.width, rect.height)
    }
}

struct Port {
    x: i64,
    y: i64,
    vertical: bool,
    mark: Mark,
    highlight: Option<Color>,
}

enum Mark {
    Join(&'static str),
    Arrow(&'static str),
}

impl Port {
    fn join(&self, cells: &mut Buffer) {
        // A top edge is a title strip, so its connector stops one cell above it.
        if matches!(self.mark, Mark::Join("╵")) {
            return;
        }
        if let (Ok(x), Ok(y)) = (u16::try_from(self.x), u16::try_from(self.y))
            && let Some(cell) = cells.cell_mut((x, y))
        {
            if let Some(color) = self.highlight {
                cell.set_fg(color);
            }
            match self.mark {
                Mark::Join(stroke) => cell.merge_symbol(stroke, MergeStrategy::Fuzzy),
                Mark::Arrow(arrow) => {
                    cell.merge_symbol(
                        match arrow {
                            "▸" | "▶" => "╴",
                            "◂" | "◀" => "╶",
                            "▾" | "▼" => "╵",
                            _ => "╷",
                        },
                        MergeStrategy::Fuzzy,
                    );
                    // Overstrike the line in a single cell, even where routes coincide.
                    let Some(stroke @ '─'..='╿') = cell.symbol().chars().next() else {
                        cell.set_symbol(arrow);
                        return;
                    };
                    let symbol = format!("{stroke}{arrow}");
                    cell.set_symbol(&symbol)
                        .set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN))
                }
            };
        }
    }
}

// Round toward the leading edge even when a pane moves through the viewport origin.
fn middle(start: i64, end: i64) -> i64 {
    start + (end - start) / 2
}

/// Route along the larger gap, accounting for tall terminal cells. Transpose
/// vertical links so both orientations share one left-to-right routing rule.
fn route(a: Bounds, b: Bounds, canvas: Option<(&mut Buffer, Color, bool)>) -> Option<[Port; 2]> {
    let dx = (a.left - b.right).max(b.left - a.right);
    let dy = (a.top - b.bottom).max(b.top - a.bottom);
    if dx <= 0 && dy <= 0 {
        return None;
    }
    let vertical = dy > 0 && (dx <= 0 || (dy - 1) * 2 > dx - 1);
    route_along(a, b, vertical, canvas)
}

// The widget handle is already outside the panel. Start one cell inside it
// so even a one-row gap can carry the full elbow and the arrowhead.
fn widget_route(mut a: Bounds, b: Bounds, canvas: (&mut Buffer, Color, bool)) -> Option<[Port; 2]> {
    let step = if a.top < b.top {
        -1
    } else if a.top > b.bottom {
        1
    } else {
        return route(a, b, Some(canvas));
    };
    a.top += step;
    a.bottom += step;
    route_along(a, b, true, Some(canvas))
}

fn route_along(
    mut a: Bounds,
    mut b: Bounds,
    vertical: bool,
    canvas: Option<(&mut Buffer, Color, bool)>,
) -> Option<[Port; 2]> {
    if vertical {
        a = a.transpose();
        b = b.transpose();
    }
    let reversed = a.left > b.left;
    if reversed {
        std::mem::swap(&mut a, &mut b);
    }
    let (start, end) = (a.right, b.left);
    let port = |u, v, mark| {
        let (x, y) = if vertical { (v, u) } else { (u, v) };
        Port {
            x,
            y,
            vertical,
            mark,
            highlight: None,
        }
    };
    let (arrow, tip) = match (vertical, reversed) {
        (false, false) => ("▸", "▶"),
        (false, true) => ("◂", "◀"),
        (true, false) => ("▾", "▼"),
        (true, true) => ("▴", "▲"),
    };
    let mut inline = false;
    let (y1, y2) = if end == start + 1 {
        // Touching frames only have room for a shared join, away from corners.
        let top = a.top.max(b.top) + 1;
        let bottom = a.bottom.min(b.bottom) - 1;
        if top > bottom {
            return None;
        }
        let y = middle(top, bottom);
        (y, y)
    } else {
        let (cells, color, framed) = canvas?;
        let y1 = middle(a.top, a.bottom);
        let y2 = middle(b.top, b.bottom);
        draw_step(cells, color, vertical, (start, y1), (end, y2));
        // Keep downward arrows in the gap, clear of the destination title.
        let (u, v) = if reversed {
            (start + 1, y1)
        } else {
            (end - 1, y2)
        };
        inline = (vertical && !reversed) || !framed;
        if inline {
            port(u, v, Mark::Arrow(tip)).join(cells);
        }
        (y1, y2)
    };
    let mut ports = [
        port(start, y1, Mark::Join(if vertical { "╷" } else { "╶" })),
        port(end, y2, Mark::Join(if vertical { "╵" } else { "╴" })),
    ];
    if reversed {
        ports.reverse();
    }
    if !inline {
        // For touching rows, the upper pane's bottom border is the only free cell.
        let tip = if vertical && !reversed { 0 } else { 1 };
        ports[tip].mark = Mark::Arrow(if vertical {
            if reversed { "▲" } else { "▼" }
        } else {
            arrow
        });
    }
    Some(ports)
}

/// Clip each leg before iterating. Both panes can be far outside the viewport.
fn draw_step(
    cells: &mut Buffer,
    color: Color,
    vertical: bool,
    (start, y1): (i64, i64),
    (end, y2): (i64, i64),
) {
    let (width, height) = (i64::from(cells.area.width), i64::from(cells.area.height));
    let (along, across) = if vertical {
        (height, width)
    } else {
        (width, height)
    };
    if end <= 0 || start >= along - 1 || y1.max(y2) < 0 || y1.min(y2) >= across {
        return;
    }
    let mut put = |u, v, horizontal: &str, transposed: &str| {
        if (0..along).contains(&u) && (0..across).contains(&v) {
            let (x, y, glyph) = if vertical {
                (v, u, transposed)
            } else {
                (u, v, horizontal)
            };
            let cell = &mut cells[(x as u16, y as u16)];
            // Ratatui's merge preserves non-border symbols, including stars.
            if matches!(cell.symbol().chars().next(), Some('─'..='╿')) {
                cell.merge_symbol(glyph, MergeStrategy::Fuzzy);
            } else {
                cell.set_symbol(glyph);
            }
            cell.set_fg(color);
        }
    };
    let mid = middle(start, end);
    for u in (start + 1).max(0)..end.min(along) {
        if y1 == y2 || u != mid {
            put(u, if u < mid { y1 } else { y2 }, "─", "│");
        }
    }
    if y1 == y2 {
        return;
    }
    for v in (y1.min(y2) + 1).max(0)..y1.max(y2).min(across) {
        put(mid, v, "│", "─");
    }
    if y1 < y2 {
        put(mid, y1, "╮", "╰");
        put(mid, y2, "╰", "╮");
    } else {
        put(mid, y1, "╯", "╯");
        put(mid, y2, "╭", "╭");
    }
}

#[derive(Default)]
pub(super) struct Ports(Vec<(PaneId, Port)>);

impl Ports {
    pub(super) fn join(&self, id: PaneId, cells: &mut Buffer) {
        for (pane, port) in &self.0 {
            if *pane == id {
                port.join(cells);
            }
        }
    }
}

pub(super) fn draw_space(
    renderer: &mut TerminalRenderer,
    space: &Space,
    mux: &Multiplexer,
    hidden: &[PaneId],
    now: Instant,
    transfer_style: TransferStyle,
) -> Ports {
    let cell = renderer.cell_pixel_size();
    let cells = &mut renderer.cells;
    let ui = &renderer.ui;
    let framed = renderer.pane_style.space_frame(false).is_some();
    let yellow = renderer.palette.resolve_color(Color::Yellow, ui.text);
    let bounds = |item: &SpaceItem| {
        let (x, y, w, h) = space.geometry_at(item, now);
        Bounds::new(
            x.floor() as i64 - space.x.floor() as i64,
            y.floor() as i64 - space.y.floor() as i64,
            w,
            h,
        )
    };
    renderer.connections.clear();
    let mut ports = Ports::default();
    let mut dots = Vec::new();
    for item in &space.items {
        let Target::Terminal(id) = item.target else {
            continue;
        };
        let Some(pane) = mux.pane(id) else { continue };
        if hidden.contains(&id) && !pane.is_window_only() {
            continue;
        }
        let offset = (space.x.floor() as i64, space.y.floor() as i64);
        let panes = pane.links(id).filter_map(|(source, target)| {
            let outbound = source == id;
            let other = space.item(&Target::Terminal(if outbound { target } else { source }))?;
            mux.pane(source)?;
            let (parent, child) = if outbound {
                (item, other)
            } else {
                (other, item)
            };
            Some((
                Endpoint::Pane(source),
                target,
                bounds(parent),
                bounds(child),
            ))
        });
        let widgets = pane.widget_sources.iter().filter_map(|name| {
            let widget = space.widgets.named(name)?;
            let (x, y) = widget.point?;
            let parent = Bounds::new(x - offset.0, y - offset.1, 1, 1);
            Some((Endpoint::Widget(widget.id), id, parent, bounds(item)))
        });
        for (source, target, parent, child) in panes.chain(widgets) {
            if space
                .wire
                .is_some_and(|wire| wire.original == Some((source, target)))
            {
                continue;
            }
            let active = mux.active_pane_id();
            let focused =
                space.focus.is_some() && (source == Endpoint::Pane(active) || active == target);
            let color = if focused && space.wire.is_none() {
                ui.text
            } else {
                let [r, g, b] = ui.star_medium;
                Color::Rgb(r, g, b)
            };
            let canvas = (&mut *cells, color, framed && !hidden.contains(&target));
            let ports_for_link = match source {
                Endpoint::Widget(_) => widget_route(parent, child, canvas),
                Endpoint::Pane(_) => route(parent, child, Some(canvas)),
            };
            if let Some(mut ends) = ports_for_link {
                let [a, b] = &ends;

                if !pane.is_window_only() {
                    renderer.connections.push(Connection::new(
                        (source, (a.x + offset.0, a.y + offset.1)),
                        (target, (b.x + offset.0, b.y + offset.1)),
                        a.vertical,
                    ));
                }
                // Adjacent panes have no exposed wire to run along.
                if (a.x - b.x).abs() + (a.y - b.y).abs() == 1 {
                    if let Some(step) = renderer.transfers.step(source, target, now, 1) {
                        ends[step as usize].highlight = Some(yellow);
                    }
                } else if transfer_style == TransferStyle::Dot {
                    let path = Route::track(&ends, (1, 1));
                    if let Some(step) = renderer.transfers.step(source, target, now, path.length) {
                        // Keep the dot on the exposed wire, clear of the pane headers.
                        let (x, y) = path.at(step.clamp(1, path.length - 1));
                        if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) {
                            dots.push((x, y));
                        }
                    }
                } else {
                    let path = Route::pixels(&ends, cell);
                    if let Some(step) = renderer.transfers.step(source, target, now, path.length)
                        && let Some(layer) = renderer.rats.layer(&path, step, cell, cells.area)
                    {
                        renderer.pane_fonts.layers.push(layer);
                    }
                }
                if focused
                    && space.wire.is_none()
                    && let Endpoint::Pane(source) = source
                {
                    let (other, rect, arrow) = if active == source {
                        (target, child, "→")
                    } else {
                        (source, parent, "←")
                    };
                    if let Some(neighbor) = mux.pane(other)
                        && let (Ok(x), Ok(y)) =
                            (u16::try_from(rect.left.max(0)), u16::try_from(rect.top - 1))
                        && y < cells.area.height
                        && x < cells.area.width
                        && rect.right > i64::from(x) + 2
                    {
                        let style = ratatui::style::Style::default().fg(yellow);
                        cells.set_string(x, y, arrow, style);
                        cells.set_stringn(
                            x + 2,
                            y,
                            neighbor.label.as_deref().unwrap_or(neighbor.header_title()),
                            (rect.right - i64::from(x) - 2) as usize,
                            style,
                        );
                    }
                }
                let [a, b] = ends;
                match source {
                    Endpoint::Pane(id) => ports.0.push((id, a)),
                    Endpoint::Widget(_) => {
                        if let (Ok(x), Ok(y)) =
                            (u16::try_from(parent.left), u16::try_from(parent.top))
                            && let Some(cell) = cells.cell_mut((x, y))
                            && !cell.symbol().contains(['▼', '▲'])
                        {
                            cell.set_symbol("●")
                                .set_fg(if focused { yellow } else { color });
                        }
                    }
                }
                ports.0.push((target, b));
            }
        }
    }
    // Merge all crossing lines first. Panes drawn later still occlude the pulse.
    for dot in dots {
        if let Some(cell) = cells.cell_mut(dot) {
            cell.set_fg(yellow);
            let mut chars = cell.symbol().chars();
            if let (Some(stroke @ '─'..='╿'), None) = (chars.next(), chars.next()) {
                cell.set_symbol(&format!("{stroke}●"))
                    .set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::MIN));
            }
        }
    }
    ports
}

pub(super) fn draw_wire(renderer: &mut TerminalRenderer, space: &Space) {
    let color = renderer
        .palette
        .resolve_color(Color::Yellow, renderer.ui.text);
    let muted = renderer.ui.muted;
    let cells = &mut renderer.cells;
    let mut caption = |cells: &mut Buffer, (x, y): (i64, i64), label: &str| {
        let width = cells.area.width.min(label.cell_width());
        let x = x.clamp(0, i64::from(cells.area.width - width)) as u16;
        let y = if y <= 0
            || space.widgets.items.iter().any(|w| {
                w.point.is_some_and(|(_, row)| {
                    row - space.y.floor() as i64 == y && y < i64::from(cells.area.height / 2)
                })
            }) {
            y + 1
        } else {
            y - 1
        };
        if let Ok(y) = u16::try_from(y)
            && y < cells.area.height
        {
            // Component images and scaled text are separate pixel layers above the grid.
            renderer.pane_fonts.cover(smithay::utils::Rectangle::new(
                (i32::from(x), i32::from(y)).into(),
                (i32::from(width), 1).into(),
            ));
            cells.set_stringn(
                x,
                y,
                label,
                usize::from(width),
                ratatui::style::Style::default().fg(Color::Black).bg(color),
            );
        }
    };
    let local = |(x, y): (i64, i64)| (x - space.x.floor() as i64, y - space.y.floor() as i64);
    let dot = |cells: &mut Buffer, (x, y), symbol| {
        if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y))
            && let Some(cell) = cells.cell_mut((x, y))
        {
            cell.set_symbol(symbol).set_fg(color);
        }
    };
    if let Some(wire) = space.wire {
        let start = local(wire.from.point);
        let end = local(wire.to);
        let (mut a, mut b) = (start, end);
        let vertical = a.0.abs_diff(b.0) < a.1.abs_diff(b.1) * 2;
        if vertical {
            a = (a.1, a.0);
            b = (b.1, b.0);
        }
        if a.0 > b.0 {
            std::mem::swap(&mut a, &mut b)
        }
        draw_step(cells, color, vertical, a, b);
        for choice in &space.guides.choices {
            let (x, y) = local(choice.handle.point);
            if choice.label.is_some() {
                dot(cells, (x, y), "⬤");
            } else if let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y))
                && let Some(cell) = cells.cell_mut((x, y))
            {
                cell.set_symbol("·").set_fg(muted);
            }
        }
        if let Some(choice) = space.guides.choices.iter().find(|c| wire.selected(c))
            && let Some(label) = &choice.label
        {
            let (mut x, y) = if matches!(wire.from.endpoint, Endpoint::Widget(_)) {
                end
            } else {
                start
            };
            if matches!(wire.from.endpoint, Endpoint::Widget(_))
                || matches!(choice.handle.endpoint, Endpoint::Widget(_))
            {
                x -= i64::from(label.cell_width() / 2);
            }
            caption(
                cells,
                (x, y.clamp(1, i64::from(cells.area.height.max(1)))),
                label,
            );
        } else if !space.guides.choices.iter().any(|c| c.label.is_some()) {
            caption(cells, start, " No compatible panes ");
        }
        dot(cells, start, "●");
        dot(
            cells,
            end,
            if wire.removing() {
                "⊖"
            } else if wire.target.is_some() {
                "⊕"
            } else {
                "○"
            },
        );
    } else {
        if let Some((_, point, label)) = &space.guides.hover {
            caption(cells, local(*point), label);
        }
        let Some(hover) = space.handle else { return };
        dot(
            cells,
            local(hover.handle.point),
            if hover.connection.is_some() {
                "⊖"
            } else {
                "⊕"
            },
        );
    }
}

pub(super) fn join_tiled(
    renderer: &mut TerminalRenderer,
    panes: &[(PaneId, &Pane, Rect)],
    floating: &[PaneId],
    hidden: &[PaneId],
) {
    let now = Instant::now();
    let style = renderer.pane_style;
    let yellow = renderer
        .palette
        .resolve_color(Color::Yellow, renderer.ui.text);
    let framed =
        |id, area| style.has_border(area) && !floating.contains(&id) && !hidden.contains(&id);
    for &(id, pane, area) in panes {
        for (source, target) in pane.links(id) {
            let other = if source == id { target } else { source };
            if framed(id, area)
                && let Some(&(_, _, peer)) = panes.iter().find(|(p, _, _)| *p == other)
                && framed(other, peer)
                && let Some(mut ports) = if source == id {
                    route(area.into(), peer.into(), None)
                } else {
                    route(peer.into(), area.into(), None)
                }
            {
                if let Some(step) = renderer.transfers.step(source, target, now, 1) {
                    ports[step as usize].highlight = Some(yellow);
                }
                for port in ports {
                    port.join(&mut renderer.cells);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::CellWidth;

    #[test]
    fn one_row_between_panel_and_pane_fits_a_widget_link() {
        let mut cells = Buffer::empty(Rect::new(0, 0, 20, 10));
        for (row, arrow) in [(2, '▼'), (7, '▲')] {
            let [start, end] = widget_route(
                Bounds::new(17, row, 1, 1),
                Bounds::new(1, 3, 5, 4),
                (&mut cells, Color::Gray, false),
            )
            .unwrap();
            assert!(start.vertical);
            assert_eq!(end.x, 3);
            assert!(cells[(3, row as u16)].symbol().contains(arrow));
            assert_eq!(cells[(9, row as u16)].symbol(), "─");
        }
    }

    #[test]
    fn touching_frames_join_only_along_the_shared_edge() {
        let mut cells = Buffer::with_lines(["┌──┐   ", "│  │┌─┐", "│  ││ │", "│  │└─┘", "└──┘   "]);
        let a = Bounds::new(0, 0, 4, 5);
        let b = Bounds::new(4, 1, 3, 3);
        let [right, left] = route(b, a, None).unwrap();
        assert_eq!((right.x, left.x), (4, 3));
        right.join(&mut cells);
        left.join(&mut cells);
        assert_eq!(cells[(3, 2)].symbol(), "├◂");
        assert_eq!(cells[(4, 2)].symbol(), "┤");
        assert!(route(a, Bounds::new(4, 3, 3, 3), None).is_none());
        assert!(route(a, Bounds::new(5, 0, 3, 3), None).is_none());
    }

    #[test]
    fn arrow_points_into_the_component_on_every_side() {
        let center = Bounds::new(5, 5, 3, 3);
        for (x, y, tip, arrow) in [
            (10, 5, (9, 6), "─▶"),
            (0, 5, (3, 6), "─◀"),
            (5, 10, (6, 9), "│▼"),
            (5, 0, (6, 3), "│▲"),
        ] {
            let mut cells = Buffer::empty(Rect::new(0, 0, 13, 13));
            let ports = route(
                center,
                Bounds::new(x, y, 3, 3),
                Some((&mut cells, Color::Gray, false)),
            )
            .unwrap();
            for port in ports {
                port.join(&mut cells);
            }
            assert_eq!(cells[tip].symbol(), arrow);
            assert_eq!(cells[tip].cell_width(), 1);
            assert_eq!(cells[((x + 1) as u16, (y + 1) as u16)].symbol(), " ");
        }
    }

    #[test]
    fn vertical_links_leave_the_title_intact() {
        let mut cells = Buffer::with_lines(["     ", "     ", "─────", "Title", "     ", "     "]);
        let a = Bounds::new(0, 0, 5, 3);
        let b = Bounds::new(0, 3, 5, 3);
        for port in route(a, b, None).unwrap() {
            port.join(&mut cells);
        }
        assert!(cells[(2, 2)].symbol().contains('▼'));
        assert_eq!(cells[(2, 3)].symbol(), "t");
    }

    #[test]
    fn framed_arrow_ends_on_destination_without_a_trailing_stroke() {
        let mut cells = Buffer::with_lines(["         ", "  │   │  ", "         "]);
        let [_, tip] = route(
            Bounds::new(0, 0, 3, 3),
            Bounds::new(6, 0, 3, 3),
            Some((&mut cells, Color::Gray, true)),
        )
        .unwrap();
        tip.join(&mut cells);
        assert_eq!(cells[(5, 1)].symbol(), "─");
        assert_eq!(cells[(6, 1)].symbol(), "┤▸");
    }

    #[test]
    fn step_tracks_pane_centers_in_both_orientations() {
        let mut cells = Buffer::empty(Rect::new(0, 0, 9, 9));
        let a = Bounds::new(0, 0, 3, 3);
        let b = Bounds::new(6, 2, 3, 3);
        route(a, b, Some((&mut cells, Color::Reset, false))).unwrap();
        assert_eq!(cells[(3, 1)].symbol(), "─");
        assert_eq!(cells[(4, 1)].symbol(), "╮");
        assert_eq!(cells[(4, 2)].symbol(), "│");
        assert_eq!(cells[(4, 3)].symbol(), "╰");
        assert_eq!(cells[(5, 3)].symbol(), "─▶");
        cells.reset();
        route(b.transpose(), a, Some((&mut cells, Color::Reset, false))).unwrap();
        assert_eq!(cells[(1, 3)].symbol(), "│▲");
        assert_eq!(cells[(1, 4)].symbol(), "╰");
        assert_eq!(cells[(2, 4)].symbol(), "─");
        assert_eq!(cells[(3, 4)].symbol(), "╮");
        assert_eq!(cells[(3, 5)].symbol(), "│");
    }

    #[test]
    fn offscreen_links_cross_and_merge_over_stars() {
        let mut cells = Buffer::with_lines(["   ", " ✦ ", "   "]);
        let a = Bounds::new(-1_000_000_000, 0, 3, 3);
        let b = Bounds::new(1_000_000_000, 0, 3, 3);
        route(a, b, Some((&mut cells, Color::Gray, false))).unwrap();
        route(
            a.transpose(),
            b.transpose(),
            Some((&mut cells, Color::Gray, false)),
        )
        .unwrap();
        assert_eq!(cells[(0, 1)].symbol(), "─");
        assert_eq!(cells[(1, 1)].symbol(), "┼");
        assert_eq!(cells[(1, 2)].symbol(), "│");
        assert_eq!(cells[(1, 1)].fg, Color::Gray);
    }

    #[test]
    fn overlapping_panes_have_no_link() {
        let mut cells = Buffer::empty(Rect::new(0, 0, 8, 8));
        let a = Bounds::new(1, 1, 4, 4);
        let b = Bounds::new(3, 2, 3, 3);
        assert!(route(a, b, Some((&mut cells, Color::Gray, false))).is_none());
        assert_eq!(cells, Buffer::empty(cells.area));
    }
}
