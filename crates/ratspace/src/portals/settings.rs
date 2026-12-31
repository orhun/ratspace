//! org.freedesktop.impl.portal.Settings backed directly by ratspace.toml.
use super::{PATH, rgb_value};
use crate::config::Config;
use ratatui::style::Color;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use zbus::{
    blocking::Connection,
    object_server::SignalEmitter,
    zvariant::{OwnedValue, Structure, Value},
};

const INTERFACE: &str = "org.freedesktop.impl.portal.Settings";
const APPEARANCE: &str = "org.freedesktop.appearance";
const DEFAULT_ACCENT: [u8; 3] = [0x74, 0x87, 0x9a];

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.portal.Error")]
pub(super) enum PortalError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotFound(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Appearance {
    /// 1 = prefer-dark, 2 = prefer-light.
    pub color_scheme: u32,
    /// sRGB components in [0.0, 1.0].
    pub accent_color: (f64, f64, f64),
    /// 0 = standard contrast.
    pub contrast: u32,
}

impl Appearance {
    pub(crate) fn from_config(config: &Config) -> Self {
        Self::derive(
            &config.theme.background,
            &config.compositor.style.active_border_color,
        )
    }

    pub(crate) fn derive(background: &str, active_border_color: &str) -> Self {
        let color_scheme = match parse_rgb(background) {
            Some(rgb) if relative_luminance(rgb) >= 0.5 => 2,
            _ => 1,
        };
        let [r, g, b] = parse_rgb(active_border_color).unwrap_or(DEFAULT_ACCENT);
        Self {
            color_scheme,
            accent_color: (
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
            ),
            contrast: 0,
        }
    }

    fn value(&self, key: &str) -> Option<OwnedValue> {
        match key {
            "color-scheme" => Some(OwnedValue::from(self.color_scheme)),
            "accent-color" => Some(rgb_value(self.accent_color)),
            "contrast" => Some(OwnedValue::from(self.contrast)),
            _ => None,
        }
    }

    fn all(&self) -> HashMap<String, OwnedValue> {
        HashMap::from([
            ("color-scheme".into(), OwnedValue::from(self.color_scheme)),
            ("accent-color".into(), rgb_value(self.accent_color)),
            ("contrast".into(), OwnedValue::from(self.contrast)),
        ])
    }
}

pub(super) struct Settings {
    appearance: Arc<Mutex<Appearance>>,
}

impl Settings {
    pub(super) fn new(appearance: Arc<Mutex<Appearance>>) -> Self {
        Self { appearance }
    }

    fn snapshot(&self) -> Appearance {
        *self.appearance.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
        let mut out = HashMap::new();
        if matches_namespace(APPEARANCE, &namespaces) {
            out.insert(APPEARANCE.into(), self.snapshot().all());
        }
        out
    }

    fn read(&self, namespace: &str, key: &str) -> Result<OwnedValue, PortalError> {
        if namespace != APPEARANCE {
            return Err(PortalError::NotFound(format!(
                "unknown namespace: {namespace}"
            )));
        }
        self.snapshot()
            .value(key)
            .ok_or_else(|| PortalError::NotFound(format!("unknown key: {key}")))
    }

    fn read_one(&self, namespace: &str, key: &str) -> Result<OwnedValue, PortalError> {
        self.read(namespace, key)
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: Value<'_>,
    ) -> zbus::Result<()>;

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

pub(super) fn emit_changes(conn: &Connection, prev: Appearance, next: Appearance) {
    if prev.color_scheme != next.color_scheme {
        let _ = conn.emit_signal(
            None::<&str>,
            PATH,
            INTERFACE,
            "SettingChanged",
            &(APPEARANCE, "color-scheme", Value::from(next.color_scheme)),
        );
    }
    if prev.accent_color != next.accent_color {
        let _ = conn.emit_signal(
            None::<&str>,
            PATH,
            INTERFACE,
            "SettingChanged",
            &(
                APPEARANCE,
                "accent-color",
                Value::Structure(Structure::from(next.accent_color)),
            ),
        );
    }
    if prev.contrast != next.contrast {
        let _ = conn.emit_signal(
            None::<&str>,
            PATH,
            INTERFACE,
            "SettingChanged",
            &(APPEARANCE, "contrast", Value::from(next.contrast)),
        );
    }
}

fn matches_namespace(namespace: &str, patterns: &[String]) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|p| {
            p.is_empty()
                || p == "*"
                || p == namespace
                || p.strip_suffix('*')
                    .is_some_and(|prefix| prefix.ends_with('.') && namespace.starts_with(prefix))
        })
}

fn parse_rgb(value: &str) -> Option<[u8; 3]> {
    match crate::ui::color(value).ok()? {
        Color::Rgb(r, g, b) => Some([r, g, b]),
        Color::Black => Some([0, 0, 0]),
        Color::Red => Some([205, 0, 0]),
        Color::Green => Some([0, 205, 0]),
        Color::Yellow => Some([205, 205, 0]),
        Color::Blue => Some([0, 0, 238]),
        Color::Magenta => Some([205, 0, 205]),
        Color::Cyan => Some([0, 205, 205]),
        Color::Gray => Some([229, 229, 229]),
        Color::DarkGray => Some([127, 127, 127]),
        Color::LightRed => Some([255, 0, 0]),
        Color::LightGreen => Some([0, 255, 0]),
        Color::LightYellow => Some([255, 255, 0]),
        Color::LightBlue => Some([92, 92, 255]),
        Color::LightMagenta => Some([255, 0, 255]),
        Color::LightCyan => Some([0, 255, 255]),
        Color::White => Some([255, 255, 255]),
        Color::Reset | Color::Indexed(_) => None,
    }
}

fn linearize(channel: u8) -> f64 {
    let s = f64::from(channel) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance([r, g, b]: [u8; 3]) -> f64 {
    0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_color_scheme_and_accent_from_theme_colors() {
        let dark = Appearance::derive("#111827", "#74879a");
        assert_eq!(dark.color_scheme, 1);
        assert_eq!(dark.contrast, 0);
        assert!((dark.accent_color.0 - 0x74 as f64 / 255.0).abs() < 1e-9);
        assert!((dark.accent_color.1 - 0x87 as f64 / 255.0).abs() < 1e-9);
        assert!((dark.accent_color.2 - 0x9a as f64 / 255.0).abs() < 1e-9);

        let light = Appearance::derive("#eff1f5", "#1e66f5");
        assert_eq!(light.color_scheme, 2);
        assert!((light.accent_color.0 - 0x1e as f64 / 255.0).abs() < 1e-9);
        assert!((light.accent_color.1 - 0x66 as f64 / 255.0).abs() < 1e-9);
        assert!((light.accent_color.2 - 0xf5 as f64 / 255.0).abs() < 1e-9);

        assert_eq!(Appearance::derive("#000000", "#ffffff").color_scheme, 1);
        assert_eq!(Appearance::derive("#ffffff", "#000000").color_scheme, 2);
        assert_eq!(Appearance::derive("black", "white").color_scheme, 1);
        assert_eq!(Appearance::derive("white", "blue").color_scheme, 2);
    }

    #[test]
    fn namespace_glob_matches_spec_rules() {
        assert!(matches_namespace(APPEARANCE, &[]));
        assert!(matches_namespace(APPEARANCE, &["".into()]));
        assert!(matches_namespace(APPEARANCE, &["*".into()]));
        assert!(matches_namespace(APPEARANCE, &[APPEARANCE.into()]));
        assert!(matches_namespace(APPEARANCE, &["org.freedesktop.*".into()]));
        assert!(matches_namespace(APPEARANCE, &["org.*".into()]));
        assert!(!matches_namespace(
            APPEARANCE,
            &["org.freedesktop.appear*".into()]
        ));
        assert!(!matches_namespace(
            APPEARANCE,
            &["org.freedesktop.appearance.*".into()]
        ));
        assert!(!matches_namespace(
            APPEARANCE,
            &["org.gnome.desktop.interface".into()]
        ));
    }

    #[test]
    fn accent_color_value_has_tuple_signature() {
        let appearance = Appearance::derive("#111827", "#336699");
        let value = appearance.value("accent-color").unwrap();
        assert_eq!(value.value_signature(), "(ddd)");
        let tuple: (f64, f64, f64) = value.try_into().unwrap();
        assert!((tuple.0 - 0x33 as f64 / 255.0).abs() < 1e-9);
        assert!((tuple.1 - 0x66 as f64 / 255.0).abs() < 1e-9);
        assert!((tuple.2 - 0x99 as f64 / 255.0).abs() < 1e-9);
    }
}
