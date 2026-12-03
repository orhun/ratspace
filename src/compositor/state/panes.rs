//! Shell PTY polling, terminal rendering, and pane geometry.

use anyhow::{Context, Result};
use ratatui::layout::Rect;
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Size},
};

use crate::{
    multiplexer::{Multiplexer, Pane, PaneId, SplitAxis},
    terminal::pty::OutputPoll,
};

use super::State;

impl State {
    /// Drains available shell output, parses it, and redraws changed cells.
    pub(in crate::compositor) fn poll_shell(&mut self) -> Result<()> {
        let mut changed = false;
        let mut layout_changed = false;
        let pane_ids: Vec<_> = self
            .multiplexer
            .as_ref()
            .map(Multiplexer::pane_ids)
            .into_iter()
            .flatten()
            .collect();
        for pane_id in pane_ids {
            loop {
                let output = {
                    let Some(pane) = self
                        .multiplexer
                        .as_mut()
                        .and_then(|multiplexer| multiplexer.pane_mut(pane_id))
                    else {
                        break;
                    };
                    if !pane.is_open() {
                        break;
                    }
                    pane.poll_output()
                };
                match output {
                    OutputPoll::Data(bytes) => {
                        self.multiplexer
                            .as_mut()
                            .and_then(|multiplexer| multiplexer.pane_mut(pane_id))
                            .context("pane disappeared")?
                            .process_output(&bytes)?;
                        changed = true;
                    }
                    OutputPoll::Empty => break,
                    OutputPoll::Closed => {
                        let closed_pane_id = pane_id;
                        let mut pane = self
                            .multiplexer
                            .as_mut()
                            .and_then(|multiplexer| multiplexer.remove_closed_pane(closed_pane_id))
                            .context("closed pane disappeared")?;
                        pane.wait()?;
                        let active_pane_id = self.multiplexer.as_ref().and_then(|multiplexer| {
                            multiplexer
                                .active_pane()
                                .map(|_| multiplexer.active_pane_id())
                        });
                        if let Some(active_pane_id) = active_pane_id {
                            for (_, assigned_pane_id) in &mut self.window_panes {
                                if *assigned_pane_id == closed_pane_id {
                                    *assigned_pane_id = active_pane_id;
                                }
                            }
                        } else {
                            self.window_panes.retain(|(_, assigned_pane_id)| {
                                *assigned_pane_id != closed_pane_id
                            });
                        }
                        layout_changed = true;
                        changed = true;
                        break;
                    }
                }
            }
        }
        if changed {
            if layout_changed {
                self.resize_terminal()?;
            } else {
                self.redraw_terminal()?;
            }
            self.request_redraw();
        }
        if self
            .multiplexer
            .as_ref()
            .is_some_and(Multiplexer::all_panes_closed)
        {
            self.shell_closed = true;
            self.loop_signal.stop();
        }
        Ok(())
    }

    /// Composes all pane screens into the output-sized terminal pixel buffer.
    pub(super) fn redraw_terminal(&mut self) -> Result<()> {
        let Some(multiplexer) = &self.multiplexer else {
            return Ok(());
        };
        let (cols, rows) = self.terminal_size();
        let area = Rect::new(0, 0, cols, rows);
        let panes: Vec<_> = multiplexer
            .arrange(area, self.pane_style.shares_borders())
            .into_iter()
            .filter_map(|(id, pane_area)| {
                multiplexer
                    .pane(id)
                    .map(|pane| (id, pane.terminal().screen(), pane_area))
            })
            .collect();
        let active_pane = multiplexer.active_pane_id();
        let cursor_pane = self.app_focus.is_none().then_some(active_pane);
        self.terminal_renderer
            .as_mut()
            .context("terminal renderer not initialized")?
            .draw_panes(&panes, active_pane, cursor_pane)
    }

    /// Resizes every pane's VT screen and PTY to match its styled content area.
    pub(in crate::compositor) fn resize_terminal(&mut self) -> Result<()> {
        let (cols, rows) = self.terminal_size();
        let pane_areas = self
            .multiplexer
            .as_ref()
            .map(|multiplexer| {
                multiplexer.arrange(
                    Rect::new(0, 0, cols, rows),
                    self.pane_style.shares_borders(),
                )
            })
            .unwrap_or_default();
        for (pane_id, area) in pane_areas {
            let content_area = self.pane_style.inner_area(area);
            if let Some(pane) = self
                .multiplexer
                .as_mut()
                .and_then(|multiplexer| multiplexer.pane_mut(pane_id))
            {
                pane.resize(content_area.width, content_area.height)?;
            }
        }
        self.update_window_placements();
        if self.multiplexer.is_some() && self.terminal_renderer.is_some() {
            self.redraw_terminal()?;
        }
        Ok(())
    }

    /// Converts a pane's content-cell area into Wayland logical coordinates.
    pub(super) fn pane_bounds(&self, pane_id: PaneId) -> Option<((i32, i32), Size<i32, Logical>)> {
        let multiplexer = self.multiplexer.as_ref()?;
        let output = self.output.as_ref()?;
        let output_size = self.space.output_geometry(output)?.size;
        let (cols, rows) = self.terminal_size();
        if cols == 0 || rows == 0 || output_size.w <= 0 || output_size.h <= 0 {
            return None;
        }
        let pane_area = multiplexer
            .arrange(
                Rect::new(0, 0, cols, rows),
                self.pane_style.shares_borders(),
            )
            .into_iter()
            .find_map(|(id, area)| (id == pane_id).then_some(self.pane_style.inner_area(area)))?;
        let project = |start_cell: u16, length: u16, cells: u16, extent: i32| {
            let start_pixel = (i64::from(start_cell) * i64::from(extent) / i64::from(cells)) as i32;
            let end_cell = u32::from(start_cell) + u32::from(length);
            let end_pixel = (i64::from(end_cell) * i64::from(extent) / i64::from(cells)) as i32;
            (start_pixel, end_pixel - start_pixel)
        };
        let (x, width) = project(pane_area.x, pane_area.width, cols, output_size.w);
        let (y, height) = project(pane_area.y, pane_area.height, rows, output_size.h);
        Some(((x, y), (width, height).into()))
    }

    /// Finds the pane assigned to a Wayland surface.
    pub(super) fn window_pane_id(&self, surface: &WlSurface) -> Option<PaneId> {
        self.window_panes
            .iter()
            .find_map(|(window, pane_id)| (window == surface).then_some(*pane_id))
    }

    /// Moves and resizes each application window to its assigned pane.
    fn update_window_placements(&mut self) {
        let windows: Vec<_> = self.space.elements().cloned().collect();
        for window in windows {
            let Some(surface) = window
                .toplevel()
                .map(|toplevel| toplevel.wl_surface().clone())
            else {
                continue;
            };
            let Some(pane_id) = self.window_pane_id(&surface) else {
                continue;
            };
            let Some((location, size)) = self.pane_bounds(pane_id) else {
                continue;
            };
            self.space.map_element(window.clone(), location, false);
            super::xdg_shell::resize_toplevel(&window, size);
        }
        self.space.refresh();
    }

    /// Splits the active pane along its longer pixel dimension.
    pub(super) fn split_active_pane(&mut self) -> Result<()> {
        let (cols, rows) = self.terminal_size();
        let area = Rect::new(0, 0, cols, rows);
        let Some(multiplexer) = &self.multiplexer else {
            return Ok(());
        };
        let active_id = multiplexer.active_pane_id();
        let Some((_, active_area)) = multiplexer
            .arrange(area, self.pane_style.shares_borders())
            .into_iter()
            .find(|(pane_id, _)| *pane_id == active_id)
        else {
            return Ok(());
        };
        let axis = SplitAxis::for_pane(active_area, self.output_size, (cols, rows));
        let dimension = match axis {
            SplitAxis::LeftRight => active_area.width,
            SplitAxis::TopBottom => active_area.height,
        };
        if dimension < 2 {
            return Ok(());
        }

        let share_border = self.pane_style.shares_borders();
        let (existing_pane_area, new_pane_area) = axis.divide(active_area, share_border);
        let existing_content_area = self.pane_style.inner_area(existing_pane_area);
        let new_content_area = self.pane_style.inner_area(new_pane_area);
        if existing_content_area.width == 0
            || existing_content_area.height == 0
            || new_content_area.width == 0
            || new_content_area.height == 0
        {
            return Ok(());
        }
        let pane = Pane::new(
            new_content_area.width,
            new_content_area.height,
            &self.socket_name,
            &self.environment,
        )?;
        self.multiplexer
            .as_mut()
            .and_then(|multiplexer| multiplexer.split_active(pane, axis))
            .context("split active pane")?;
        self.set_app_focus(None);
        self.resize_terminal()?;
        self.request_redraw();
        Ok(())
    }
}
