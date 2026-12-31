//! Session-scoped in-process portal backend lifecycle on TTY attachments.
use super::State;
use crate::{
    multiplexer::{Pane, PaneId, SplitAxis},
    portals::{
        self, Appearance, ChooserKind, Control, Event, FileChooserReply, FileChooserRequest,
        FileChooserResponse, FileFilter,
    },
};
use ratatui::layout::Rect;
use smithay::reexports::calloop::{EventLoop, channel};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub(super) struct PortalService {
    generation: u64,
    control: mpsc::Sender<Control>,
}

pub(super) struct PendingFileChooser {
    id: u64,
    pane: PaneId,
    _request_file: tempfile::NamedTempFile,
    result_file: tempfile::NamedTempFile,
    kind: ChooserKind,
    multiple: bool,
    save_files: Vec<String>,
    filters: Vec<FileFilter>,
    reply: async_channel::Sender<FileChooserReply>,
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
                channel::Event::Msg(Event::FileChooser {
                    id,
                    parent_window,
                    request,
                    cancelled,
                    reply,
                }) => state.open_portal_file_chooser(id, &parent_window, request, cancelled, reply),
                channel::Event::Msg(Event::Cancel(id)) => state.cancel_portal_request(id),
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
        match portals::start(
            events.clone(),
            self.appearance,
            self.file_chooser,
            generation,
        ) {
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
        self.cancel_file_choosers();
    }

    fn cancel_file_choosers(&mut self) {
        let pending = std::mem::take(&mut self.pending_choosers);
        for chooser in pending {
            let _ = chooser.reply.try_send(FileChooserReply::Cancelled);
            let _ = self.finish_close_pane(chooser.pane);
        }
    }

    pub(super) fn update_file_chooser(&mut self, mode: crate::config::FileChooserMode) {
        if self.file_chooser == mode {
            return;
        }
        self.file_chooser = mode;
        self.cancel_file_choosers();
        if let Some(portal) = &self.portal {
            let _ = portal.control.send(Control::FileChooser(mode));
        }
        #[cfg(feature = "tty")]
        if self.host.tty {
            super::view::sync_file_chooser(mode);
        }
    }

    pub(super) fn update_portal_appearance(&mut self, next: Appearance) {
        if next == self.appearance {
            return;
        }
        self.appearance = next;
        if let Some(portal) = &self.portal {
            let _ = portal.control.send(Control::Appearance(next));
        }
    }

    fn portal_parent_pane(&self, parent_window: &str) -> Option<PaneId> {
        let handle = parent_window.strip_prefix("wayland:")?;
        let surface = self.xdg_foreign_state.exported_surface(handle)?;
        self.window_pane_id(&surface)
    }

    fn cancel_portal_request(&mut self, id: u64) {
        self.cancel_portal_capture(id);
        if let Some(idx) = self.pending_choosers.iter().position(|c| c.id == id) {
            let chooser = self.pending_choosers.swap_remove(idx);
            let _ = chooser.reply.try_send(FileChooserReply::Cancelled);
            let _ = self.finish_close_pane(chooser.pane);
        }
    }

    pub(super) fn finish_portal_file_chooser(&mut self, pane: PaneId) {
        let Some(idx) = self.pending_choosers.iter().position(|c| c.pane == pane) else {
            return;
        };
        let chooser = self.pending_choosers.swap_remove(idx);
        let reply = match fs::read_to_string(chooser.result_file.path())
            .ok()
            .filter(|text| !text.trim().is_empty())
            .and_then(|text| serde_json::from_str::<FileChooserResponse>(&text).ok())
        {
            Some(response) => {
                let mut paths: Vec<PathBuf> = response
                    .paths
                    .into_iter()
                    .filter(|p| p.is_absolute())
                    .collect();
                match chooser.kind {
                    ChooserKind::Open | ChooserKind::OpenDirectory => {
                        if !chooser.multiple {
                            paths.truncate(1);
                        }
                    }
                    ChooserKind::Save => paths.truncate(1),
                    ChooserKind::SaveFiles => {
                        paths = match paths.first() {
                            Some(dir) if dir.is_dir() => chooser
                                .save_files
                                .iter()
                                .map(|name| dir.join(name))
                                .collect(),
                            _ => Vec::new(),
                        };
                    }
                }
                if paths.is_empty() {
                    FileChooserReply::Cancelled
                } else {
                    let filter = response
                        .filter
                        .and_then(|idx| chooser.filters.get(idx).cloned());
                    FileChooserReply::Selected { paths, filter }
                }
            }
            None => FileChooserReply::Cancelled,
        };
        let _ = chooser.reply.try_send(reply);
    }

    fn open_portal_file_chooser(
        &mut self,
        id: u64,
        parent_window: &str,
        mut request: FileChooserRequest,
        cancelled: Arc<AtomicBool>,
        reply: async_channel::Sender<FileChooserReply>,
    ) {
        if self.file_chooser != crate::config::FileChooserMode::Explorer {
            let _ = reply.try_send(FileChooserReply::Failed);
            return;
        }
        if cancelled.load(Ordering::Acquire) || self.detached() || self.multiplexer.is_none() {
            let _ = reply.try_send(FileChooserReply::Cancelled);
            return;
        }
        if self.space.transition.is_some()
            && let Err(error) = self.finish_space_animations()
        {
            eprintln!("ratspace: finish space animation for file chooser: {error:#}");
        }
        let parent = self
            .portal_parent_pane(parent_window)
            .filter(|pane| !self.closing_panes.contains(pane));
        let cwd = request
            .current_folder
            .clone()
            .filter(|p| p.is_dir())
            .or_else(|| {
                let mux = self.multiplexer.as_ref()?;
                let pane = parent.unwrap_or_else(|| mux.active_pane_id());
                mux.pane(pane)?.working_directory()
            })
            .or_else(dirs::home_dir)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| PathBuf::from("/"));
        request.current_folder = Some(cwd.clone());

        let temp_dir = dirs::runtime_dir()
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let Ok(mut request_file) = tempfile::Builder::new()
            .prefix("ratspace-chooser-req-")
            .tempfile_in(&temp_dir)
        else {
            let _ = reply.try_send(FileChooserReply::Failed);
            return;
        };
        let Ok(result_file) = tempfile::Builder::new()
            .prefix("ratspace-chooser-res-")
            .tempfile_in(&temp_dir)
        else {
            let _ = reply.try_send(FileChooserReply::Failed);
            return;
        };
        if serde_json::to_writer(&mut request_file, &request).is_err()
            || request_file.flush().is_err()
        {
            let _ = reply.try_send(FileChooserReply::Failed);
            return;
        }

        let (cols, rows) = if self.space.visible {
            self.space.layout_size
        } else {
            self.popup_grid()
        };
        let width = ((u32::from(cols) * 72) / 100)
            .max(40)
            .min(u32::from(cols.max(1))) as u16;
        let height = ((u32::from(rows) * 72) / 100)
            .max(14)
            .min(u32::from(rows.max(1))) as u16;
        let size = (width, height);
        let inner = self.pane_style.inner_area(Rect::new(0, 0, width, height));

        let Some(mux) = &self.multiplexer else {
            let _ = reply.try_send(FileChooserReply::Failed);
            return;
        };
        let pane_id = mux.next_pane_id();
        let switching_tab = parent
            .and_then(|p| mux.tab_for_pane(p))
            .is_some_and(|tab| tab != mux.active_tab_index());
        let mut pane = match Pane::file_chooser(
            &cwd,
            &self.host,
            pane_id,
            parent,
            request_file.path(),
            result_file.path(),
        ) {
            Ok(pane) => pane,
            Err(error) => {
                eprintln!("ratspace: open file chooser: {error:#}");
                let _ = reply.try_send(FileChooserReply::Failed);
                return;
            }
        };
        pane.set_component_title(&request.title);
        let _ = pane.resize(inner.width.max(1), inner.height.max(1));

        if !self.space.visible {
            if switching_tab {
                self.tab_transition = None;
                self.pane_animations.clear();
                self.pending_pane_geometry = None;
            } else {
                self.begin_pane_animation();
            }
        }
        let opened = self
            .multiplexer
            .as_mut()
            .and_then(|mux| mux.open_dialog_pane(parent, pane, size, SplitAxis::LeftRight));
        let Some(opened_id) = opened else {
            self.pending_pane_geometry = None;
            let _ = reply.try_send(FileChooserReply::Failed);
            return;
        };
        if self.space.visible {
            self.relocate_space_pane(opened_id);
            let target = super::space::Target::Terminal(opened_id);
            self.space.selected = Some(target.clone());
            self.space_focus(Some(target));
            if let Err(error) = self.update_space_placements(true) {
                eprintln!("ratspace: place file chooser in space: {error:#}");
            }
        } else {
            if !switching_tab {
                self.finish_pane_animation();
            }
            self.set_app_focus(None);
            if let Err(error) = self.resize_terminal() {
                eprintln!("ratspace: resize file chooser: {error:#}");
            }
        }
        self.request_redraw();
        self.pending_choosers.push(PendingFileChooser {
            id,
            pane: opened_id,
            _request_file: request_file,
            result_file,
            kind: request.kind,
            multiple: request.multiple,
            save_files: request.save_files,
            filters: request.filters,
            reply,
        });
    }
}
