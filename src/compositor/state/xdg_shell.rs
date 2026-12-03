use smithay::{
    desktop::{Space, Window},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Size},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

/// Sends the initial XDG configure with the window's assigned pane size.
pub(super) fn handle_commit(
    space: &Space<Window>,
    surface: &WlSurface,
    pane_size: Option<Size<i32, Logical>>,
) {
    let Some(window) = space.elements().find(|window| {
        window
            .toplevel()
            .is_some_and(|toplevel| toplevel.wl_surface() == surface)
    }) else {
        return;
    };

    if !initial_configure_sent(surface) {
        let toplevel = window
            .toplevel()
            .expect("mapped Wayland window has an XDG toplevel");
        let size = pane_size.or_else(|| {
            space
                .outputs()
                .next()
                .and_then(|output| space.output_geometry(output))
                .map(|geometry| geometry.size)
        });
        toplevel.with_pending_state(|state| state.size = size);
        toplevel.send_configure();
    }
}

/// Requests a new size for a mapped window after its pane geometry changes.
pub(super) fn resize_toplevel(window: &Window, size: Size<i32, Logical>) {
    let Some(toplevel) = window.toplevel() else {
        return;
    };
    if !initial_configure_sent(toplevel.wl_surface()) {
        return;
    }

    toplevel.with_pending_state(|state| state.size = Some(size));
    toplevel.send_pending_configure();
}

/// Reports whether the client has received its first XDG configure.
fn initial_configure_sent(surface: &WlSurface) -> bool {
    with_states(surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .expect("XDG toplevel surface state")
            .lock()
            .expect("XDG toplevel surface state lock")
            .initial_configure_sent
    })
}
