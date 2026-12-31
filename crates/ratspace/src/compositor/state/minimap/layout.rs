//! Project terminal cells into physical bar pixels, preserving the cell aspect ratio.
use super::super::{BarPosition, space::Target};
use super::{Pixels, Point, Preview, Scene, State, Tab, Tile};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct World {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl World {
    fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            w: (self.x + self.w).max(other.x + other.w) - x,
            h: (self.y + self.h).max(other.y + other.h) - y,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Projection {
    origin: Point,
    cell: Point,
}

impl Projection {
    fn fit(bounds: World, aspect: f64, width: f64, height: f64, margin: f64) -> Self {
        let scale =
            ((width - 2. * margin) / bounds.w).min((height - 2. * margin) / (bounds.h * aspect));
        let cell = (scale, scale * aspect);
        Self {
            origin: (
                width / 2. - (bounds.x + bounds.w / 2.) * cell.0,
                height / 2. - (bounds.y + bounds.h / 2.) * cell.1,
            ),
            cell,
        }
    }

    fn project(self, area: World) -> Pixels {
        let x = self.origin.0 + area.x * self.cell.0;
        let y = self.origin.1 + area.y * self.cell.1;
        let w = (x + area.w * self.cell.0).round() - x.round();
        let h = (y + area.h * self.cell.1).round() - y.round();
        Pixels::new(
            (x.round() as i32, y.round() as i32).into(),
            ((w as i32).max(2), (h as i32).max(2)).into(),
        )
    }

    pub(super) fn world(self, point: Point) -> Point {
        (
            (point.0 - self.origin.0) / self.cell.0,
            (point.1 - self.origin.1) / self.cell.1,
        )
    }
}

impl Projection {
    fn place_labels(self, tabs: &mut [Tab], groups: Vec<Option<World>>, width: i32, unit: i32) {
        // Vertically stacked groups can share an x coordinate. Spread their
        // labels around that column and use those same centers for picking.
        let mut labels: Vec<_> = tabs
            .iter_mut()
            .zip(groups)
            .filter_map(|(tab, group)| {
                let r = self.project(group?);
                Some((r.loc.x + r.size.w / 2, tab))
            })
            .collect();
        labels.sort_by_key(|(x, _)| *x);
        let gap = (12 * unit).min(width / (labels.len() as i32).max(1));
        let mut last = -gap / 2;
        for (x, tab) in &mut labels {
            last = (*x).max(last + gap);
            tab.center = Some(last);
        }
        let mut end = width - gap / 2;
        for (_, tab) in labels.into_iter().rev() {
            end = tab.center.unwrap().min(end);
            tab.center = Some(end);
            end -= gap;
        }
    }
}

impl State {
    pub(super) fn map_scene(&self, now: Instant) -> Option<Scene> {
        if now < self.minimap_deadline()?
            || !self.panel_visible()
            || self.space.snapshots.is_some()
            || self.cast.picker_cursor().is_some()
            || self.viewing_session()
        {
            return None;
        }
        let cfg = self.bar.panel.as_ref()?;
        let mux = self.multiplexer.as_ref()?;
        let (screen, height) = self.output_size;
        let bar = self.panel_height();
        let space = self.space.visible;
        let h = (bar * if space { 4 } else { 3 }).min(height / 4);
        let unit = ((bar + 8) / 16).max(1);
        if screen < unit * 24 || h < unit * 24 {
            return None;
        }
        let y = match self.bar.position {
            BarPosition::Top => bar,
            BarPosition::Bottom => height - bar - h,
        };
        let (cw, ch) = self.space_cell_size()?;
        let active = mux.active_tab_index();
        let mut tabs: Vec<_> = mux
            .tabs()
            .map(|(_, name)| Tab {
                number: name.parse().unwrap_or_default(),
                center: None,
            })
            .collect();
        // Keep the overlay and its pointer target close to the tab strip.
        // Leave extra panning room in Space even for a single tab.
        let width = if space {
            (screen * 2 / 3).max(5 * h)
        } else {
            h * 2 * tabs.len().max(1) as i32
        }
        .min(screen);
        let x = if cfg.center.iter().any(|name| name == "tabs") {
            (screen - width) / 2
        } else if cfg.left.iter().any(|name| name == "tabs") {
            0
        } else if cfg.right.iter().any(|name| name == "tabs") {
            screen - width
        } else {
            (screen - width) / 2
        };
        let frame = Pixels::new((x, y).into(), (width, h).into());
        let mut panes = Vec::new();
        let mut groups = vec![None; tabs.len()];
        let viewport;
        if space {
            let (cell_w, cell_h) = self.terminal_renderer.as_ref()?.cell_pixel_size();
            viewport = World {
                x: self.space.x,
                y: self.space.y,
                w: f64::from(screen) / cell_w as f64,
                h: f64::from(height) / cell_h as f64,
            };
            for item in &self.space.items {
                // App surfaces and their shells share one footprint.
                let Target::Terminal(id) = item.target else {
                    continue;
                };
                let Some(tab) = mux.tab_for_pane(id) else {
                    continue;
                };
                let rect = World {
                    x: item.x,
                    y: item.y,
                    w: f64::from(item.width),
                    h: f64::from(item.height),
                };
                groups[tab] = Some(groups[tab].map_or(rect, |old: World| old.union(rect)));
                panes.push((tab, id, rect));
            }
        } else {
            let area = self.work_area();
            let w = f64::from(area.width);
            for (tab, cells) in mux.tab_arrangements(area) {
                let x = tab as f64 * w * 1.24;
                groups[tab] = Some(World {
                    x,
                    y: 0.,
                    w,
                    h: f64::from(area.height),
                });
                for (id, rect) in cells {
                    panes.push((
                        tab,
                        id,
                        World {
                            x: x + f64::from(rect.x) - f64::from(area.x),
                            y: f64::from(rect.y) - f64::from(area.y),
                            w: f64::from(rect.width),
                            h: f64::from(rect.height),
                        },
                    ));
                }
            }
            viewport = groups[active]?;
        }
        let bounds = groups
            .iter()
            .flatten()
            .copied()
            .fold(viewport, World::union);
        let projection = self
            .minimap
            .as_ref()
            .filter(|m| {
                // Don't reposition the map under the pointer when the button is
                // released. Fit again if the camera or a pane moves off the map.
                let old = &m.scene;
                let usable = Pixels::from_size((width, h - 10 * unit).into());
                old.frame == frame
                    && old.space == space
                    && (m.drag.is_some()
                        || (space && usable.contains_rect(old.projection.project(bounds))))
            })
            .map(|m| m.scene.projection)
            .unwrap_or_else(|| {
                Projection::fit(
                    bounds,
                    ch / cw,
                    f64::from(width),
                    f64::from(h - 11 * unit),
                    f64::from(6 * unit),
                )
            });
        projection.place_labels(&mut tabs, groups, width, unit);
        let muted = spacebar::rgb(&cfg.theme.muted).ok()?;
        let tiles = panes
            .into_iter()
            .filter_map(|(tab, pane, area)| {
                let source = mux.pane(pane)?;
                let preview = if self.visible_app(pane).is_some() {
                    Preview::Window
                } else if let Some(terminal) = source.terminal() {
                    Preview::Terminal {
                        revision: terminal.revision,
                        scroll: terminal.scroll_offset(),
                    }
                } else {
                    Preview::Component(source.component_revision())
                };
                let color = source
                    .remote()
                    .filter(|_| cfg.tabs.remote_colors)
                    .map_or(muted, |remote| remote.profile.color.rgb());
                Some(Tile {
                    preview,
                    tab,
                    pane,
                    rect: projection.project(area),
                    color,
                    active: tab == active && pane == mux.active_pane_id(),
                })
            })
            .collect();
        Some(Scene {
            frame,
            space,
            projection,
            tiles,
            tabs,
            active,
            viewport: projection.project(viewport),
            unit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_round_trip_preserves_negative_coordinates_and_proportions() {
        let area = World {
            x: -180.,
            y: -50.,
            w: 240.,
            h: 60.,
        };
        let projection = Projection::fit(area, 2., 800., 140., 10.);
        let rect = projection.project(area);
        assert_eq!((rect.size.w, rect.size.h), (240, 120));
        assert_eq!(projection.world((280., 10.)), (-180., -50.));
        assert_eq!(projection.world((400., 70.)), (-60., -20.));
    }

    #[test]
    fn stacked_tab_labels_remain_individually_clickable() {
        let area = World {
            x: 0.,
            y: 0.,
            w: 80.,
            h: 60.,
        };
        let projection = Projection::fit(area, 2., 800., 140., 10.);
        let mut tabs: Vec<_> = (1..=3)
            .map(|number| Tab {
                number,
                center: None,
            })
            .collect();
        projection.place_labels(&mut tabs, vec![Some(area); 3], 800, 2);
        assert_eq!(
            tabs.iter().map(|t| t.center.unwrap()).collect::<Vec<_>>(),
            [400, 424, 448]
        );
    }
}
