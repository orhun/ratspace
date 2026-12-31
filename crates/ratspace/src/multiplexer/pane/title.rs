//! Keep process inspection off the render path, including during Space animations.
use std::{fs, path::Path};

use super::{Content, Pane};

impl Pane {
    pub(crate) fn header_title(&self) -> &str {
        self.terminal()
            .and_then(|terminal| terminal.vi_title())
            .unwrap_or_else(|| self.title())
    }

    pub(crate) fn title(&self) -> &str {
        if self.editor.is_some() {
            "Scrollback"
        } else {
            &self.title
        }
    }

    pub(crate) fn set_component_title(&mut self, caption: &str) -> bool {
        let Some(name) = self.component_name() else {
            return false;
        };
        let mut next = component(name);
        if !caption.is_empty() {
            next.push_str(" • ");
            next.push_str(caption);
        }
        if self.title == next {
            return false;
        }
        self.title = next;
        true
    }

    /// Foreground jobs and directory changes don't always produce PTY output.
    pub(crate) fn refresh_title(&mut self) -> bool {
        let Content::Shell { pty, terminal, .. } = &self.content else {
            return false;
        };
        if self.label.is_some() {
            return false;
        }
        let root = pty.process_id();
        let Some(pid) = pty.foreground_pid().or(root) else {
            return false;
        };
        // A foreground process group can disappear between the ioctl and readlink.
        let Ok(cwd) = fs::read_link(format!("/proc/{pid}/cwd")) else {
            return false;
        };
        let job = (Some(pid) != root)
            .then(|| fs::read_to_string(format!("/proc/{pid}/comm")).ok())
            .flatten();
        let next = if terminal.statuses.codex_active()
            && let Some(name) = terminal.codex_session()
        {
            format!("Codex · {name}")
        } else {
            shell(job.as_deref().or(self.command.as_deref()), &cwd)
        };
        if next == self.title {
            return false;
        }
        self.title = next;
        true
    }
}

fn basename(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

pub(super) fn initial_component(name: &str, cwd: &Path) -> String {
    let mut title = component(name);
    if matches!(
        name,
        "explorer" | "diff" | "watcher" | "runner" | "worktrees"
    ) {
        title.push_str(" • ");
        title.push_str(&cwd.to_string_lossy().replace(char::is_control, ""));
    }
    title
}

fn component(name: &str) -> String {
    if name == "prompt-builder" {
        return "Prompt Builder".into();
    }
    if name == "window-capture" {
        return "Window Capture".into();
    }
    if name == "picker" {
        return "Components".into();
    }
    let mut title = basename(name).replace(char::is_control, "");
    if crate::components::Builtin::recognizes(name) {
        title[..1].make_ascii_uppercase();
    }
    title
}

pub(super) fn shell(job: Option<&str>, cwd: &Path) -> String {
    let mut title = String::new();
    if let Some(job) = job.map(str::trim).filter(|s| !s.is_empty()) {
        title.push_str(basename(job));
        title.push_str(" · ");
    }
    if let Some(home) = dirs::home_dir()
        && let Ok(relative) = cwd.strip_prefix(home)
    {
        title.push('~');
        if !relative.as_os_str().is_empty() {
            title.push('/');
            title.push_str(&relative.to_string_lossy());
        }
    } else {
        title.push_str(&cwd.to_string_lossy());
    }
    title.retain(|c| !c.is_control());
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_project_components_start_with_a_directory() {
        let cwd = Path::new("/work/orbit");
        assert_eq!(initial_component("runner", cwd), "Runner • /work/orbit");
        assert_eq!(initial_component("notifications", cwd), "Notifications");
        assert_eq!(initial_component("picker", cwd), "Components");
        assert_eq!(initial_component("/opt/bin/my-view", cwd), "my-view");
    }

    #[test]
    fn titles_are_single_line_and_keep_the_program_and_project() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(shell(None, &home), "~");
        assert_eq!(shell(None, &home.join("orbit")), "~/orbit");
        assert_eq!(
            shell(Some("/bin/nvim\n"), &home.join("orbit")),
            "nvim · ~/orbit"
        );
        assert_eq!(component("explorer"), "Explorer");
        assert_eq!(component("/opt/bin/my-view"), "my-view");
    }
}
