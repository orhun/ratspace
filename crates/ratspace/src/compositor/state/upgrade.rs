//! Linux live upgrade. Keep the PID (and parenthood of the PTY jobs), the
//! session lease and the socket identities. No PID or descriptor from a disk
//! checkpoint is ever adopted. The new image validates the handoff before exec.
mod apps;

use super::{Display, EventLoop, PaneId, State, TerminalRenderer, view::LiveViewer};
use crate::{
    api::{Request, Response, server},
    compositor::Compositor,
    config::Config,
    multiplexer::LiveShell,
    session::{
        Info, Lease,
        store::{Desktop, Save, Writer},
        wire,
    },
};
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{MemfdFlags, memfd_create},
    net::{AddressFamily, SocketFlags, SocketType, socketpair, sockopt::socket_peercred},
    process::{Pid, WaitOptions, getpid, waitpid},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Seek, Write},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{fs::MetadataExt, net::UnixStream, process::CommandExt},
    },
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Transfer {
    info: Info,
    config: Option<(std::path::PathBuf, String)>,
    desktop: Desktop,
    next: PaneId,
    shells: BTreeMap<PaneId, LiveShell>,
    viewer: Option<LiveViewer>,
    automatic: bool,
    notifications: bool,
    request: serde_json::Value,
}

impl State {
    // Success here means a graceful close is pending. A completed upgrade
    // replaces the process image and replies from the new host.
    fn upgrade(&mut self, req: &Request, reply: &UnixStream, ask_to_close: bool) -> Result<()> {
        self.sync_session();
        let info = &self.lease.as_ref().context("missing lease")?.info;
        ensure!(
            req.params["name"].as_str() == Some(info.name.as_str()),
            "session name changed"
        );
        // Only the installed Ratspace CLI can request an exec. No caller-supplied path.
        let executable = File::open(
            self.host
                .environment
                .get("RATSPACE_BIN")
                .context("missing host executable")?,
        )?;
        let cli = socket_peercred(reply)?.pid;
        let peer = std::fs::metadata(format!("/proc/{cli}/exe"))?;
        let target = executable.metadata()?;
        ensure!(
            (peer.dev(), peer.ino()) == (target.dev(), target.ino()),
            "run the upgrade with the Ratspace binary installed at the original path"
        );
        ensure!(!self.cast.active(), "stop screen sharing first");
        self.api.check_upgrade()?;
        let mux = self.multiplexer.as_ref().context("no workspace")?;
        ensure!(
            mux.panes().all(|(_, p)| !p.editing_scrollback()),
            "close scrollback editors first"
        );
        ensure!(
            self.pty_reapers.iter().all(|t| t.is_finished()),
            "a terminal is closing, try again"
        );
        let close_apps = req.params["close_apps"] == true;
        if close_apps && ask_to_close && self.has_app_windows() {
            Config::load().context("check configuration before closing apps")?;
            self.close_app_windows();
            return Ok(self.flush_clients()?);
        }
        self.check_app_windows(close_apps)?;
        ensure!(
            mux.panes().all(|(_, p)| !p.is_window_only()),
            "a graphical window is closing, try again"
        );
        // Flush the ordinary recovery checkpoint before freezing the readers.
        let (tx, rx) = mpsc::sync_channel(1);
        self.save_desktop(Save::Requested(tx))?;
        rx.recv_timeout(std::time::Duration::from_secs(2))??;
        let error = self.replace_image(req, reply, executable).unwrap_err();
        if let Some(mux) = &mut self.multiplexer {
            // Even if one thread fails to restart, resume every other shell.
            let mut failure = None;
            for pane in mux.panes_mut() {
                if let Err(e) = pane.resume_reader(&self.host) {
                    failure = Some(e);
                }
            }
            if let Some(e) = failure {
                return Err(e.context(format!(
                    "upgrade aborted ({error:#}), could not resume a PTY"
                )));
            }
        }
        self.request_redraw();
        Err(error)
    }

    fn replace_image(
        &mut self,
        req: &Request,
        reply: &UnixStream,
        executable: File,
    ) -> Result<std::convert::Infallible> {
        let lease = self.lease.as_ref().context("missing lease")?;
        let mut desktop = self.desktop()?;
        let viewer = self.live_viewer()?;
        let mux = self.multiplexer.as_mut().context("no workspace")?;
        if let Some(layout) = &mut desktop.layout {
            layout.prepare_upgrade(mux)?;
        }
        let mut transfer = Transfer {
            info: lease.info.clone(),
            config: Config::read_source(Config::search_dirs())?,
            desktop,
            next: mux.next_pane_id(),
            shells: Default::default(),
            viewer: None,
            automatic: self.automatic_session,
            notifications: self.inbox.signals.is_some(),
            request: req.id.clone(),
        };
        // One private socket carries the descriptor queue across exec. Every
        // descriptor it contains is received CLOEXEC before spawning children.
        let (tx, rx) = socketpair(
            AddressFamily::UNIX,
            SocketType::SEQPACKET,
            SocketFlags::CLOEXEC,
            None,
        )?;
        let tx = UnixStream::from(tx);
        let pass = |fd: &dyn AsFd| wire::send(&tx, &(), Some(fd.as_fd()));
        pass(reply)?;
        pass(&lease.handoff_lock()?)?;
        pass(
            &self
                .checkpoints
                .as_ref()
                .context("missing writer")?
                .handoff_lock()?,
        )?;
        if let Some((view, fd)) = viewer {
            transfer.viewer = Some(view);
            pass(&fd)?;
        }
        let mut history_bytes = 0;
        for (id, pane) in mux.entries_mut() {
            if let Some((shell, master)) = pane.pause_shell()? {
                history_bytes += shell.screen_bytes();
                ensure!(
                    history_bytes <= 64 * 1024 * 1024,
                    "combined terminal history too large to hand off safely"
                );
                transfer.shells.insert(id, shell);
                pass(&master)?;
            }
        }
        let mut file = File::from(memfd_create("ratspace-upgrade", MemfdFlags::CLOEXEC)?);
        {
            let mut writer = io::BufWriter::new(&file);
            serde_json::to_writer(&mut writer, &transfer)?;
            writer.flush()?;
        }
        file.rewind()?;
        // Pin the candidate to this inode even if a concurrent install replaces it.
        let path = format!("/proc/self/fd/{}", executable.as_raw_fd());
        drop(transfer);
        let mut child = Command::new(&path)
            .arg("__check-handoff-v1")
            .stdin(file.try_clone()?)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // Never leave input frozen if the candidate hangs during initialization.
        let deadline = Instant::now() + Duration::from_secs(8);
        while child.try_wait()?.is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                anyhow::bail!("new binary timed out validating the upgrade");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let probe = child.wait_with_output()?;
        ensure!(
            probe.status.success() && probe.stdout == b"ready\n",
            "new binary rejected the upgrade: {}",
            String::from_utf8_lossy(&probe.stderr).trim()
        );
        file.rewind()?;
        pass(&file)?;
        drop(tx);
        ensure!(
            executable.metadata()?.nlink() > 0,
            "installed binary changed during upgrade"
        );
        self.update_widgets(vec![]);
        self.status_provider = None;
        Err(Command::new(path)
            .arg("__adopt-handoff-v1")
            .stdin(Stdio::from(rx))
            .exec()
            .into())
    }
}

pub(crate) fn check() -> Result<()> {
    let data: Transfer = serde_json::from_reader(std::io::stdin().lock())?;
    data.desktop.validate()?;
    ensure!(
        crate::session::lookup(&data.info.name)?.as_ref() == Some(&data.info),
        "session registration changed"
    );
    let config = Config::from_source(data.config)?;
    // Check shortcuts, keyboard layout and renderer without binding a second display.
    let mut event_loop = EventLoop::try_new()?;
    let state = State::new(
        &mut event_loop,
        Display::new()?,
        &config,
        super::view::Role::Viewer(None),
    )?;
    let (w, h) = data.desktop.size;
    let mut renderer = TerminalRenderer::new(w, h, &config, state.pane_style)?;
    renderer.set_font_size(data.desktop.space.grid_font.unwrap_or(data.desktop.font))?;
    println!("ready");
    Ok(())
}

pub(crate) fn adopt() -> Result<()> {
    let socket = io::stdin();
    ensure!(
        socket_peercred(&socket)?.pid == getpid(),
        "expected an in-process handoff"
    );
    let receive = || -> Result<OwnedFd> {
        wire::receive::<()>(&socket)?
            .1
            .context("missing handoff descriptor")
    };
    let mut reply = UnixStream::from(receive()?);
    let lock = File::from(receive()?);
    let writer = File::from(receive()?);
    let mut descriptors = std::collections::VecDeque::new();
    loop {
        match wire::receive::<()>(&socket) {
            Ok((_, Some(fd))) => descriptors.push_back(fd),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            _ => anyhow::bail!("invalid handoff descriptors"),
        }
    }
    let file = File::from(descriptors.pop_back().context("missing live desktop")?);
    let data: Transfer = serde_json::from_reader(io::BufReader::new(file))?;
    ensure!(
        descriptors.len() == data.shells.len() + usize::from(data.viewer.is_some()),
        "invalid terminal count"
    );
    let id = data.request.clone();
    let result = resume(data, lock, writer, descriptors);
    match result {
        Err(e) => {
            let _ =
                server::write_response(&mut reply, &Response::error(id, -32000, format!("{e:#}")));
            Err(e)
        }
        Ok((host, count)) => {
            let _ = server::write_response(
                &mut reply,
                &Response::success(
                    id,
                    serde_json::json!({"upgraded":host.state.lease.as_ref().map(|l|&l.info.name),"terminals":count}),
                ),
            );
            drop(reply);
            host.run_loop()
        }
    }
}

fn resume(
    data: Transfer,
    lock: File,
    writer: File,
    mut descriptors: std::collections::VecDeque<OwnedFd>,
) -> Result<(Compositor, usize)> {
    // exec removes the threads waiting for components, SSH bridges and
    // background Exec commands. Snapshot their PIDs before starting any new
    // children. A blanket waitpid(-1) could steal a terminal's exit status.
    let helpers = std::fs::read_to_string("/proc/thread-self/children")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|s| s.parse::<i32>().ok())
        .filter(|&p| !data.shells.values().any(|shell| shell.pid == p as u32))
        .filter_map(Pid::from_raw)
        .collect();
    let lease = Lease::adopt(data.info, lock)?;
    let writer = Writer::adopt(&lease.info.name, writer)?;
    let config = Config::from_source(data.config)?;
    let mut host = Compositor::initialize(&config, lease, writer, data.desktop.size())?;
    let state = &mut host.state;
    state.inherited_helpers = helpers;
    state.reap_inherited_helpers();
    let viewer = data
        .viewer
        .map(|v| (v, UnixStream::from(descriptors.pop_front().unwrap())));
    let count = data.shells.len();
    let mut panes = BTreeMap::new();
    for ((id, shell), fd) in data.shells.into_iter().zip(descriptors) {
        panes.insert(id, shell.adopt(File::from(fd), &state.host)?);
    }
    if !state.restore_with(data.desktop, panes)? {
        state.multiplexer = Some(crate::multiplexer::Multiplexer::empty(data.next));
    }
    if let Some(mux) = &mut state.multiplexer {
        mux.preserve_next_id(data.next);
    }
    state.automatic_session = data.automatic;
    if data.notifications {
        state.activate_notifications(false);
    }
    let lease = state.lease.as_ref().context("missing lease")?;
    State::listen_for_viewer(&host.event_loop, &lease.info)?;
    lease.publish()?;
    if let Some((view, socket)) = viewer {
        state.resume_viewer(&host.event_loop, view, socket)?;
    }
    Ok((host, count))
}

impl State {
    pub(crate) fn reap_inherited_helpers(&mut self) {
        self.inherited_helpers.retain(|&pid| {
            matches!(
                waitpid(Some(pid), WaitOptions::NOHANG),
                Ok(None) | Err(rustix::io::Errno::INTR)
            )
        });
    }
}
