//! Only world coordinates survive a restart. Wayland surfaces and animations are transient.
use super::{State, Target, spaced_tabs};
use crate::session::store::{Placement, Space};
use anyhow::Result;
use ratatui::layout::Rect;
use rustc_hash::{FxHashMap, FxHashSet};

impl State {
    pub(in crate::compositor::state) fn save_space(&self, font: f32) -> Space {
        let space = &self.space;
        if !space.visible || matches!(space.transition, Some((_, true))) {
            // Apply the same invalidation as entering Space. Otherwise a split
            // made while tiled can overlap the last saved full-width terminal.
            let (cols, rows) = if space.visible {
                space.layout_size
            } else {
                self.terminal_size()
            };
            let mut valid = FxHashSet::default();
            if !space.saved.is_empty()
                && let Some(mux) = &self.multiplexer
            {
                for (index, panes) in spaced_tabs(mux, Rect::new(0, 0, cols, rows)) {
                    if space
                        .saved_layout
                        .get(index)
                        .is_some_and(|(tab, old)| *tab == index && *old == panes)
                    {
                        valid.extend(panes.into_iter().map(|(id, _)| id));
                    }
                }
            }
            let mut panes = space
                .saved
                .iter()
                .filter(|(id, _)| valid.contains(*id))
                .map(|(&id, &(x, y, w, h))| Placement {
                    id,
                    position: (x, y),
                    size: (w, h),
                })
                .collect::<Vec<_>>();
            panes.sort_unstable_by_key(|p| p.id);
            return Space {
                visible: false,
                grid_font: None,
                camera: space.saved_camera,
                frames: space.frames.clone(),
                bookmarks: space.bookmarks.clone(),
                panes,
            };
        }
        let (cols, rows) = self.terminal_size();
        let center = (
            space.x + f64::from(cols) / 2.,
            space.y + f64::from(rows) / 2.,
        );
        let panes = space
            .items
            .iter()
            .filter_map(|item| {
                let Target::Terminal(id) = item.target else {
                    return None;
                };
                Some(Placement {
                    id,
                    position: (item.x, item.y),
                    size: (item.width, item.height),
                })
            })
            .collect();
        Space {
            visible: true,
            grid_font: (space.entry_font_size != space.mux_font_size)
                .then_some(space.entry_font_size),
            camera: Some(space.tour.as_ref().map_or((center, font), |t| t.origin)),
            frames: space.frames.clone(),
            bookmarks: space.bookmarks.clone(),
            panes,
        }
    }

    pub(in crate::compositor::state) fn restore_space(
        &mut self,
        saved: Space,
        mux_font: f32,
    ) -> Result<()> {
        let (cols, rows) = self.terminal_size();
        let Some(mux) = &self.multiplexer else {
            return Ok(());
        };
        self.space.saved_layout = spaced_tabs(mux, Rect::new(0, 0, cols, rows));
        self.space.saved_camera = saved.camera;
        self.space.bookmarks = saved.bookmarks;
        if !saved.frames.is_empty() {
            let names = crate::session::snapshots::list().unwrap_or_default();
            for frame in saved.frames {
                if names.contains(&frame.name) {
                    self.space.insert_snapshot(
                        frame.name,
                        frame.restored_tab,
                        frame.panes.into_iter().filter(|&id| mux.pane(id).is_some()),
                        Some(frame.color),
                    );
                }
            }
        }
        let mut order = FxHashMap::default();
        for (i, pane) in saved.panes.into_iter().enumerate() {
            if mux.pane(pane.id).is_some() {
                let (x, y) = pane.position;
                let (w, h) = pane.size;
                self.space.saved.insert(pane.id, (x, y, w, h));
                order.insert(pane.id, i);
            }
        }
        if saved.visible {
            self.toggle_space(false)?;
            self.space.mux_font_size = mux_font;
            self.space.items.sort_by_key(|item| match &item.target {
                Target::Terminal(id) => order.get(id).copied(),
                Target::App(_) => None,
            });
            self.update_space_placements(true)?;
        }
        Ok(())
    }
}

/// Inclusive screen cell coordinates. Keep off-screen edges signed when clipping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::compositor) struct Bounds {
    pub left: i64,
    pub top: i64,
    pub right: i64,
    pub bottom: i64,
}

impl Bounds {
    pub(in crate::compositor) fn sign(
        self,
        name: &crate::session::Name,
        cell_height: usize,
    ) -> Option<(i64, i64)> {
        let len = name.as_str().len() as i64 * 8;
        (self.top >= 4
            && crate::compositor::renderer::signs::large(
                name,
                cell_height,
                self.right - self.left + 1,
            ))
        .then_some((
            self.left + (self.right - self.left + 1 - len) / 2,
            self.top - 4,
        ))
    }
}

impl super::Space {
    // Use the panes that will actually be saved. Transient pickers are excluded.
    pub(in crate::compositor::state) fn expansion(
        &self,
        workflow: &crate::multiplexer::snapshot::Workflow,
    ) -> Option<crate::session::Name> {
        let ids = workflow.pane_ids().collect::<FxHashSet<_>>();
        let mut enclosed = self.frames.iter().filter(|frame| {
            frame.panes.len() < ids.len() && frame.panes.iter().all(|id| ids.contains(id))
        });
        let first = enclosed.next()?;
        // Never pick an arbitrary file to overwrite when merging groups.
        enclosed.next().is_none().then(|| first.name.clone())
    }

    pub(in crate::compositor::state) fn track_snapshot(
        &mut self,
        name: crate::session::Name,
        restored_tab: Option<crate::multiplexer::PaneId>,
        ids: impl Iterator<Item = crate::multiplexer::PaneId>,
    ) {
        self.insert_snapshot(name, restored_tab, ids, None);
    }

    fn insert_snapshot(
        &mut self,
        name: crate::session::Name,
        mut restored_tab: Option<crate::multiplexer::PaneId>,
        ids: impl Iterator<Item = crate::multiplexer::PaneId>,
        color: Option<crate::session::profiles::Accent>,
    ) {
        let mut panes: Vec<_> = ids.collect();
        panes.sort_unstable();
        panes.dedup();
        if panes.is_empty() {
            return;
        }
        let color = color.unwrap_or_else(|| {
            self.frames
                .iter()
                .rev()
                .find(|f| f.name == name)
                .map_or_else(
                    || crate::session::profiles::Accent::for_label(name.as_str()),
                    |f| f.color,
                )
        });
        // Only retire fully enclosed live frames. Partial overlaps stay independent.
        self.frames.retain(|frame| {
            let enclosed = frame.panes.iter().all(|id| panes.binary_search(id).is_ok());
            if enclosed && frame.name == name && restored_tab.is_none() {
                restored_tab = frame.restored_tab;
            }
            !enclosed
        });
        self.frames.push(crate::session::store::SnapshotFrame {
            name,
            restored_tab,
            color,
            panes,
        });
    }

    /// The top edge doubles as the handle. Hit-test in the same whole cells
    /// used to paint it, including when a frame is clipped by the viewport.
    pub(in crate::compositor::state) fn snapshot_header(
        &self,
        world: (f64, f64),
        cell_height: usize,
    ) -> Option<usize> {
        let x = (world.0.floor() - self.x.floor()) as i64;
        let y = (world.1.floor() - self.y.floor()) as i64;
        self.frames
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, frame)| {
                let bounds = self.snapshot_bounds(frame.panes.iter().copied())?;
                let sign = bounds
                    .sign(&frame.name, cell_height)
                    .is_some_and(|(left, top)| {
                        (top..bounds.top).contains(&y)
                            && (left..left + 8 * frame.name.as_str().len() as i64).contains(&x)
                    });
                (sign || (y == bounds.top && (bounds.left..=bounds.right).contains(&x)))
                    .then_some(index)
            })
    }

    pub(in crate::compositor) fn pending_snapshot(
        &self,
    ) -> Option<&crate::multiplexer::snapshot::Workflow> {
        use super::super::workflows::selection::Selection;
        let Selection::Name(editor) = self.snapshots.as_ref()? else {
            return None;
        };
        Some(&editor.workflow)
    }

    pub(in crate::compositor) fn snapshot_bounds(
        &self,
        ids: impl Iterator<Item = crate::multiplexer::PaneId>,
    ) -> Option<Bounds> {
        ids.filter_map(|id| {
            let pane = self.item(&Target::Terminal(id))?;
            let x = (pane.x.floor() - self.x.floor()) as i64;
            let y = (pane.y.floor() - self.y.floor()) as i64;
            Some(Bounds {
                left: x - 3,
                top: y - 2,
                right: x + i64::from(pane.width) + 2,
                bottom: y + i64::from(pane.height) + 1,
            })
        })
        .reduce(|a, b| Bounds {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        compositor::state::space::{Space as Canvas, SpaceItem},
        multiplexer::PaneId,
    };

    #[test]
    fn expansion_retires_only_fully_enclosed_frames() {
        let mut space = Canvas::default();
        let a = PaneId::first();
        let b = PaneId::from_external(2).unwrap();
        let c = PaneId::from_external(3).unwrap();
        let d = PaneId::from_external(4).unwrap();
        space.track_snapshot("first".parse().unwrap(), None, [a, b].into_iter());
        space.track_snapshot("other".parse().unwrap(), None, [c, d].into_iter());
        space.track_snapshot("larger".parse().unwrap(), None, [c, b, a].into_iter());
        assert_eq!(space.frames.len(), 2);
        assert_eq!(space.frames[0].name.as_str(), "other");
        assert_eq!(space.frames[1].panes, [a, b, c]);
    }

    #[test]
    fn frame_follows_whole_panes_across_motion_resize_pan_and_close() {
        let mut space = Canvas::default();
        let a = PaneId::first();
        let b = PaneId::from_external(2).unwrap();
        for (id, x, y) in [(a, -2.5, 6.5), (b, 37., -12.)] {
            space.items.push(SpaceItem {
                target: Target::Terminal(id),
                x,
                y,
                width: 20,
                height: 10,
                from: (x, y, 20, 10),
                moved: true,
            });
        }
        let bounds = |s: &Canvas| {
            s.snapshot_bounds(s.frames[0].panes.iter().copied())
                .unwrap()
        };
        space.track_snapshot("pair".parse().unwrap(), None, [a, b].into_iter());
        assert_eq!(
            bounds(&space),
            Bounds {
                left: -6,
                top: -14,
                right: 59,
                bottom: 17
            }
        );
        space.items[1].width = 45;
        space.items[1].y = 23.8;
        space.x = -7.5;
        space.y = 5.2;
        assert_eq!(
            bounds(&space),
            Bounds {
                left: 2,
                top: -1,
                right: 92,
                bottom: 29
            }
        );
        space.track_snapshot("again".parse().unwrap(), None, [b, a].into_iter());
        assert_eq!(space.frames.len(), 1);
        assert_eq!(space.frames[0].name.as_str(), "again");
        assert_eq!(space.snapshot_header((-4.5, 4.9), 20), Some(0));
        assert!(space.snapshot_header((-4.5, 5.), 20).is_none());
        assert!(space.snapshot_header((-7., 4.), 20).is_none());
        space.forget(&Target::Terminal(b));
        assert_eq!(
            bounds(&space),
            Bounds {
                left: 2,
                top: -1,
                right: 27,
                bottom: 12
            }
        );
        space.forget(&Target::Terminal(a));
        assert!(space.frames.is_empty());
    }
}
