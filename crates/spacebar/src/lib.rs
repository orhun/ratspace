//! Spacebar, a Wayland layer-shell panel. Only the workspace adapter speaks Ratspace.
mod config;
mod draw;
pub mod i3bar;
mod outputs;
mod panel;
pub use outputs::Widget;
mod preview;
mod system;
mod volume;
mod workspace;

use anyhow::{Context, Result};
pub use config::{Position, Settings, rgb};
use serde_json::Value;
use std::{collections::HashMap, io::BufRead, path::PathBuf};
use workspace::Workspace;
pub use workspace::task_label;

#[derive(Debug, Clone, PartialEq, Default)]
enum Action {
    #[default]
    None,
    Api(&'static str, Value),
    Command(String),
    ReadLatency,
    Status(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tone {
    Normal,
    Muted,
    Accent,
    Notice,
    Success,
    Warning,
    Color([u8; 3]),
}

impl Tone {
    fn warning(color: Option<&str>) -> Self {
        color
            .and_then(|c| rgb(c).ok())
            .map_or(Self::Warning, Self::Color)
    }

    fn highlight(self) -> Self {
        if self == Self::Normal {
            Self::Accent
        } else {
            self
        }
    }
}

impl<const DEFAULT: u16> config::Gauge<DEFAULT> {
    fn tone(&self, value: f64) -> Tone {
        if self.warning > 0 && value >= f64::from(self.warning) {
            Tone::warning(self.warning_color.as_deref())
        } else {
            Tone::Normal
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct BatteryMeter {
    column: u16,
    percent: u8,
}

#[derive(Debug, Clone, PartialEq)]
struct Tile {
    bounds: [f64; 4],
    tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    key: String,
    value: Value,
    text: String,
    // Display only. Connections and hover previews keep the original summary.
    brief: Option<Box<str>>,
    tone: Tone,
    selected: bool,
    tiles: Vec<Tile>,
    action: Action,
    progress: Option<u8>,
    battery: Option<BatteryMeter>,
    preview: Option<std::sync::Arc<preview::Preview>>,
    marker: Option<Tone>,
    quiet: bool,
    recent_output: bool,
    urgent: bool,
    limit: u16,
}

impl Item {
    fn new(text: impl AsRef<str>, tone: Tone) -> Self {
        Self {
            key: String::new(),
            value: Value::Null,
            brief: None,
            text: text
                .as_ref()
                .chars()
                .filter(|c| !c.is_control())
                .take(512)
                .collect(),
            tone,
            selected: false,
            tiles: vec![],
            action: Action::None,
            progress: None,
            battery: None,
            preview: None,
            marker: None,
            quiet: false,
            recent_output: false,
            urgent: false,
            limit: 40,
        }
    }

    fn preview(mut self, detail: preview::Preview) -> Self {
        self.preview = Some(std::sync::Arc::new(detail));
        self
    }

    fn click(mut self, action: Action) -> Self {
        self.action = action;
        self
    }
}

/// Small event-driven updates from the session host to its bundled panel.
#[derive(Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct PanelState<S = String> {
    pub leader: bool,
    pub notice: Option<S>,
    #[serde(default)]
    pub output: Vec<u64>,
}

enum Update {
    Module(String, Option<Item>),
    Workspace(Value),
    Latencies(Vec<preview::Latency>),
    Panel(PanelState),
    Exit,
}

#[derive(Default)]
struct Model {
    workspace: Workspace,
    modules: HashMap<String, Vec<Item>>,
    panel: PanelState,
    latencies: Vec<preview::Latency>,
}

impl Model {
    fn update(&mut self, update: Update, settings: &Settings) -> bool {
        match update {
            Update::Workspace(data) => {
                let mut workspace = Workspace::from_snapshot(&data, settings);
                for (module, items) in &mut workspace.modules {
                    for (i, item) in items.iter_mut().enumerate() {
                        item.identify(module, i);
                    }
                }
                if self.workspace == workspace {
                    return false;
                }
                self.workspace = workspace;
            }
            Update::Module(name, mut item) => {
                if let Some(item) = &mut item {
                    if let Some(argv) = settings.on_click.get(&name)
                        && !argv.is_empty()
                        && let Some(cwd) = dirs::home_dir()
                    {
                        item.action = Action::Api(
                            "pane.run",
                            serde_json::json!({"argv":argv, "cwd":cwd, "tab":"current"}),
                        );
                    }
                    item.identify(&name, 0);
                    item.quiet = matches!(
                        name.as_str(),
                        "memory" | "cpu" | "disk" | "temperature" | "clock"
                    );
                }
                let items = self.modules.entry(name).or_default();
                if items.as_slice() == item.as_slice() {
                    return false;
                }
                items.clear();
                items.extend(item);
            }
            Update::Panel(state) if self.panel != state => self.panel = state,
            Update::Latencies(values) if self.latencies != values => self.latencies = values,
            _ => return false,
        }
        true
    }

    fn items(&self, names: &[String]) -> Vec<Item> {
        names
            .iter()
            .filter_map(|name| {
                self.workspace
                    .modules
                    .get(name)
                    .or_else(|| self.modules.get(name))
            })
            .flatten()
            .filter(|item| !item.text.is_empty())
            .cloned()
            .map(|mut item| {
                if let Some(brief) = item.brief.take() {
                    item.text = brief.into_string();
                }
                if !self.panel.output.is_empty()
                    && !item.selected
                    && item.marker.is_none()
                    && let Action::Api("tab.focus", params) = &item.action
                    && let Some(id) = params["id"]
                        .as_str()
                        .and_then(|s| s.strip_prefix("tab-"))
                        .and_then(|s| s.parse::<u64>().ok())
                {
                    item.recent_output = self.panel.output.contains(&id);
                }
                item
            })
            .collect()
    }
}

/// A bundled client receives its validated settings once and then one
/// state change per line. EOF stops it if its session host disappears.
pub fn bundled() -> Result<()> {
    bundled_with(|_| None)
}

type SummaryProvider = Box<dyn FnMut(&str) -> Option<String> + Send>;

/// Supply workspace totals for explicitly pinned monitors. Runs on the
/// system sampler thread, never during Wayland dispatch or bar rendering.
pub fn bundled_with(provider: impl FnMut(&str) -> Option<String> + Send + 'static) -> Result<()> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let (settings, exclusive): (Settings, bool) = serde_json::from_str(&line)?;
    settings.validate()?;
    panel::run(settings, exclusive, Some(Box::new(provider)))
}

pub fn standalone() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut file = None;
    let mut integrated = true;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--config" | "-c") => {
                file = Some(PathBuf::from(args.next().context("missing config file")?))
            }
            Some("--no-ratspace") => integrated = false,
            Some("--help" | "-h") => {
                println!(
                    "Spacebar • A Wayland status bar\n\nUsage: spacebar [--config FILE] [--no-ratspace]\n\nDefault config: ~/.config/spacebar/config.toml"
                );
                return Ok(());
            }
            Some("--version" | "-V") => {
                println!("spacebar {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => anyhow::bail!("unknown option {arg:?}"),
        }
    }
    let mut settings = if let Some(path) = file {
        anyhow::ensure!(path.is_file(), "missing config {}", path.display());
        Settings::from_path(Some(&path), toml::Table::new())?
    } else {
        Settings::load(toml::Table::new())?
    };
    settings.integration &= integrated;
    panel::run(settings, true, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_samples_skip_layout_but_new_widget_values_are_delivered() {
        let settings = Settings::default();
        let mut model = Model::default();
        let sample = |value| {
            Update::Module(
                "battery".into(),
                Some(
                    Item::new("charging", Tone::Normal)
                        .value(serde_json::json!({"percent": value})),
                ),
            )
        };
        assert!(model.update(sample(60), &settings));
        assert!(!model.update(sample(60), &settings));
        assert!(model.update(sample(61), &settings));
        assert!(model.update(Update::Module("battery".into(), None), &settings));
        assert!(!model.update(Update::Module("battery".into(), None), &settings));
        let snapshot = || Update::Workspace(serde_json::json!({"session":"work","panes":[]}));
        assert!(model.update(snapshot(), &settings));
        assert!(!model.update(snapshot(), &settings));
    }

    #[test]
    fn system_clicks_use_literal_arguments_and_can_be_disabled() {
        let mut settings = Settings::default();
        for (name, args) in [
            ("network", vec!["sudo", "impala"]),
            ("bluetooth", vec!["bluetui"]),
            ("cpu", vec!["btop"]),
            ("volume", vec!["wiremix"]),
        ] {
            let mut model = Model::default();
            let update = || Update::Module(name.into(), Some(Item::new("test", Tone::Normal)));
            model.update(update(), &settings);
            let Action::Api("pane.run", params) = &model.modules[name][0].action else {
                panic!("expected a pane command");
            };
            assert_eq!(params["argv"], serde_json::json!(args));
            assert_eq!(params["tab"], "current");
            settings.on_click.insert(name.into(), vec![]);
            model.update(update(), &settings);
            assert_eq!(model.modules[name][0].action, Action::None);
        }
    }
}
