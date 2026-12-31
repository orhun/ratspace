//! Start the same binary as an independent compositor. No broker stays around.
use std::{
    io::{BufRead, BufReader, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use ratspace_component::workspace::{REQUEST_TIMEOUT, request};
use smithay::reexports::rustix::process::setsid;

use super::{Info, Name, registry};
use crate::{
    compositor::{Compositor, SessionStart},
    config::Config,
    output::headless::VirtualSize,
};

const START_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(clap::Args, Default)]
pub(crate) struct Host {
    pub name: Option<Name>,
    #[arg(long)]
    pub size: Option<VirtualSize>,
    #[arg(long)]
    pub create: bool,
    #[arg(long)]
    pub splash: bool,
    #[arg(long, requires = "name", conflicts_with_all = ["create", "size", "splash"])]
    pub restart_from: Option<PathBuf>,
}

impl Info {
    /// The host acknowledges session.stop only after saving its checkpoint.
    pub fn stop(&self) -> Result<()> {
        let socket = UnixStream::connect(&self.socket).context("connect to session")?;
        request(
            socket,
            "session.stop",
            &serde_json::json!({"name": self.name}),
        )?;
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        while registry::lookup(&self.name)?.is_some_and(|s| s.socket == self.socket) {
            ensure!(
                Instant::now() < deadline,
                "session '{}' is still stopping",
                self.name
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

impl Host {
    pub fn launch(self) -> Result<Info> {
        let Self {
            name,
            size,
            create,
            splash,
            restart_from,
        } = self;
        let deadline = Instant::now() + START_TIMEOUT;
        if restart_from.is_none()
            && let Some(name) = &name
            && let Some(info) = registry::lookup(name)?
        {
            ensure!(!create, "session '{name}' is already running");
            return Ok(info);
        }

        let executable = std::env::current_exe()?;
        // A user scope leaves the login session's cgroup, retaining the caller's
        // environment and working directory. Standalone systems only need setsid.
        let mut command = if dirs::runtime_dir().is_some_and(|p| p.join("systemd/private").exists())
            && std::path::Path::new("/usr/bin/systemd-run").exists()
        {
            let mut scope = Command::new("/usr/bin/systemd-run");
            scope
                .args(["--user", "--scope", "--quiet", "--collect", "--"])
                .arg(&executable);
            scope
        } else {
            Command::new(&executable)
        };

        let (reader, writer) = UnixStream::pair()?;
        command.arg("host");
        // A restart also waits for the old host to checkpoint and release its lease.
        let timeout = if let Some(socket) = &restart_from {
            command.arg("--restart-from").arg(socket);
            START_TIMEOUT + REQUEST_TIMEOUT * 2
        } else {
            START_TIMEOUT
        };
        reader.set_read_timeout(Some(timeout))?;
        if let Some(name) = &name {
            command.arg(name.as_str());
        }
        if splash {
            command.arg("--splash");
        }
        if let Some(size) = size {
            command
                .arg("--size")
                .arg(format!("{}x{}", size.width, size.height));
        }
        if create {
            command.arg("--create");
        }
        command
            .env_remove("RATSPACE_SESSION")
            .env_remove("RATSPACE_SOCKET")
            .env_remove("RATSPACE_PANE")
            .stdin(Stdio::null())
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::null());
        let mut child = command.spawn().context("start Ratspace session host")?;
        drop(command);
        let mut line = String::new();
        if let Err(error) = BufReader::new(reader).read_line(&mut line) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error).context("waiting for session startup");
        }
        if line.is_empty() {
            let status = child.wait()?;
            bail!("session host exited before startup ({status}), try ratspace --headless");
        }
        let reply: serde_json::Value =
            serde_json::from_str(&line).context("invalid startup reply")?;
        if let Some(error) = reply["error"].as_str() {
            let _ = child.wait();
            // Another open can win the lease between our lookup and exec.
            if !create
                && restart_from.is_none()
                && let Some(name) = &name
                && let Some(info) = registry::wait_ready(name, deadline)?
            {
                return Ok(info);
            }
            bail!("{error}");
        }
        Ok(serde_json::from_value(reply)?)
    }

    /// Runs only in the new process. The one-line startup reply never shares
    /// descriptors with the launching terminal, including its redirected stderr.
    pub fn run(self) -> Result<()> {
        let run = || -> Result<()> {
            setsid().context("detach from the launching terminal")?;
            // The caller may be a shell in the very session we are replacing.
            // Validate the new config and detach before asking that host to exit.
            let config = Config::load()?;
            if let Some(socket) = &self.restart_from {
                let name = self.name.as_ref().context("missing session name")?;
                let previous = registry::lookup(name)?
                    .filter(|s| s.socket == *socket)
                    .with_context(|| format!("session '{name}' changed before restart"))?;
                previous.stop()?;
            }
            Compositor::run_headless(&config, self, SessionStart::Background)
        };
        if let Err(error) = run() {
            let _ = writeln!(
                std::io::stdout(),
                "{}",
                serde_json::json!({"error":format!("{error:#}")})
            );
            return Err(error);
        }
        Ok(())
    }
}
