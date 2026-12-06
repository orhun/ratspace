//! Smithay protocol handler implementations for compositor state.

use smithay::{
    backend::allocator::dmabuf::Dmabuf,
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_output, delegate_seat,
    delegate_shm, delegate_viewporter, delegate_xdg_shell,
    desktop::Window,
    input::{Seat, SeatHandler, SeatState},
    reexports::wayland_server::{
        Client, Resource,
        backend::{ClientData, ClientId, DisconnectReason},
        protocol::{wl_buffer, wl_output::WlOutput, wl_surface::WlSurface},
    },
    wayland::{
        buffer::BufferHandler,
        compositor::{CompositorClientState, CompositorHandler, CompositorState},
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::OutputHandler,
        selection::{
            SelectionHandler,
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
                set_data_device_focus,
            },
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use crate::multiplexer::Multiplexer;

use super::State;

/// Releases client buffer resources when their Wayland buffers are destroyed.
impl BufferHandler for State {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

/// Implements surface lifecycle and damage tracking for Wayland clients.
impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        if !smithay::wayland::compositor::is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
                root = parent;
            }
            if let Some(window) = self.space.elements().find(|window| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == &root)
            }) {
                window.on_commit();
            }
        }
        let pane_size = self
            .window_pane_id(surface)
            .and_then(|pane_id| self.pane_bounds(pane_id).map(|(_, size)| size));
        super::xdg_shell::handle_commit(&self.space, surface, pane_size);
        self.space.refresh();
        self.request_redraw();
    }
}

/// Provides shared-memory buffers to Wayland clients.
impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

/// Tracks clients that bind the compositor's output.
impl OutputHandler for State {
    fn output_bound(&mut self, _output: smithay::output::Output, _wl_output: WlOutput) {}
}

/// Routes the Wayland keyboard seat for app focus and shell input.
impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|surface| self.display_handle.get_client(surface.id()).ok());
        set_data_device_focus(&self.display_handle, seat, client);
    }

    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        _image: smithay::input::pointer::CursorImageStatus,
    ) {
    }
}

/// Stores surface bookkeeping for each connected Wayland client.
#[derive(Default)]
pub(super) struct ClientState {
    /// Smithay state associated with the client's compositor surfaces.
    compositor_state: CompositorClientState,
}

/// Receives Wayland client connection and disconnection notifications.
impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

// These macros connect the handlers above to Smithay's Wayland protocol dispatchers.
delegate_compositor!(State);
delegate_shm!(State);
delegate_dmabuf!(State);
delegate_seat!(State);
delegate_output!(State);
delegate_xdg_shell!(State);
delegate_data_device!(State);
delegate_viewporter!(State);

/// Stores per-seat clipboard selection state for connected Wayland clients.
impl SelectionHandler for State {
    type SelectionUserData = ();
}

/// Handles client initiated drag-and-drop requests.
impl ClientDndGrabHandler for State {}

/// Handles compositor initiated drag-and-drop requests.
impl ServerDndGrabHandler for State {}

/// Exposes the Wayland clipboard and data device manager.
impl DataDeviceHandler for State {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

/// Imports client DMA-BUFs into the renderer before accepting them as Wayland buffers.
impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        self.dmabuf_state
            .as_mut()
            .expect("DMA-BUF state is installed with the output backend")
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        if self
            .dmabuf_importer
            .as_ref()
            .is_some_and(|importer| importer(&dmabuf))
        {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }
}

/// Implements the XDG shell lifecycle for native Wayland application windows.
impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface().clone();
        let pane_id = self.multiplexer.as_ref().map(Multiplexer::active_pane_id);
        let location = pane_id
            .and_then(|pane_id| self.pane_bounds(pane_id).map(|(location, _)| location))
            .unwrap_or((0, 0));
        let window = Window::new_wayland_window(surface.clone());
        self.space.map_element(window, location, true);
        if let Some(pane_id) = pane_id {
            self.window_panes.push((wl_surface.clone(), pane_id));
        }
        self.set_app_focus(Some(wl_surface));
        self.space.refresh();
        self.request_redraw();
    }

    fn new_popup(&mut self, _surface: PopupSurface, _positioner: PositionerState) {
        // This step supports top-level windows only; popup surfaces are not mapped yet.
    }

    fn grab(
        &mut self,
        _surface: PopupSurface,
        _seat: smithay::reexports::wayland_server::protocol::wl_seat::WlSeat,
        _serial: smithay::utils::Serial,
    ) {
        // Pointer grabs are outside this keyboard-only milestone.
    }

    fn reposition_request(
        &mut self,
        _surface: PopupSurface,
        _positioner: PositionerState,
        _token: u32,
    ) {
        // Popup repositioning is outside this keyboard-only milestone.
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let wl_surface = surface.wl_surface();
        self.window_panes
            .retain(|(window_surface, _)| window_surface != wl_surface);
        let window = self
            .space
            .elements()
            .find(|window| {
                window
                    .toplevel()
                    .is_some_and(|toplevel| toplevel.wl_surface() == wl_surface)
            })
            .cloned();
        if let Some(window) = window {
            self.space.unmap_elem(&window);
        }
        if self
            .app_focus
            .as_ref()
            .is_some_and(|focus| focus == wl_surface)
        {
            self.set_app_focus(None);
        }
        self.space.refresh();
        self.request_redraw();
    }
}
