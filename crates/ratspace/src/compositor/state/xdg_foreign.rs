//! xdg-foreign v2 protocol with compositor handle lookup for native portal dialogs.
use super::State;
use smithay::{
    reexports::{
        wayland_protocols::xdg::foreign::zv2::server::{
            zxdg_exported_v2::{self, ZxdgExportedV2},
            zxdg_exporter_v2::{self, ZxdgExporterV2},
            zxdg_imported_v2::{self, ZxdgImportedV2},
            zxdg_importer_v2::{self, ZxdgImporterV2},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId, protocol::wl_surface::WlSurface,
        },
    },
    wayland::{compositor, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
};

struct Exported {
    surface: WlSurface,
    children: HashMap<WlSurface, ZxdgImportedV2>,
    imported_by: HashSet<ZxdgImportedV2>,
}

pub(super) struct XdgForeign {
    exported: HashMap<String, Exported>,
}

impl XdgForeign {
    pub(super) fn new(display: &DisplayHandle) -> Self {
        display.create_global::<State, ZxdgExporterV2, _>(1, ());
        display.create_global::<State, ZxdgImporterV2, _>(1, ());
        Self {
            exported: HashMap::new(),
        }
    }

    pub(super) fn exported_surface(&self, handle: &str) -> Option<WlSurface> {
        self.exported
            .get(handle)
            .map(|entry| entry.surface.clone())
            .filter(Resource::is_alive)
    }

    fn revoke(&mut self, handle: &str) {
        if let Some(mut entry) = self.exported.remove(handle) {
            entry.clear_children(None);
            for imported in entry.imported_by {
                if imported.is_alive() {
                    imported.destroyed();
                }
            }
        }
    }

    pub(super) fn remove_toplevel(&mut self, surface: &WlSurface) {
        let handles: Vec<_> = self
            .exported
            .iter_mut()
            .filter_map(|(handle, entry)| {
                entry.children.remove(surface);
                (entry.surface == *surface).then(|| handle.clone())
            })
            .collect();
        for handle in handles {
            self.revoke(&handle);
        }
    }
}

fn new_handle() -> String {
    let mut bytes = [0u8; 16];
    if File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_err()
    {
        bytes = fastrand::u128(..).to_ne_bytes();
    }
    let mut handle = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut handle, "{b:02x}");
    }
    handle
}

fn is_valid_parent(child: &WlSurface, parent: &WlSurface) -> bool {
    if child == parent {
        return false;
    }
    let mut current = Some(parent.clone());
    for _ in 0..64 {
        let Some(surface) = current else {
            return true;
        };
        if surface == *child {
            return false;
        }
        current = compositor::with_states(&surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()?
                .lock()
                .ok()?
                .parent
                .clone()
        });
    }
    false
}

impl Exported {
    fn clear_children(&mut self, only_for: Option<&ZxdgImportedV2>) {
        self.children.retain(|child, owner| {
            if only_for.is_some_and(|res| res != owner) {
                return true;
            }
            if child.is_alive() {
                compositor::with_states(child, |states| {
                    if let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() {
                        let mut role = data.lock().unwrap();
                        if role.parent.as_ref() == Some(&self.surface) {
                            role.parent = None;
                        }
                    }
                });
            }
            false
        });
    }
}

impl GlobalDispatch<ZxdgExporterV2, ()> for State {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgExporterV2>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<ZxdgExporterV2, ()> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgExporterV2,
        request: zxdg_exporter_v2::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_exporter_v2::Request::ExportToplevel { id, surface } = request {
            let handle = new_handle();
            let exported = init.init(id, handle.clone());
            if !state
                .xdg_shell_state
                .toplevel_surfaces()
                .iter()
                .any(|top| top.wl_surface() == &surface)
            {
                resource.post_error(
                    zxdg_exporter_v2::Error::InvalidSurface,
                    "expected an xdg_toplevel",
                );
                return;
            }
            exported.handle(handle.clone());
            state.xdg_foreign_state.exported.insert(
                handle,
                Exported {
                    surface,
                    children: HashMap::new(),
                    imported_by: HashSet::new(),
                },
            );
        }
    }
}

impl Dispatch<ZxdgExportedV2, String> for State {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZxdgExportedV2,
        _: zxdg_exported_v2::Request,
        _: &String,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }

    fn destroyed(state: &mut Self, _: ClientId, _: &ZxdgExportedV2, handle: &String) {
        state.xdg_foreign_state.revoke(handle);
    }
}

impl GlobalDispatch<ZxdgImporterV2, ()> for State {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ZxdgImporterV2>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<ZxdgImporterV2, ()> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ZxdgImporterV2,
        request: zxdg_importer_v2::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_importer_v2::Request::ImportToplevel { id, handle } = request {
            let imported = init.init(id, handle.clone());
            if let Some(entry) = state.xdg_foreign_state.exported.get_mut(&handle) {
                entry.imported_by.insert(imported);
            } else {
                imported.destroyed();
            }
        }
    }
}

impl Dispatch<ZxdgImportedV2, String> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &ZxdgImportedV2,
        request: zxdg_imported_v2::Request,
        handle: &String,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zxdg_imported_v2::Request::SetParentOf { surface: child } = request
            && let Some(parent) = state.xdg_foreign_state.exported_surface(handle)
        {
            let Some(toplevel) = state
                .xdg_shell_state
                .toplevel_surfaces()
                .iter()
                .find(|top| top.wl_surface() == &child)
                .cloned()
            else {
                resource.post_error(
                    zxdg_imported_v2::Error::InvalidSurface,
                    "expected an xdg_toplevel",
                );
                return;
            };
            if !is_valid_parent(&child, &parent) {
                resource.post_error(
                    zxdg_imported_v2::Error::InvalidSurface,
                    "invalid parent relationship",
                );
                return;
            }
            // A second handle for the same parent can supersede an earlier import.
            for entry in state.xdg_foreign_state.exported.values_mut() {
                entry.children.remove(&child);
            }
            let entry = state.xdg_foreign_state.exported.get_mut(handle).unwrap();
            entry.children.insert(child.clone(), resource.clone());
            let changed = compositor::with_states(&child, |states| {
                let data = states.data_map.get::<XdgToplevelSurfaceData>().unwrap();
                let mut role = data.lock().unwrap();
                role.parent.replace(parent.clone()).as_ref() != Some(&parent)
            });
            if changed {
                state.adopt_dialog(&toplevel);
            }
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, resource: &ZxdgImportedV2, handle: &String) {
        if let Some(entry) = state.xdg_foreign_state.exported.get_mut(handle) {
            entry.imported_by.remove(resource);
            entry.clear_children(Some(resource));
        }
    }
}
