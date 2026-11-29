use smithay::{
    desktop::{Space, Window},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Size},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

/// Sends the initial XDG configure when an application surface commits.
pub(super) fn handle_commit(
    space: &Space<Window>,
    surface: &WlSurface,
    size: Size<i32, Logical>,
) -> bool {
    let Some(window) = space.elements().find(|window| {
        window
            .toplevel()
            .is_some_and(|toplevel| toplevel.wl_surface() == surface)
    }) else {
        return false;
    };

    let initial_configure_sent = with_states(surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .expect("XDG toplevel surface state")
            .lock()
            .expect("XDG toplevel surface state lock")
            .initial_configure_sent
    });
    if !initial_configure_sent {
        let toplevel = window
            .toplevel()
            .expect("mapped Wayland window has an XDG toplevel");
        toplevel.with_pending_state(|state| state.size = Some(size));
        toplevel.send_configure();
        return true;
    }
    false
}
