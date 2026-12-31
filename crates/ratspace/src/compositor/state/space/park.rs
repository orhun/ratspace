//! Parking is a graceful xdg close followed by an explicit new launch.
//! Never freeze a client process, replay shell history or execute window titles.
use super::{PaneId, State};
use anyhow::{Context, Result, ensure};
use smithay::{
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

pub(in crate::compositor::state) struct Parked {
    app: String,
    launcher: PathBuf,
    closing: Option<WlSurface>,
    started: Option<Instant>,
    label: String,
}

fn app_name(surface: &WlSurface) -> Option<String> {
    with_states(surface, |states| {
        let data = states
            .data_map
            .get::<XdgToplevelSurfaceData>()?
            .lock()
            .ok()?;
        let name = data.app_id.as_deref()?;
        let name = name.strip_suffix(".desktop").unwrap_or(name);
        valid_name(name).then(|| name.to_owned())
    })
}

fn valid_name(name: &str) -> bool {
    name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn launcher(app: &str) -> Option<PathBuf> {
    let dirs = std::env::var_os("XDG_DATA_DIRS")
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs::data_dir()
        .into_iter()
        .chain(std::env::split_paths(&dirs))
        .filter(|d| d.is_absolute())
        .map(|d| d.join("applications").join(format!("{app}.desktop")))
        .find(|f| f.is_file())
}

impl super::Space {
    pub(in crate::compositor) fn parked_title(&self, id: PaneId) -> Option<&str> {
        let p = self.parked.get(&id)?;
        p.closing.is_none().then_some(&p.label)
    }
}

impl State {
    pub(super) fn parkable(&self, id: PaneId) -> bool {
        self.multiplexer.as_ref().is_some_and(|mux| {
            mux.pane(id)
                .is_some_and(|p| p.terminal().is_some() && p.remote().is_none())
                && !mux
                    .panes()
                    .any(|(_, p)| p.is_window_only() && p.source() == Some(id))
        }) && self.window_panes.iter().filter(|(_, p)| *p == id).count() == 1
    }

    pub(super) fn park_window(&mut self, id: PaneId) -> Result<()> {
        ensure!(self.parkable(id), "Close child windows first");
        let s = self.visible_app(id).context("No app in this pane")?.clone();
        let app = app_name(&s).context("App has no desktop ID")?;
        let launcher = launcher(&app).context("No matching desktop launcher")?;
        let window = self
            .desktop
            .elements()
            .filter_map(|w| w.toplevel())
            .find(|t| t.wl_surface() == &s)
            .context("Window closed")?;
        self.space.parked.insert(
            id,
            Parked {
                label: format!("▶ Reopen {app}"),
                app,
                launcher,
                closing: Some(s),
                started: None,
            },
        );
        window.send_close();
        Ok(())
    }

    pub(in crate::compositor::state) fn park_closed(&mut self, id: PaneId, s: &WlSurface) {
        if let Some(p) = self.space.parked.get_mut(&id)
            && p.closing.as_ref() == Some(s)
        {
            p.closing = None;
        }
    }

    pub(in crate::compositor::state) fn reopen_parked(&mut self, id: PaneId) {
        let Some(p) = self.space.parked.get_mut(&id) else {
            return;
        };
        if p.closing.is_some()
            || p.started
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        p.started = Some(Instant::now());
        let mut cmd = Command::new("gio");
        cmd.arg("launch").arg(&p.launcher);
        self.host.run_background(Some(id), cmd);
    }

    pub(in crate::compositor::state) fn reopen_target(&self, s: &WlSurface) -> Option<PaneId> {
        if self.space.parked.is_empty() {
            return None;
        }
        let name = app_name(s)?;
        self.space
            .parked
            .iter()
            .filter_map(|(id, p)| {
                let time = p.started?;
                (p.app == name
                    && time.elapsed() < Duration::from_secs(12)
                    && !self.window_panes.iter().any(|(_, other)| other == id))
                .then_some((time, *id))
            })
            .min()
            .map(|(_, id)| id)
    }
}

#[test]
fn desktop_names_are_never_paths_or_options() {
    assert!(valid_name("org.mozilla.firefox"));
    for s in ["-a", "../../bin/foo", "foo/bar", "", "a\n"] {
        assert!(!valid_name(s));
    }
}
