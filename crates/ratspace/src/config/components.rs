//! Named components are resolved only against this machine's configuration.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Deserialize, Clone)]
#[serde(default)]
pub(crate) struct Components {
    pub explorer_drag: bool,
    pub remote_reads: Vec<RemoteRead>,
    pub commands: Vec<AllowedCommand>,
    pub registered: BTreeMap<String, Registration>,
}

impl Default for Components {
    fn default() -> Self {
        Self {
            explorer_drag: true,
            remote_reads: Vec::new(),
            commands: Vec::new(),
            registered: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RemoteRead {
    GitStatus,
    ReadFile,
    ReadDir,
    GitDiff,
}

/// The viewer supplies only a name and exact argv. Paths are host-owned.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct AllowedCommand {
    name: String,
    executable: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Registration {
    pub executable: String,
    #[serde(default)]
    pub placement: Placement,
}

#[derive(Debug, Default, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Placement {
    #[default]
    Local,
    Source,
}

fn valid(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

pub(crate) fn registered_id(name: &str) -> Option<&str> {
    name.strip_prefix('@').filter(|id| valid(id))
}

impl Components {
    pub(super) fn validate(&self) -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for cmd in &self.commands {
            ensure!(
                valid(&cmd.name)
                    && Path::new(&cmd.executable).is_absolute()
                    && !cmd.executable.chars().any(char::is_control)
                    && cmd.args.iter().all(|arg| !arg.contains('\0')),
                "component commands need a name, an absolute executable and valid arguments"
            );
            ensure!(
                seen.insert((&cmd.name, &cmd.args)),
                "duplicate component command {}",
                cmd.name
            );
        }
        for (id, entry) in &self.registered {
            ensure!(valid(id), "invalid registered component ID {id:?}");
            ensure!(
                Path::new(&entry.executable).is_absolute()
                    && !entry.executable.chars().any(char::is_control),
                "component @{id} needs an absolute executable path"
            );
        }
        Ok(())
    }

    pub fn command(&self, name: &str, args: &[String]) -> anyhow::Result<std::path::PathBuf> {
        self.commands
            .iter()
            .find(|c| c.name == name && c.args == args)
            .map(|c| std::path::PathBuf::from(&c.executable))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "source host has not allowed this command and arguments in components.commands"
                )
            })
    }

    pub fn get(&self, name: &str) -> Option<&Registration> {
        self.registered.get(registered_id(name)?)
    }

    pub fn allows_launch(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|entry| entry.placement == Placement::Source)
    }

    pub fn catalog(&self) -> Vec<serde_json::Value> {
        let mut entries = crate::components::Builtin::catalog();
        for (id, entry) in &self.registered {
            let description = match entry.placement {
                Placement::Source => "Runs on the source machine",
                Placement::Local => "Runs on this machine",
            };
            entries.push(serde_json::json!({"name":format!("@{id}"),"description":description}));
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_require_an_exact_opt_in() {
        let config: Components = toml::from_str(
            r#"
            [[commands]]
            name = "cargo"
            executable = "/usr/bin/cargo"
            args = ["test"]
        "#,
        )
        .unwrap();
        config.validate().unwrap();
        assert_eq!(
            config.command("cargo", &["test".into()]).unwrap(),
            Path::new("/usr/bin/cargo")
        );
        assert!(config.command("/usr/bin/cargo", &["test".into()]).is_err());
        assert!(
            config
                .command("cargo", &["test".into(), "--help".into()])
                .is_err()
        );
        assert!(
            Components::default()
                .command("cargo", &["test".into()])
                .is_err()
        );
    }

    #[test]
    fn only_explicit_source_registrations_are_remotely_runnable() {
        let config: Components = toml::from_str(
            r#"
            [registered.private]
            executable = "/path/to/private"
            [registered.git-panel]
            executable = "/path/to/panel"
            placement = "source"
        "#,
        )
        .unwrap();
        config.validate().unwrap();
        assert!(config.allows_launch("@git-panel"));
        for name in [
            "@private",
            "@missing",
            "git-panel",
            "/path/to/panel",
            "@../git-panel",
            "@",
        ] {
            assert!(!config.allows_launch(name));
        }
    }
}
