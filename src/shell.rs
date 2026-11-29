use std::{
    collections::HashMap,
    env, fs,
    io::{Read, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::config;

/// A shell's PTY size and optional Zellij pane layout report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShellReport {
    /// Process ID of the reporting interactive Bash shell.
    pub(crate) shell_pid: u32,
    /// Number of PTY rows reported by `stty`.
    pub(crate) rows: u16,
    /// Number of PTY columns reported by `stty`.
    pub(crate) cols: u16,
    /// Zellij pane state, when the shell is running inside a terminal pane.
    pub(crate) zellij_pane: Option<ZellijPane>,
}

/// A report update or removal received from an initialized shell.
pub(crate) enum ShellReportEvent {
    /// Replace the latest metadata for a shell process.
    Update(ShellReport),
    /// Remove metadata for a shell process that has exited.
    Remove(u32),
}

/// Content geometry and visibility of the Zellij pane that owns the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZellijPane {
    /// Stable Zellij pane ID such as `terminal_3`.
    pub(crate) id: String,
    /// Left edge of the pane content in terminal cells.
    pub(crate) x: u16,
    /// Top edge of the pane content in terminal cells.
    pub(crate) y: u16,
    /// Pane content width in terminal cells.
    pub(crate) width: u16,
    /// Pane content height in terminal cells.
    pub(crate) height: u16,
    /// Whether the pane is in the active tab and is not suppressed or collapsed.
    pub(crate) visible: bool,
    /// Whether Zellij currently sends keyboard input to this pane.
    pub(crate) focused: bool,
}

/// Owns the local socket that receives reports from initialized shells.
pub(crate) struct ShellReportServer {
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ShellReportServer {
    /// Creates a private local socket and starts receiving shell reports.
    pub(crate) fn new() -> Result<(Self, Receiver<ShellReportEvent>)> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("read system clock for shell report socket")?
            .as_nanos();
        let directory = env::temp_dir().join(format!(".ratspace-{}-{nonce}", std::process::id()));
        fs::create_dir(&directory).context("create shell report socket directory")?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))
            .context("secure shell report socket directory")?;
        let socket_path = directory.join("shell.sock");
        let listener = UnixListener::bind(&socket_path).context("create shell report socket")?;
        listener
            .set_nonblocking(true)
            .context("configure shell report socket")?;

        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("ratspace-shell-reports".into())
            .spawn(move || {
                let mut reports = HashMap::new();
                while !worker_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if let Some(event) = Self::handle_request(stream, &mut reports)
                                && sender.send(event).is_err()
                            {
                                break;
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            })
            .context("start shell report receiver")?;

        Ok((
            Self {
                socket_path,
                stop,
                worker: Some(worker),
            },
            receiver,
        ))
    }

    /// Returns the private socket path passed to the shell PTY.
    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Applies a shell update or answers a read-only report-list request.
    fn handle_request(
        mut stream: UnixStream,
        reports: &mut HashMap<u32, ShellReport>,
    ) -> Option<ShellReportEvent> {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
        let mut bytes = Vec::new();
        (&mut stream).take(4096).read_to_end(&mut bytes).ok()?;
        let message = std::str::from_utf8(&bytes).ok()?;
        let message = message.trim_end();
        if message == "list" {
            let mut reports: Vec<_> = reports.values().collect();
            reports.sort_by_key(|report| report.shell_pid);
            for report in reports {
                if stream.write_all(report.encode().as_bytes()).is_err() {
                    break;
                }
            }
            return None;
        }
        if let Some(pid) = message.strip_prefix("remove\t") {
            let pid = pid.parse().ok()?;
            reports.remove(&pid);
            return Some(ShellReportEvent::Remove(pid));
        }
        let report = ShellReport::parse(message).ok()?;
        reports.insert(report.shell_pid, report.clone());
        Some(ShellReportEvent::Update(report))
    }
}

impl Drop for ShellReportServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(directory) = self.socket_path.parent() {
            let _ = fs::remove_file(&self.socket_path);
            let _ = fs::remove_dir(directory);
        }
    }
}

impl ShellReport {
    /// Parses the tab-separated report sent by the shell helper command.
    fn parse(message: &str) -> Result<Self> {
        let mut fields = message.split('\t');
        let shell_pid = Self::parse_field::<u32>(&mut fields, "shell PID")?;
        let rows = Self::parse_field::<u16>(&mut fields, "PTY rows")?;
        let cols = Self::parse_field::<u16>(&mut fields, "PTY columns")?;
        let pane_id = fields.next().context("missing Zellij pane ID")?;

        let zellij_pane = if pane_id.is_empty() {
            None
        } else {
            let x = Self::parse_field::<u16>(&mut fields, "Zellij pane x")?;
            let y = Self::parse_field::<u16>(&mut fields, "Zellij pane y")?;
            let width = Self::parse_field::<u16>(&mut fields, "Zellij pane width")?;
            let height = Self::parse_field::<u16>(&mut fields, "Zellij pane height")?;
            let visible = match fields.next().context("missing Zellij visibility")? {
                "1" => true,
                "0" => false,
                value => bail!("invalid Zellij visibility value: {value}"),
            };
            let focused = match fields.next().context("missing Zellij focus state")? {
                "1" => true,
                "0" => false,
                value => bail!("invalid Zellij focus value: {value}"),
            };
            Some(ZellijPane {
                id: pane_id.to_owned(),
                x,
                y,
                width,
                height,
                visible,
                focused,
            })
        };

        if fields.next().is_some() {
            bail!("shell report has extra fields");
        }

        Ok(Self {
            shell_pid,
            rows,
            cols,
            zellij_pane,
        })
    }

    /// Parses the next required numeric field from a report.
    fn parse_field<T: std::str::FromStr>(
        fields: &mut std::str::Split<'_, char>,
        name: &str,
    ) -> Result<T> {
        fields
            .next()
            .with_context(|| format!("missing {name}"))?
            .parse()
            .map_err(|_| anyhow!("invalid {name}"))
    }

    /// Encodes the report as a single line for the private socket.
    fn encode(&self) -> String {
        let mut line = format!("{}\t{}\t{}\t", self.shell_pid, self.rows, self.cols);
        if let Some(pane) = &self.zellij_pane {
            line.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                pane.id,
                pane.x,
                pane.y,
                pane.width,
                pane.height,
                u8::from(pane.visible),
                u8::from(pane.focused),
            ));
        } else {
            line.push('\n');
        }
        line
    }

    /// Builds a shell report from the PTY and Zellij environment.
    fn from_environment() -> Result<Self> {
        Ok(Self {
            shell_pid: Self::read_env(config::RATSPACE_REPORT_PID)?,
            rows: Self::read_env(config::RATSPACE_REPORT_ROWS)?,
            cols: Self::read_env(config::RATSPACE_REPORT_COLS)?,
            zellij_pane: ZellijPane::query(),
        })
    }

    /// Reads and parses one required numeric report field from the environment.
    fn read_env<T: std::str::FromStr>(name: &str) -> Result<T> {
        env::var(name)
            .with_context(|| format!("missing shell report field {name}"))?
            .parse()
            .map_err(|_| anyhow!("invalid shell report field {name}"))
    }
}

/// Prints the reports currently held by the running Ratspace compositor.
pub(crate) fn print_shell_reports() -> Result<()> {
    let socket_path = env::var_os(config::RATSPACE_REPORT_SOCKET)
        .context("no Ratspace report socket; run this command inside Ratspace")?;
    let mut stream =
        UnixStream::connect(socket_path).context("connect to Ratspace report socket")?;
    stream
        .write_all(b"list\n")
        .context("request shell reports from Ratspace")?;
    stream
        .shutdown(Shutdown::Write)
        .context("finish shell report request")?;

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .context("read shell reports from Ratspace")?;
    println!("SHELL PID  PTY SIZE  ZELLIJ PANE  BOUNDS       VISIBLE  FOCUS");
    for line in response.lines() {
        let report = ShellReport::parse(line).context("parse report from Ratspace")?;
        if let Some(pane) = report.zellij_pane {
            println!(
                "{:<10} {:>3}x{:<5} {:<12} {:>3},{:<3} {:>3}x{:<3} {:<7} {}",
                report.shell_pid,
                report.cols,
                report.rows,
                pane.id,
                pane.x,
                pane.y,
                pane.width,
                pane.height,
                if pane.visible { "yes" } else { "no" },
                if pane.focused { "focused" } else { "" },
            );
        } else {
            println!(
                "{:<10} {:>3}x{:<5} {:<12} {:<12} {:<7} {}",
                report.shell_pid, report.cols, report.rows, "-", "-", "-", "-",
            );
        }
    }
    if response.is_empty() {
        println!("No shell reports received yet.");
    }
    Ok(())
}

/// Finds the nearest reporting shell in a Wayland client's Linux process ancestry.
pub(crate) fn reporting_shell_ancestor(
    pid: u32,
    reports: &HashMap<u32, ShellReport>,
) -> Option<u32> {
    let mut current = pid;
    for _ in 0..64 {
        if reports.contains_key(&current) {
            return Some(current);
        }
        let parent = process_parent(current)?;
        if parent == current {
            return None;
        }
        current = parent;
    }
    None
}

/// Reads a process's parent PID from its Linux procfs stat entry.
fn process_parent(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let command_end = stat.rfind(')')?;
    stat.get(command_end + 1..)?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

impl ZellijPane {
    /// Queries Zellij's read-only CLI for this pane's content area and visibility.
    fn query() -> Option<Self> {
        let id = env::var(config::ZELLIJ_PANE_ID).ok()?;
        let numeric_id = id
            .strip_prefix("terminal_")
            .unwrap_or(&id)
            .parse::<u64>()
            .ok()?;
        let panes = Self::query_json(&["action", "list-panes", "--all", "--json"])?;
        let active_tab = Self::query_json(&["action", "current-tab-info", "--json"])?;
        let active_tab_id = Self::number(&active_tab, "tab_id")?;
        let pane = panes.as_array()?.iter().find(|pane| {
            Self::number(pane, "id") == Some(numeric_id)
                && !pane
                    .get("is_plugin")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
        })?;
        let pane_tab_id = Self::number(pane, "tab_id")?;
        let suppressed = pane
            .get("is_suppressed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let collapsed = pane
            .get("is_collapsed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let focused = pane
            .get("is_focused")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        Some(Self {
            id,
            x: Self::dimension(pane, "pane_content_x")?,
            y: Self::dimension(pane, "pane_content_y")?,
            width: Self::dimension(pane, "pane_content_columns")?,
            height: Self::dimension(pane, "pane_content_rows")?,
            visible: pane_tab_id == active_tab_id && !suppressed && !collapsed,
            focused,
        })
    }

    /// Runs one Zellij read command and parses its JSON response.
    fn query_json(arguments: &[&str]) -> Option<Value> {
        let output = Command::new("zellij").args(arguments).output().ok()?;
        if !output.status.success() {
            return None;
        }
        serde_json::from_slice(&output.stdout).ok()
    }

    /// Reads an integer field from Zellij's JSON response.
    fn number(value: &Value, field: &str) -> Option<u64> {
        value
            .get(field)?
            .as_u64()
            .or_else(|| value.get(field)?.as_str()?.parse().ok())
    }

    /// Reads a pane dimension that fits Ratspace's terminal cell coordinate type.
    fn dimension(value: &Value, field: &str) -> Option<u16> {
        u16::try_from(Self::number(value, field)?).ok()
    }
}

/// Prints Bash hooks that report the shell PTY and Zellij pane metadata.
pub(crate) fn bash_init() -> &'static str {
    r#"# Ratspace Bash integration
if [[ $- == *i* && -n ${RATSPACE_REPORT_SOCKET:-} && ${__RATSPACE_BASH_INITIALIZED:-0} != 1 ]]; then
  __RATSPACE_BASH_INITIALIZED=1

  __ratspace_report() {
    local __shell_pid=${1:-$BASHPID}
    local __size __rows __cols
    __size=$(stty size </dev/tty 2>/dev/null) || return
    read -r __rows __cols <<<"$__size"
    [[ $__rows =~ ^[0-9]+$ && $__cols =~ ^[0-9]+$ ]] || return

    local __ratspace_bin=${RATSPACE_BIN:-ratspace}
    RATSPACE_REPORT_PID=$__shell_pid \
      RATSPACE_REPORT_ROWS=$__rows \
      RATSPACE_REPORT_COLS=$__cols \
      "$__ratspace_bin" report >/dev/null 2>&1 || :
  }

  __ratspace_watch() {
    local __shell_pid=$1
    while kill -0 "$__shell_pid" 2>/dev/null; do
      sleep 1
      if ! kill -0 "$__shell_pid" 2>/dev/null; then
        local __ratspace_bin=${RATSPACE_BIN:-ratspace}
        "$__ratspace_bin" report --remove "$__shell_pid" >/dev/null 2>&1 || :
        return
      fi
      __ratspace_report "$__shell_pid"
    done
  }

  __ratspace_saved_winch=$(trap -p WINCH)
  if [[ -n $__ratspace_saved_winch ]]; then
    __ratspace_saved_winch=${__ratspace_saved_winch#trap -- }
    __ratspace_saved_winch=${__ratspace_saved_winch% SIGWINCH}
  fi
  __ratspace_on_winch() {
    __ratspace_report "$BASHPID"
    if [[ -n $__ratspace_saved_winch ]]; then
      eval "$__ratspace_saved_winch"
    fi
  }
  trap '__ratspace_on_winch' WINCH

  if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == 'declare -a'* ]]; then
    PROMPT_COMMAND+=(__ratspace_report)
  else
    PROMPT_COMMAND="${PROMPT_COMMAND:+${PROMPT_COMMAND}; }__ratspace_report"
  fi

  __ratspace_report "$BASHPID"
  if [[ -n ${ZELLIJ_PANE_ID:-} ]] && command -v zellij >/dev/null 2>&1; then
    { __ratspace_watch "$BASHPID" >/dev/null 2>&1 & disown "$!" 2>/dev/null || :; } 2>/dev/null
  fi
fi
"#
}

/// Sends the current Bash report to the running Ratspace compositor.
pub(crate) fn report_current_shell() -> Result<()> {
    let Some(socket_path) = env::var_os(config::RATSPACE_REPORT_SOCKET) else {
        return Ok(());
    };
    let report = ShellReport::from_environment()?;
    let mut stream =
        UnixStream::connect(socket_path).context("connect to Ratspace shell reporter")?;
    stream
        .write_all(report.encode().as_bytes())
        .context("send shell metadata to Ratspace")
}

/// Removes a shell's last report after its Bash process exits.
pub(crate) fn remove_shell_report(shell_pid: u32) -> Result<()> {
    let Some(socket_path) = env::var_os(config::RATSPACE_REPORT_SOCKET) else {
        return Ok(());
    };
    let mut stream =
        UnixStream::connect(socket_path).context("connect to Ratspace shell reporter")?;
    write!(stream, "remove\t{shell_pid}\n").context("remove shell metadata from Ratspace")
}
