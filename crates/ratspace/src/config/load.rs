use std::{env, fs, io::ErrorKind, path::PathBuf};

use anyhow::{Context, Result};
use toml::{Table, Value};

use super::Config;

pub(super) const DEFAULT_CONFIG: &str = include_str!("../../config/ratspace.toml");
pub(super) const CONFIG_FILE: &str = "ratspace/ratspace.toml";

impl Config {
    /// Use the first config in XDG search order, with built-in defaults for missing settings.
    pub(crate) fn load() -> Result<Self> {
        Self::load_from(Self::search_dirs())
    }

    pub(crate) fn search_dirs() -> impl Iterator<Item = PathBuf> {
        let system = env::var_os("XDG_CONFIG_DIRS")
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        dirs::config_dir()
            .into_iter()
            .chain(env::split_paths(&system).collect::<Vec<_>>())
            .filter(|dir| dir.is_absolute())
    }

    #[optimize(size)]
    fn load_from(dirs: impl IntoIterator<Item = PathBuf>) -> Result<Self> {
        Self::from_source(Self::read_source(dirs)?)
    }

    /// Keep the exact user overrides checked by the replacement host, even
    /// if the config is edited between validation and exec.
    pub(crate) fn read_source(
        dirs: impl IntoIterator<Item = PathBuf>,
    ) -> Result<Option<(PathBuf, String)>> {
        for dir in dirs.into_iter().filter(|dir| dir.is_absolute()) {
            let path = dir.join(CONFIG_FILE);
            let contents = match fs::read_to_string(&path) {
                Ok(contents) => contents,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(error).with_context(|| format!("read {}", path.display()));
                }
            };
            return Ok(Some((path, contents)));
        }
        Ok(None)
    }

    pub(crate) fn from_source(source: Option<(PathBuf, String)>) -> Result<Self> {
        let Some((path, contents)) = source else {
            return Self::builtin();
        };
        let mut settings: Table =
            toml::from_str(DEFAULT_CONFIG).context("parse built-in config")?;
        let mut overrides: Table =
            toml::from_str(&contents).with_context(|| format!("parse {}", path.display()))?;
        let position_set = overrides
            .get("bar")
            .and_then(|b| b.get("position"))
            .is_some();
        // Keep inline overrides separate until Spacebar has loaded its own config.
        let inline = match overrides.remove("spacebar") {
            Some(Value::Table(table)) => table,
            Some(_) => anyhow::bail!("expected a [spacebar] section in {}", path.display()),
            None => Table::new(),
        };
        apply_overrides(&mut settings, overrides);
        let mut config: Self = settings
            .try_into()
            .with_context(|| format!("parse {}", path.display()))?;
        config.resolve_bar(position_set, inline)?;
        config
            .validate()
            .with_context(|| format!("invalid config {}", path.display()))?;
        for image in [
            config.theme.background_image.as_mut(),
            config.theme.space.background_image.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            *image = if let Ok(rest) = image.strip_prefix("~") {
                dirs::home_dir()
                    .context("resolve wallpaper home directory")?
                    .join(rest)
            } else {
                path.parent()
                    .context("resolve config directory")?
                    .join(&*image)
            };
        }
        Ok(config)
    }

    pub(crate) fn builtin() -> Result<Self> {
        let mut config: Self = toml::from_str(DEFAULT_CONFIG).context("parse built-in config")?;
        config.resolve_bar(false, Table::new())?;
        config.validate()?;
        Ok(config)
    }

    fn resolve_bar(&mut self, position_set: bool, inline: Table) -> Result<()> {
        if self.bar.visibility != super::BarVisibility::Hidden
            && self.bar.command == ["spacebar"]
            && self.bar.layer()
        {
            let mut panel =
                spacebar::Settings::load_with_defaults(std::mem::take(&mut self.spacebar), inline)?;
            panel.theme.twinkle &= self.compositor.animations.enabled;
            panel.theme.animate_previews &= self.compositor.animations.enabled;
            panel.theme.animate_notices &= self.compositor.animations.enabled;
            panel.theme.particles &= self.compositor.animations.enabled;
            if position_set {
                panel.position = self.bar.position;
            } else {
                self.bar.position = panel.position;
            }
            self.bar.panel = Some(panel);
        }
        Ok(())
    }

    #[optimize(size)]
    fn validate(&self) -> Result<()> {
        self.notifications.validate()?;
        self.voice.validate()?;
        super::TourSettings::validate(self.tour.hold, self.tour.speed)?;
        anyhow::ensure!(self.tour.stops.len() <= 128, "too many tour stops");
        self.components.validate()?;
        for (i, command) in self.autostart.commands.iter().enumerate() {
            super::validate_command(command).with_context(|| format!("autostart.commands[{i}]"))?;
        }
        for (name, value) in [
            ("layout", &self.keyboard.layout),
            ("options", &self.keyboard.options),
        ] {
            anyhow::ensure!(
                !value.contains('\0'),
                "keyboard.{name} cannot contain a NUL character"
            );
        }
        if let Some(opacity) = self.theme.pane_opacity {
            anyhow::ensure!(
                (0.0..=1.0).contains(&opacity),
                "theme.pane_opacity must be between 0.0 and 1.0"
            );
        }
        // Keep font sizes representable in session checkpoints.
        for (key, size) in [
            ("font.size", self.font.size),
            (
                "bar.font_size",
                self.bar.font_size.unwrap_or(self.font.size),
            ),
        ] {
            anyhow::ensure!(
                (1.0..=256.0).contains(&size),
                "{key} must be between 1 and 256"
            );
        }
        anyhow::ensure!(
            (10..=1000).contains(&self.output.max_fps),
            "output.max_fps must be between 10 and 1000"
        );
        anyhow::ensure!(
            (1.0..=4.0).contains(&self.output.scale),
            "output.scale must be between 1.0 and 4.0"
        );
        // The session host also validates settings for a connected TTY viewer.
        for (name, speed) in [
            ("touchpad_acceleration", self.pointer.touchpad_acceleration),
            ("mouse_acceleration", self.pointer.mouse_acceleration),
        ] {
            anyhow::ensure!(
                (-1.0..=1.0).contains(&speed),
                "pointer.{name} must be between -1.0 and 1.0"
            );
        }
        anyhow::ensure!(
            (0.1..=10.0).contains(&self.pointer.touchpad_scroll_speed),
            "pointer.touchpad_scroll_speed must be between 0.1 and 10.0"
        );
        anyhow::ensure!(
            self.pointer.hover_focus_delay_ms <= 5000,
            "pointer.hover_focus_delay_ms must be between 0 and 5000"
        );
        if let Some(size) = self.pointer.cursor_size {
            anyhow::ensure!(
                (8..=256).contains(&size),
                "pointer.cursor_size must be between 8 and 256"
            );
        }
        for (name, value) in &self.env {
            anyhow::ensure!(
                !name.is_empty() && !name.contains(['=', '\0']) && !value.contains('\0'),
                "invalid environment entry {name:?}"
            );
        }
        Ok(())
    }
}

/// Merge sections recursively, but replace lists such as key bindings as a unit.
fn apply_overrides(settings: &mut Table, overrides: Table) {
    for (key, value) in overrides {
        match (settings.get_mut(&key), value) {
            (Some(Value::Table(section)), Value::Table(changes)) => {
                apply_overrides(section, changes)
            }
            (_, value) => {
                settings.insert(key, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_effects_can_be_toggled_individually_or_together() {
        for (setting, expected) in [
            ("enabled", (false, false, false)),
            ("startup", (false, true, true)),
            ("orbiting_borders", (true, false, true)),
            ("activity_traces", (true, true, false)),
        ] {
            let config = Config::from_source(Some((
                CONFIG_FILE.into(),
                format!("compositor.animations.{setting} = false"),
            )))
            .unwrap();
            let a = config.compositor.animations;
            assert_eq!((a.startup, a.orbiting_borders, a.activity_traces), expected);
        }
    }

    #[test]
    fn bundled_spacebar_matches_the_standalone_defaults() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        let panel = spacebar::Settings::from_path(None, config.spacebar).unwrap();
        assert_eq!(panel, spacebar::Settings::default());
    }

    #[test]
    fn spacebar_sparkles_respect_both_animation_switches() {
        for (global, particles) in [(true, true), (true, false), (false, true)] {
            let text = format!(
                "compositor.animations.enabled = {global}\nspacebar.theme.particles = {particles}\nspacebar.theme.twinkle = true"
            );
            let config = Config::from_source(Some((CONFIG_FILE.into(), text))).unwrap();
            let theme = config.bar.panel.unwrap().theme;
            assert_eq!(theme.particles, global && particles);
            assert_eq!(theme.twinkle, global);
        }
    }

    #[test]
    fn first_config_overrides_only_the_settings_it_contains() {
        let root = tempfile::tempdir().unwrap();
        let user = root.path().join("user");
        let system = root.path().join("system");
        let load = || Config::load_from([user.clone(), system.clone()]).unwrap();
        let defaults = load();
        fs::create_dir_all(system.join("ratspace")).unwrap();
        fs::write(system.join(CONFIG_FILE), "[font]\nsize = 19.0").unwrap();
        assert_eq!(load().font.size, 19.0);

        fs::create_dir_all(user.join("ratspace")).unwrap();
        fs::write(
            user.join(CONFIG_FILE),
            r#"
                [compositor.animations]
                pane_ms = 115
                transfer_style = "dot"
                [bindings.multiplexer]
                leader = "alt"
                [bindings.space]
                keys = []
            "#,
        )
        .unwrap();
        let config = load();
        assert_eq!(config.font.size, defaults.font.size);
        let animations = config.compositor.animations;
        assert!(animations.enabled);
        assert_eq!(
            defaults.compositor.animations.transfer_style,
            crate::config::TransferStyle::Rat
        );
        assert_eq!(animations.transfer_style, crate::config::TransferStyle::Dot);
        assert_eq!(animations.transfer, defaults.compositor.animations.transfer);
        assert_eq!(animations.pane.as_millis(), 115);
        assert_eq!(animations.tab, defaults.compositor.animations.tab);
        assert_eq!(config.bindings.multiplexer.leader, "alt");
        assert_eq!(config.bindings.space.leader, "super");
        assert_eq!(
            config.bindings.multiplexer.keys.len(),
            defaults.bindings.multiplexer.keys.len()
        );
        assert!(config.bindings.space.keys.is_empty());
    }

    #[test]
    fn clipboard_history_defaults_to_100_unsaved_entries_and_can_be_disabled() {
        let root = tempfile::tempdir().unwrap();
        let load = || Config::load_from([root.path().to_owned()]).unwrap();
        assert_eq!(load().clipboard.history_entries, 100);
        assert!(!load().clipboard.persist);
        fs::create_dir_all(root.path().join("ratspace")).unwrap();
        fs::write(
            root.path().join(CONFIG_FILE),
            "[clipboard]\nhistory_entries = 0",
        )
        .unwrap();
        assert_eq!(load().clipboard.history_entries, 0);
    }

    #[test]
    fn clipboard_history_over_the_limit_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(CONFIG_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let load = |entries: usize| {
            fs::write(&path, format!("clipboard.history_entries = {entries}")).unwrap();
            Config::load_from([root.path().to_owned()])
        };
        assert_eq!(load(1000).unwrap().clipboard.history_entries, 1000);
        let error = format!("{:#}", load(1001).unwrap_err());
        assert!(error.contains(path.to_str().unwrap()));
        assert!(error.contains("history_entries"));
        assert!(error.contains("must be between 0 and 1000, got 1001"));
    }

    #[test]
    fn output_scale_accepts_fractional_values_in_range() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(CONFIG_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let load = || Config::load_from([root.path().to_owned()]);
        assert_eq!(load().unwrap().output.scale, 1.0);
        for scale in ["1", "1.5", "4.0"] {
            fs::write(&path, format!("[output]\nscale = {scale}")).unwrap();
            assert_eq!(load().unwrap().output.scale, scale.parse::<f64>().unwrap());
        }
        for scale in ["0.9", "4.1", "nan", "inf"] {
            fs::write(&path, format!("[output]\nscale = {scale}")).unwrap();
            let error = load().unwrap_err();
            assert!(format!("{error:#}").contains("output.scale"));
        }
    }

    #[test]
    fn hover_focus_delay_accepts_zero_to_five_seconds() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(CONFIG_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let load = || Config::load_from([root.path().to_owned()]);
        let defaults = load().unwrap();
        assert!(!defaults.pointer.hover_focus);
        assert_eq!(defaults.pointer.hover_focus_delay_ms, 0);
        for ms in [0, 5000] {
            fs::write(
                &path,
                format!("[pointer]\nhover_focus = true\nhover_focus_delay_ms = {ms}"),
            )
            .unwrap();
            let config = load().unwrap();
            assert!(config.pointer.hover_focus);
            assert_eq!(config.pointer.hover_focus_delay_ms, ms);
        }
        fs::write(
            &path,
            "[pointer]\nhover_focus = true\nhover_focus_delay_ms = 5001",
        )
        .unwrap();
        let error = load().unwrap_err();
        assert!(
            format!("{error:#}").contains("pointer.hover_focus_delay_ms"),
            "{error:#}"
        );
    }

    #[test]
    fn keyboard_options_default_empty_and_parse_from_toml() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(CONFIG_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let load = || Config::load_from([root.path().to_owned()]);
        assert_eq!(load().unwrap().keyboard.options, "");
        fs::write(&path, "[keyboard]\noptions = \"caps:escape\"").unwrap();
        assert_eq!(load().unwrap().keyboard.options, "caps:escape");
    }

    #[test]
    fn mouse_acceleration_profile_defaults_to_adaptive_and_rejects_unknown_names() {
        use crate::config::AccelerationProfile;

        let root = tempfile::tempdir().unwrap();
        let load = || Config::load_from([root.path().to_owned()]);
        let profile = || load().unwrap().pointer.mouse_acceleration_profile;
        assert_eq!(profile(), AccelerationProfile::Adaptive);

        fs::create_dir_all(root.path().join("ratspace")).unwrap();
        let write = |value: &str| {
            let text = format!("[pointer]\nmouse_acceleration_profile = \"{value}\"");
            fs::write(root.path().join(CONFIG_FILE), text).unwrap();
        };
        write("flat");
        assert_eq!(profile(), AccelerationProfile::Flat);
        write("fast");
        assert!(load().is_err());
    }

    #[test]
    fn invalid_config_reports_its_path_instead_of_falling_back() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(CONFIG_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for contents in [
            "[font",
            "font.size = false",
            r#"compositor.animations.transfer_style = "unknown""#,
            r#"keyboard.layout = "fr\u0000""#,
            r#"keyboard.options = "caps:escape\u0000""#,
        ] {
            fs::write(&path, contents).unwrap();
            let error = Config::load_from([root.path().to_owned()]).unwrap_err();
            assert!(error.to_string().contains(path.to_str().unwrap()));
        }
    }
}
