//! Navigation groups. Settings and types come from the shipped TOML.
use super::document::{Document, table};
use toml_edit::Value;

pub(super) const TABS: &[(&str, &[(&str, &str)])] = &[
    (
        "Desktop",
        &[
            ("Panes", "compositor.style"),
            ("Terminal", "theme"),
            ("Font", "font"),
            ("Space", "theme.space"),
            ("Notifications", "notifications"),
            ("Animations", "compositor.animations"),
            ("Interface", "theme.ui"),
            ("ANSI colors", "theme.normal"),
            ("Bright colors", "theme.bright"),
            #[cfg(feature = "lock")]
            ("Screen lock", "spacelock"),
        ],
    ),
    ("Themes", &[]),
    (
        "Spacebar",
        &[
            ("Layout", "spacebar"),
            ("Appearance", "spacebar.theme"),
            ("Bar", "bar"),
            ("Tabs", "spacebar.tabs"),
            ("Activity", "spacebar.activity"),
            ("Clock", "spacebar.clock"),
            ("CPU", "spacebar.cpu"),
            ("Memory", "spacebar.memory"),
            ("Temperature", "spacebar.temperature"),
            ("Battery", "spacebar.battery"),
            ("Disk", "spacebar.disk"),
            ("Volume", "spacebar.volume"),
            ("Click actions", "spacebar.on_click"),
            ("Custom widgets", "spacebar.custom"),
            ("i3status", "spacebar.i3status"),
            ("Overlay colors", "theme.bar"),
        ],
    ),
    (
        "Input",
        &[
            ("Keyboard", "keyboard"),
            ("Pointer", "pointer"),
            ("Clipboard", "clipboard"),
            ("Voice", "voice"),
        ],
    ),
    (
        "Shortcuts",
        &[
            ("Multiplexer", "bindings.multiplexer"),
            ("Space", "bindings.space"),
            ("Terminal", "bindings.terminal"),
            ("Move", "bindings.move"),
            ("Resize", "bindings.resize"),
            ("System", "bindings.system"),
        ],
    ),
    (
        "System",
        &[
            ("Display", "output"),
            ("Session", "compositor"),
            ("Space tours", "tour"),
            ("Startup apps", "autostart"),
            ("Environment", "env"),
            ("Window groups", "window_groups"),
            ("Remote access", "components"),
            ("Components", "components.registered"),
        ],
    ),
];
pub(super) const THEMES: usize = 1;

pub(super) fn fields(doc: &Document, section: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for config in [&doc.defaults, &doc.panel, &doc.draft] {
        if let Some(group) = table(config, section) {
            for (key, _) in group.iter() {
                if TABS.iter().flat_map(|(_, s)| s.iter()).any(|(_, path)| {
                    path.strip_prefix(section).and_then(|s| s.strip_prefix('.')) == Some(key)
                }) {
                    continue;
                }
                if !keys.iter().any(|k| k == key) {
                    keys.push(key.to_owned());
                }
            }
        }
    }
    let optional: &[&str] = match section {
        "keyboard" => &["layout", "options"],
        "pointer" => &["cursor_theme"],
        "theme" => &["background_image", "pane_opacity"],
        "theme.space" => &["background_image"],
        "bar" => &["backend"],
        "components" => &["remote_reads", "commands"],
        "spacebar.cpu"
        | "spacebar.memory"
        | "spacebar.temperature"
        | "spacebar.disk"
        | "spacebar.battery"
        | "spacebar.volume" => &["warning_color"],
        _ => &[],
    };
    for key in optional {
        if !keys.iter().any(|k| k == key) {
            keys.push((*key).into());
        }
    }
    keys
}

pub(super) fn fallback(key: &str) -> Value {
    match key {
        "commands" | "remote_reads" => Value::from(toml_edit::Array::new()),
        "pane_opacity" => Value::from(1.0),
        "backend" => Value::from("auto"),
        "warning_color" => Value::from("#eca09a"),
        _ => Value::from(""),
    }
}

pub(super) fn example(section: &str) -> Option<&'static str> {
    match section {
        "window_groups" => Some("firefox = [1, 2]"),
        "env" => Some("EDITOR = \"vim\""),
        "components.registered" => Some("example = { executable = \"/usr/bin/example\" }"),
        "spacebar.on_click" => Some(r#"cpu = ["htop"]"#),
        "spacebar.custom" => Some("host = { command = \"hostname\", interval = 60 }"),
        _ => None,
    }
}

pub(super) fn new_entry(section: &str, key: &str) -> Value {
    let sample = match (section, key) {
        ("bindings.system", _) => r#"{ key = "F8", command = ["wpctl", "status"] }"#,
        ("bindings.terminal", _) => r#"{ key = "Insert", with = "shift", action = "Paste" }"#,
        ("bindings.space", _) => r#"{ key = "F8", action = "ResetView" }"#,
        ("bindings.resize", _) => r#"{ key = "F8", action = "ExitResize" }"#,
        ("bindings.move", _) => r#"{ key = "F8", action = "ExitMove" }"#,
        (_, "keys") => r#"{ key = "F8", action = "NewPane" }"#,
        ("autostart", _) => r#"["firefox"]"#,
        ("components", "commands") => {
            r#"{ name = "version", executable = "/usr/bin/git", args = ["--version"] }"#
        }
        ("components", "remote_reads") => r#""git-status""#,
        _ => return Value::from(""),
    };
    sample.parse().unwrap()
}

pub(super) fn choices(section: &str, key: &str) -> Vec<String> {
    #[cfg(feature = "lock")]
    fn scenes<T: std::fmt::Debug>(all: &[T]) -> Vec<String> {
        std::iter::once("random".to_owned())
            .chain(all.iter().map(|s| format!("{s:?}").to_lowercase()))
            .collect()
    }
    let items: &[&str] = match (section, key) {
        ("pointer", "mouse_acceleration_profile") => &["adaptive", "flat"],
        #[cfg(feature = "lock")]
        ("spacelock", "animation") => return scenes(spacelock::Animation::ALL),
        #[cfg(feature = "lock")]
        ("spacelock", "shader") => return scenes(spacelock::Shader::ALL),
        #[cfg(feature = "lock")]
        ("spacelock", "position") => &[
            "center",
            "top-left",
            "top",
            "top-right",
            "bottom-right",
            "bottom",
            "bottom-left",
        ],
        ("notifications", "sound") => &["space", "voice", "file", "off"],
        ("notifications", "position") => &["top-left", "top-right", "bottom-right", "bottom-left"],
        ("bar", "position") => &["top", "bottom"],
        ("bar", "visibility") => &["always", "auto", "leader", "hidden"],
        ("bar", "status_colors") => &["provider", "theme"],
        ("bar", "backend") => &["auto", "i3bar", "layer-shell"],
        ("compositor.style", "border") => &["rounded", "plain", "double", "thick", "none"],
        ("voice", "backend") => &["whisper", "vosk"],
        ("compositor.animations", "transfer_style") => &["rat", "dot"],
        (_, "leader" | "tui_leader") => &["super", "alt", "ctrl"],
        _ => &[],
    };
    items.iter().map(|s| s.to_string()).collect()
}
