//! Native components bundled with Ratspace.
mod automation;
mod clipboard;
mod compare;
mod costs;
mod document;
mod emoji;
pub(crate) mod explorer;
mod images;
mod monitor;
mod notifications;
mod output;
mod picker;
mod ports;
mod processes;
mod prompt_builder;
mod remotes;
mod runner;
mod sessions;
mod snapshots;
mod voice;
mod watcher;
mod window_capture;
mod worktrees;

use clap::ValueEnum;
pub(crate) use emoji::valid_icon;
pub(crate) use images::fit_image;
pub(crate) use monitor::{PANEL, pinned_monitors};
pub(crate) use notifications::signal_notice;
use ratspace_component::{ports::Port, workspace::Scope};

pub(crate) fn check_executable(name: &str) -> Result<(), crate::api::RpcError> {
    use crate::api::RpcError;
    use std::{os::unix::fs::MetadataExt, path::Path};
    let path = Path::new(name);
    if !path.is_absolute() || name.chars().any(char::is_control) {
        return Err(RpcError::invalid(
            "expected a built-in component or an absolute executable path",
        ));
    }
    if std::env::current_exe().is_ok_and(|bin| bin == path) {
        return Err(RpcError::invalid(
            "use a built-in component or a component executable, not Ratspace itself",
        ));
    }
    let metadata = path
        .metadata()
        .map_err(|_| RpcError::not_found("executable"))?;
    if !metadata.is_file()
        || metadata.mode() & 0o100 == 0
        || metadata.uid() != smithay::reexports::rustix::process::geteuid().as_raw()
    {
        return Err(RpcError::invalid(
            "expected an executable owned by the Ratspace user",
        ));
    }
    Ok(())
}

// Editors decide when a plain c is a command rather than typed text.
fn collapse() {
    if let Ok(id) = std::env::var("RATSPACE_PANE") {
        let _ = ratspace_component::workspace::call(
            "component.collapse",
            &serde_json::json!({"id":id}),
        );
    }
}

const DIFF: Port<String> = Port::state("diff");
const TEXT_INPUT: Port<String> = Port::state("text");
const SCREENSHOT: Port<String> = Port::state("screenshot");

/// An absolute path, or the empty string when the selection is a directory.
const FILE: Port<String> = Port::state("file");
const REFRESH: Port<()> = Port::signal("refresh");

#[derive(Clone, Copy)]
pub(crate) struct Launch<'a> {
    pub name: &'a str,
    pub confirm: bool,
    pub scope: Scope,
    pub file: Option<&'a str>,
    pub position: Option<crate::terminal::links::FilePosition>,
}

impl Launch<'_> {
    /// A pane can outlive its directory or lose access to /proc/<pid>/cwd.
    /// Only bundled components may fall back to another working directory.
    pub(crate) fn directory(
        &self,
        cwd: Option<std::path::PathBuf>,
    ) -> anyhow::Result<std::path::PathBuf> {
        if let Some(cwd) = cwd {
            return Ok(cwd);
        }
        if Builtin::recognizes(self.name)
            && let Some(home) = dirs::home_dir().filter(|path| path.is_dir())
        {
            return Ok(home);
        }
        anyhow::bail!("cannot determine source pane directory")
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Builtin {
    /// Browse and preview files
    Explorer,
    /// Compare files and changes
    Diff,
    /// Run commands on events
    Runner,
    /// Watch files for changes
    Watcher,
    /// Desktop alerts and approvals
    #[value(alias = "activity")]
    Notifications,
    /// Compose prompts from inputs
    PromptBuilder,
    /// Dictate or read text aloud
    Voice,
    /// Capture an app, terminal or component
    WindowCapture,
    /// Inspect sockets and local services
    Ports,
    /// Inspect tasks and ports
    Processes,
    /// Open a Git worktree
    Worktrees,
    /// Track spend and tokens
    Costs,
    /// Search and reuse recent copies
    Clipboard,
    /// Insert emoji, kaomoji, Unicode or Nerd Font icons
    Emoji,
    /// Switch or create sessions
    Sessions,
    /// Connect to SSH and P2P desktops
    Remotes,
    /// Save and reopen pane groups
    Snapshots,
    /// Choose a component for this pane
    Picker,
}

pub(crate) use picker::remember;

impl Builtin {
    pub fn catalog() -> Vec<serde_json::Value> {
        Self::value_variants()
            .iter()
            .filter_map(|v| v.to_possible_value())
            .map(|value| {
                serde_json::json!({
                    "name": value.get_name(),
                    "description": value.get_help().map(ToString::to_string)
                })
            })
            .collect()
    }

    pub fn recognizes(name: &str) -> bool {
        Self::from_str(name, false).is_ok()
    }

    pub fn run(self) -> anyhow::Result<()> {
        match self {
            Self::Runner => runner::run(),
            Self::Watcher => watcher::run(),
            Self::PromptBuilder => prompt_builder::run(),
            Self::Voice => voice::run(),
            Self::WindowCapture => window_capture::run(),
            Self::Processes => monitor::system(false),
            Self::Worktrees => monitor::project("No worktrees", worktrees::rows, worktrees::open),
            Self::Costs => monitor::costs(),
            Self::Clipboard => clipboard::run(),
            Self::Emoji => emoji::run(),
            Self::Sessions => sessions::run(),
            Self::Remotes => remotes::run(),
            Self::Snapshots => snapshots::run(),
            Self::Picker => picker::run(),
            Self::Explorer => explorer::run(),
            Self::Diff => compare::run(),
            Self::Notifications => monitor::notifications(),
            Self::Ports => monitor::system(true),
        }
    }
}

/// Reserve the last column only when content actually overflows.
pub(crate) fn scrollbar(
    buf: &mut ratspace_component::prelude::Buffer,
    area: ratspace_component::prelude::Rect,
    total: usize,
    visible: usize,
    offset: usize,
) {
    if area.is_empty() || total <= visible || visible == 0 {
        return;
    }
    let height = usize::from(area.height);
    let thumb = (height * visible / total).max(1);
    let top = (height - thumb) * offset.min(total - visible) / (total - visible);
    for (i, row) in area.rows().enumerate() {
        let active = (top..top + thumb).contains(&i);
        buf[(row.right() - 1, row.y)]
            .set_symbol(if active { "┃" } else { "│" })
            .set_fg(if active {
                monitor::BLUE
            } else {
                monitor::MUTED
            });
    }
}
