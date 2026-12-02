use std::{collections::HashMap, fs};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::multiplexer::MultiplexerAction;

/// Path to the editable configuration file in the project checkout.
const CONFIG_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/config/ratspace.toml");
/// Embedded fallback configuration used when the editable file is missing.
const DEFAULT_CONFIG: &str = include_str!("../config/ratspace.toml");

/// Name of the Wayland display environment variable.
pub(crate) const WAYLAND_DISPLAY: &str = "WAYLAND_DISPLAY";

/// Application settings loaded from the TOML configuration file.
#[derive(Debug, Deserialize)]
pub(crate) struct Config {
    /// Font settings for the terminal renderer.
    pub(crate) font: FontConfig,
    /// Environment variables passed to shell processes.
    #[serde(default)]
    pub(crate) env: HashMap<String, String>,
    /// Settings for the Wayland compositor and its output.
    #[serde(default)]
    pub(crate) compositor: CompositorConfig,
    /// Default and ANSI terminal colors.
    pub(crate) theme: ThemeConfig,
    /// Shell pane behavior and key bindings.
    pub(crate) multiplexer: MultiplexerConfig,
}

impl Config {
    /// Loads the project configuration, falling back to its embedded copy.
    pub(crate) fn load() -> Result<Self> {
        let contents = match fs::read_to_string(CONFIG_PATH) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => DEFAULT_CONFIG.to_owned(),
            Err(error) => return Err(error).with_context(|| format!("read {CONFIG_PATH}")),
        };

        toml::from_str(&contents).with_context(|| format!("parse {CONFIG_PATH}"))
    }
}

/// Font settings for the terminal renderer.
#[derive(Debug, Deserialize)]
pub(crate) struct FontConfig {
    /// Preferred font family, with a system monospace fallback.
    pub(crate) family: String,
    /// Font size in logical pixels.
    pub(crate) size: f32,
}

/// Default and ANSI terminal colors.
#[derive(Debug, Deserialize)]
pub(crate) struct ThemeConfig {
    /// Default terminal foreground as a hex color.
    pub(crate) foreground: String,
    /// Default terminal background as a hex color.
    pub(crate) background: String,
    /// Standard ANSI colors.
    pub(crate) normal: AnsiColors,
    /// Bright ANSI colors.
    pub(crate) bright: AnsiColors,
}

/// Named ANSI colors from one half of the terminal palette.
#[derive(Debug, Deserialize)]
pub(crate) struct AnsiColors {
    /// ANSI black.
    pub(crate) black: String,
    /// ANSI red.
    pub(crate) red: String,
    /// ANSI green.
    pub(crate) green: String,
    /// ANSI yellow.
    pub(crate) yellow: String,
    /// ANSI blue.
    pub(crate) blue: String,
    /// ANSI magenta.
    pub(crate) magenta: String,
    /// ANSI cyan.
    pub(crate) cyan: String,
    /// ANSI white.
    pub(crate) white: String,
}

/// Shell pane settings and configured key bindings.
#[derive(Debug, Deserialize)]
pub(crate) struct MultiplexerConfig {
    /// Key bindings for multiplexer actions.
    #[serde(default)]
    pub(crate) bindings: MultiplexerBindings,
}

/// Visual settings for compositor-rendered panes.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CompositorConfig {
    /// Pane borders and focus colors.
    pub(crate) style: PaneStyleConfig,
}

/// Configurable pane appearance.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub(crate) struct PaneStyleConfig {
    /// Border drawn around each pane.
    pub(crate) border: PaneBorder,
    /// Border color for the active pane.
    pub(crate) active_border_color: String,
    /// Border color for inactive panes.
    pub(crate) inactive_border_color: String,
}

impl Default for PaneStyleConfig {
    fn default() -> Self {
        Self {
            border: PaneBorder::Rounded,
            active_border_color: "#5E81AC".to_owned(),
            inactive_border_color: "#1E222A".to_owned(),
        }
    }
}

/// Border styles supported by Ratatui's pane frame.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PaneBorder {
    /// Draw no pane border.
    None,
    /// Draw plain box-drawing characters.
    Plain,
    /// Draw rounded box-drawing characters.
    #[default]
    Rounded,
    /// Draw double box-drawing characters.
    Double,
    /// Draw thick box-drawing characters.
    Thick,
}

/// Configured multiplexer key bindings.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct MultiplexerBindings {
    /// Key to modifier and action mappings.
    #[serde(default)]
    pub(crate) keys: Vec<MultiplexerBinding>,
}

/// A key and optional modifiers assigned to a multiplexer action.
#[derive(Debug, Deserialize)]
pub(crate) struct MultiplexerBinding {
    /// Key that triggers the configured action.
    pub(crate) key: String,
    /// Optional modifiers separated by `|`, for example `Control | Shift`.
    #[serde(default)]
    pub(crate) with: String,
    /// Action to invoke when this key combination is pressed.
    pub(crate) action: MultiplexerAction,
}
