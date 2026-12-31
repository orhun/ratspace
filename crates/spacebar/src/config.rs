//! Shared configuration for the standalone client and Ratspace's bundled client.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
    pub details: Vec<String>,
    pub integration: bool,
    pub on_click: BTreeMap<String, Vec<String>>,
    pub position: Position,
    pub theme: Theme,
    pub tabs: Tabs,
    pub clock: Clock,
    pub cpu: Gauge<90>,
    pub memory: Gauge<90>,
    pub temperature: Gauge<80>,
    pub volume: Volume,
    pub battery: Battery,
    pub disk: Disk,
    pub activity: Activity,
    pub custom: BTreeMap<String, Custom>,
    pub i3status: Provider,
}

/// Component names may also be pinned without a live pane.
pub(crate) fn component_label(name: &str) -> Option<&str> {
    Some(match name {
        "costs" => "Costs",
        "notifications" => "Notifications",
        "ports" => "Ports",
        "processes" => "Processes",
        "worktrees" => "Worktrees",
        "runner" => "Runner",
        "voice" => "Voice",
        "watcher" => "Watcher",
        "diff" => "Diff",
        _ => name.strip_prefix('@').filter(|id| {
            (1..=64).contains(&id.len())
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        })?,
    })
}

fn system_widget(name: &str) -> bool {
    matches!(
        name,
        "clock"
            | "battery"
            | "network"
            | "volume"
            | "cpu"
            | "memory"
            | "temperature"
            | "disk"
            | "bluetooth"
    )
}

fn names(input: &str) -> Vec<String> {
    input.split_whitespace().map(str::to_owned).collect()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            left: names("session remotes activity live"),
            center: names("tabs"),
            right: names("network bluetooth cpu memory disk volume battery clock"),
            details: vec![],
            integration: true,
            on_click: BTreeMap::from([
                ("network".into(), names("sudo impala")),
                ("bluetooth".into(), names("bluetui")),
                ("cpu".into(), names("btop")),
                ("volume".into(), names("wiremix")),
            ]),
            position: Position::Top,
            theme: Theme::default(),
            tabs: Tabs::default(),
            clock: Clock::default(),
            cpu: Gauge::default(),
            memory: Gauge::default(),
            temperature: Gauge::default(),
            volume: Gauge::default(),
            battery: Battery::default(),
            disk: Disk::default(),
            activity: Activity::default(),
            custom: BTreeMap::new(),
            i3status: Provider::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    #[default]
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    pub height: u32,
    pub font: String,
    pub font_size: f32,
    pub spacing: u16,
    pub background: String,
    pub foreground: String,
    pub accent: String,
    pub muted: String,
    pub success: String,
    pub warning: String,
    pub stars: bool,
    pub twinkle: bool,
    pub previews: bool,
    pub animate_previews: bool,
    pub animate_notices: bool,
    pub particles: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            height: 36,
            font: "monospace".into(),
            font_size: 24.0,
            spacing: 24,
            background: "#111827".into(),
            foreground: "#d6deeb".into(),
            accent: "#f6c453".into(),
            muted: "#91a4bc".into(),
            success: "#a3be8c".into(),
            warning: "#eca09a".into(),
            stars: true,
            twinkle: true,
            previews: true,
            animate_previews: true,
            animate_notices: true,
            particles: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tabs {
    pub layout_preview: bool,
    pub minimap: bool,
    pub progress: bool,
    pub attention: bool,
    pub remote_colors: bool,
}

impl Default for Tabs {
    fn default() -> Self {
        Self {
            layout_preview: true,
            minimap: true,
            progress: true,
            attention: true,
            remote_colors: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Clock {
    pub format: String,
}

pub(crate) const DEFAULT_CLOCK: &str = "%d-%m-%Y %H:%M:%S";

impl Default for Clock {
    fn default() -> Self {
        Self {
            format: DEFAULT_CLOCK.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default = "Default::default", deny_unknown_fields)]
pub struct Gauge<const DEFAULT: u16> {
    pub warning: u16,
    pub warning_color: Option<String>,
}

pub type Volume = Gauge<101>;

impl<const DEFAULT: u16> Default for Gauge<DEFAULT> {
    fn default() -> Self {
        Self {
            warning: DEFAULT,
            warning_color: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Battery {
    pub format: String,
    pub warning: u8,
    pub warning_color: Option<String>,
}

impl Default for Battery {
    fn default() -> Self {
        Self {
            format: "{icon} {percent}% {remaining}".into(),
            warning: 20,
            warning_color: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Disk {
    pub paths: Vec<String>,
    pub warning: u8,
    pub warning_color: Option<String>,
    pub format: String,
}

impl Default for Disk {
    fn default() -> Self {
        Self {
            paths: names("/"),
            warning: 5,
            warning_color: None,
            format: "{path} {available} free".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Activity {
    pub max_length: u16,
}

impl Default for Activity {
    fn default() -> Self {
        Self { max_length: 40 }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Custom {
    pub command: String,
    #[serde(default = "minute")]
    pub interval: u64,
    pub on_click: Option<String>,
}

fn minute() -> u64 {
    60
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Provider {
    pub command: Vec<String>,
}

impl Default for Provider {
    fn default() -> Self {
        Self {
            command: names("i3status"),
        }
    }
}

pub fn rgb(s: &str) -> Result<[u8; 3]> {
    let hex = s
        .strip_prefix('#')
        .filter(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("expected #rrggbb")?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16)?.to_be_bytes();
    Ok([r, g, b])
}

fn merge(base: &mut toml::Table, overrides: toml::Table) {
    for (key, value) in overrides {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(old)), toml::Value::Table(new)) => merge(old, new),
            (_, new) => {
                base.insert(key, new);
            }
        }
    }
}

impl Settings {
    pub fn load(inline: toml::Table) -> Result<Self> {
        Self::load_with_defaults(toml::Table::new(), inline)
    }

    /// The standalone file overrides packaged defaults, then explicit inline settings win.
    pub fn load_with_defaults(defaults: toml::Table, inline: toml::Table) -> Result<Self> {
        let path = dirs::config_dir().map(|dir| dir.join("spacebar/config.toml"));
        Self::resolve(defaults, path.as_deref(), inline)
    }

    pub fn from_path(path: Option<&Path>, inline: toml::Table) -> Result<Self> {
        Self::resolve(toml::Table::new(), path, inline)
    }

    fn resolve(mut table: toml::Table, path: Option<&Path>, inline: toml::Table) -> Result<Self> {
        if let Some(path) = path {
            match std::fs::read_to_string(path) {
                Ok(data) => {
                    let user = toml::from_str(&data)
                        .with_context(|| format!("parse {}", path.display()))?;
                    merge(&mut table, user);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
            }
        }
        merge(&mut table, inline);
        let config: Self = table.try_into().context("invalid Spacebar settings")?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        let a = &self.theme;
        ensure!(
            (12..=256).contains(&a.height)
                && (6.0..=a.height as f32).contains(&a.font_size)
                && a.spacing <= 256,
            "invalid Spacebar height, font size or spacing"
        );
        for color in [
            &a.background,
            &a.foreground,
            &a.accent,
            &a.muted,
            &a.warning,
            &a.success,
        ] {
            rgb(color)?;
        }
        for (name, color) in [
            ("battery", &self.battery.warning_color),
            ("disk", &self.disk.warning_color),
            ("cpu", &self.cpu.warning_color),
            ("memory", &self.memory.warning_color),
            ("temperature", &self.temperature.warning_color),
            ("volume", &self.volume.warning_color),
        ] {
            if let Some(color) = color {
                rgb(color).with_context(|| format!("invalid {name}.warning_color"))?;
            }
        }
        for (name, percent) in [
            ("battery", u16::from(self.battery.warning)),
            ("disk", u16::from(self.disk.warning)),
            ("cpu", self.cpu.warning),
            ("memory", self.memory.warning),
        ] {
            ensure!(percent <= 100, "{name}.warning must be between 0 and 100");
        }
        ensure!(self.activity.max_length > 0, "invalid activity length");
        ensure!(
            !chrono::format::StrftimeItems::new(&self.clock.format)
                .any(|i| i == chrono::format::Item::Error),
            "invalid clock format"
        );
        for (name, args) in &self.on_click {
            ensure!(
                system_widget(name),
                "unsupported Spacebar click target {name:?}"
            );
            ensure!(
                args.first().is_none_or(|s| !s.trim().is_empty())
                    && args.iter().all(|arg| !arg.contains('\0')),
                "invalid on_click command for {name}"
            );
        }
        for name in self.modules() {
            match name {
                name if system_widget(name) => {}
                "tabs" | "session" | "mode" | "layout" | "activity" | "attention" | "remotes"
                | "live" | "components" | "pane" | "panes" | "i3status" => {}
                name if component_label(name).is_some() => {}
                other => {
                    let custom = other
                        .strip_prefix("custom.")
                        .and_then(|key| self.custom.get(key))
                        .with_context(|| format!("unknown Spacebar module {other:?}"))?;
                    ensure!(
                        !custom.command.trim().is_empty() && (1..=86400).contains(&custom.interval),
                        "invalid command or interval for {name}"
                    );
                }
            }
        }
        Ok(())
    }

    pub(crate) fn modules(&self) -> impl Iterator<Item = &str> {
        self.left
            .iter()
            .chain(&self.center)
            .chain(&self.right)
            .chain(&self.details)
            .map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.modules().any(|m| m == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_values_override_individual_fields() {
        let mut base: toml::Table =
            toml::from_str("left = ['clock']\n[theme]\nspacing=20\nheight=32").unwrap();
        merge(
            &mut base,
            toml::from_str("left = []\n[theme]\nheight=36").unwrap(),
        );
        let c = Settings::from_path(None, base).unwrap();
        assert_eq!((c.theme.height, c.theme.spacing), (36, 20));
        assert!(c.left.is_empty());
    }

    #[test]
    fn validates_before_launch() {
        for text in [
            "left = ['custom.x']",
            "left = ['what']",
            "clock.format = '%Q'",
            "theme.accent = 'λ'",
            "theme.height = 0",
            "battery.warning = 101",
            "disk.warning = 101",
            "cpu.warning = 101",
            "memory.warning = 101",
            "volume.warning_color = 'red'",
            "temperature.warning_color = '#abc'",
            "on_click.tabs = ['test']",
            "on_click.volume = ['  ']",
            r#"on_click.network = ["oops\u0000"]"#,
        ] {
            assert!(Settings::from_path(None, toml::from_str(text).unwrap()).is_err());
        }
    }
}
