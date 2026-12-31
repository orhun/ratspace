//! Close application windows through Wayland, never by killing their processes.
use super::{Duration, Instant, Request, Response, Result, State, UnixStream, server};
use smithay::reexports::calloop::{
    LoopHandle,
    timer::{TimeoutAction, Timer},
};
use smithay::wayland::shell::wlr_layer::LayerSurface;

impl State {
    pub(in crate::compositor::state) fn request_upgrade(
        &mut self,
        handle: &LoopHandle<'static, Self>,
        req: Request,
        mut reply: UnixStream,
    ) {
        let fail = move |reply: &mut UnixStream, req: &Request, error: anyhow::Error| {
            let _ = server::write_response(
                reply,
                &Response::error(req.id.clone(), -32000, format!("{error:#}")),
            );
        };
        if let Err(error) = self.upgrade(&req, &reply, true) {
            return fail(&mut reply, &req, error);
        }

        // Keep dispatching input and Wayland events while apps show save dialogs.
        // Never repeat close requests or dismiss windows opened in the meantime.
        let deadline = Instant::now() + Duration::from_secs(12);
        let interval = Duration::from_millis(50);
        let _ = handle.insert_source(Timer::from_duration(interval), move |_, _, state| {
            if state.has_app_windows() && Instant::now() < deadline {
                return TimeoutAction::ToDuration(interval);
            }
            if let Err(error) = state.upgrade(&req, &reply, false) {
                fail(&mut reply, &req, error);
            }
            TimeoutAction::Drop
        });
    }

    fn external_layers(&self) -> impl Iterator<Item = LayerSurface> {
        self.layer_shell_state
            .layer_surfaces()
            .filter(|layer| layer.alive() && !Self::managed_layer(layer))
    }

    pub(super) fn has_app_windows(&self) -> bool {
        !self.window_panes.is_empty()
            || self
                .xdg_shell_state
                .toplevel_surfaces()
                .iter()
                .any(|w| w.alive())
            || self.external_layers().next().is_some()
    }

    pub(super) fn close_app_windows(&self) {
        for window in self.xdg_shell_state.toplevel_surfaces() {
            if window.alive() {
                window.send_close();
            }
        }
        for layer in self.external_layers() {
            layer.send_close();
        }
    }

    pub(super) fn check_app_windows(&self, close_apps: bool) -> Result<()> {
        let windows = self.has_app_windows();
        if close_apps && !windows {
            return Ok(());
        }
        let mut pids = self.wayland_clients.lock().unwrap().clone();
        pids.sort_unstable();
        pids.dedup();
        let mut apps = Vec::new();
        for pid in pids {
            let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok();
            let name = exe
                .as_deref()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str())
                .unwrap_or("Wayland client");
            // Desktop portals keep their connection after a file picker closes.
            // A real chooser window must still block the handoff.
            if name.starts_with("xdg-desktop-portal-") && !self.api.has_window_for_pid(pid) {
                continue;
            }
            let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
            apps.push(format!("{name} (PID {pid})"));
        }
        if !windows && apps.is_empty() {
            return Ok(());
        }
        if apps.is_empty() {
            apps.push("an unidentified Wayland window".into());
        }
        let names = apps.join(", ");
        if close_apps {
            anyhow::bail!(
                "Still open: {names}. Finish closing these windows and retry the upgrade."
            );
        }
        anyhow::bail!(
            "Connected Wayland clients: {names}. Close them or retry with --close-apps. Terminal jobs can stay open."
        )
    }
}
