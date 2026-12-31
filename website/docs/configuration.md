# Configuration

Run `ratspace config` or press <kbd>c</kbd> on the launch screen. Pick a setting to preview it, then press <kbd>Ctrl</kbd>+<kbd>S</kbd> to save.

<div id="config-demo"></div>

To edit by hand, open `~/.config/ratspace/ratspace.toml` and run `ratspace reload`. If you set `XDG_CONFIG_HOME`, use `$XDG_CONFIG_HOME/ratspace/ratspace.toml`.

<details>
<summary>Download the default config</summary>

[View defaults](../../crates/ratspace/config/ratspace.toml) or create a config without overwriting an existing file.

```sh
config="${XDG_CONFIG_HOME:-$HOME/.config}/ratspace/ratspace.toml"
test -e "$config" || curl -fsSL --create-dirs --remove-on-error \
  https://ratspace.io/ratspace.toml -o "$config"
```

</details>

[Key bindings](key-bindings.md) · [Input](#input) · [Status bar](#status-bar) · [Screen lock](#screen-lock) · [Appearance](#appearance)

## Shortcuts

The default leader is <kbd>Super</kbd>. To use a different key, change `leader` under `[bindings.multiplexer]`, `[bindings.space]`, `[bindings.move]` and `[bindings.resize]`.

A `keys` list replaces all shortcuts in that section. Copy the [default bindings](../../crates/ratspace/config/ratspace.toml) before editing them. Run `ratspace reload` to apply your changes.

<details>
<summary>Customize screenshot keys</summary>

Use `leader = false` for keys that work on their own. These are the defaults in `[bindings.multiplexer].keys`.

```toml
{ key = "Print", leader = false, action = "Screenshot" },
{ key = "Print", leader = false, with = "shift", action = "ScreenshotRegion" },
{ key = "Print", action = "ScreenshotPane" },
```

</details>

### Run a command

Add a shortcut to `[bindings.multiplexer].keys`. `Exec` runs in the background in the active pane's directory. Each argument is passed literally.

```toml
{ key = "u", action = "Exec", command = ["vpn.sh", "select"] },
```

<details>
<summary>Open a program or component as a popup</summary>

For interactive programs, use `ExecPopup` in either view. Press the shortcut again or quit the program to close the floating pane. Width and height are percentages from 10 to 100 and default to 80.

```toml
{ key = "g", with = "alt", action = "ExecPopup", command = ["lazygit"] },
{ key = "s", with = "alt", action = "ExecPopup", command = ["systemctl-tui"], width = 90, height = 90 },
```

To toggle a [component](components.md#open-a-component) as a popup in either view, add `popup = true` to its shortcut. The picker floats by default.

```toml
{ key = "e", with = "shift", action = "ToggleComponent", component = "explorer", popup = true, width = 70, height = 80 },
```

</details>

### System keys

Volume keys change audio by 1% (`wpctl`) and brightness keys change the display by 5% (`light`). Both control the local machine, even in a remote session.

Edit `[bindings.system].keys` to change commands. Set `volume_feedback = false` under `[bindings.system]` to mute the volume chirp.

## Autostart

Start programs once when a session starts, including headless sessions. Each list is a program and its arguments. Reloading or reconnecting won't start them again.

```toml
[autostart]
commands = [["firefox", "--new-window"]]
```

<details id="group-apps-automatically">
<summary>Open apps on specific tabs</summary>

Find the app's `app_id` with `ratspace app list --json`. Add rules to `ratspace.toml` and run `ratspace reload`.

```toml
[window_groups]
firefox = 2
discord = [1, 3]
spotify = "*" # all tabs
```

Rules apply to the first window from each shell. An explicit `--tab` wins.

</details>

## Input

### Keyboard layout and options

Set an XKB layout or options and run `ratspace reload`. Omit them to use the XKB defaults.

```toml
[keyboard]
layout = "fr" # or "de", "us(dvorak)"
options = "caps:escape" # map Caps Lock to Escape, or e.g. "ctrl:nocaps,compose:ralt"
```

Shortcuts use unshifted characters. On AZERTY, rebind the tab shortcuts to the symbols on the number row.

### Mouse and touchpad

Mouse acceleration defaults to `"adaptive"`. Choose `"flat"` for a constant speed. Touchpads always use adaptive acceleration.

To focus a pane by hovering over it, enable `hover_focus` (off by default). Set a delay from 0 to 5000 milliseconds. Zero focuses immediately.

<details>
<summary>Pointer settings</summary>

```toml
[pointer]
mouse_acceleration = -0.2 # -1.0 to 1.0
mouse_acceleration_profile = "flat"
touchpad_acceleration = 0.3
hover_focus = true
hover_focus_delay_ms = 250
```

</details>

In Space, hold <kbd>Super</kbd> and drag with the right mouse button anywhere on a pane to resize it.

### Touchscreen

Tap to focus a pane. Swipe inside a terminal or component to scroll. Drag a pane by its header or drag a split border to resize it.

In Space, drag the background to pan, pinch to zoom and double-tap empty space to open a terminal. Touch-aware Wayland apps handle their own gestures.

## Clipboard history

Sessions share clipboard history until logout by default.

```toml
[clipboard]
history_entries = 100 # 0 disables the history
persist = false       # true stores the history unencrypted in ~/.local/state/ratspace/clipboard.db
```

Restart the session after changing `persist`. Turning it off leaves saved entries on disk.
To clear them first, set `history_entries = 0` with `persist = true` and run `ratspace reload`.

<span id="status-bar"></span>

## Status bar (spacebar)

Ratspace includes [Spacebar](https://github.com/orhun/ratspace/tree/main/crates/spacebar), a status bar you can also run standalone on Wayland compositors with layer-shell support.

Hover over a widget for details. Hold <kbd>Super</kbd> to see the minimap and click a pane to focus it.

<div id="status-bar-demo"></div>

### Choose a layout

Edit `ratspace.toml` and run `ratspace reload`. Each list sets the order of the widgets.

<details>
<summary>Top and bottom bar examples</summary>

**Top bar with activity and system stats**

```toml
[bar]
position = "top"
visibility = "always" # always, auto, leader or hidden

[spacebar]
left = ["session", "remotes", "activity", "live"]
center = ["tabs"]
right = ["cpu", "memory", "battery", "clock"]

[spacebar.clock]
format = "%H:%M:%S"
```

**Compact bottom bar**

```toml
[bar]
position = "bottom"

[spacebar]
left = ["tabs"]
center = ["clock"]
right = ["battery"]

[spacebar.clock]
format = "%A  %H:%M"

[spacebar.theme]
accent = "#a3be8c"
```

</details>

### Customize widgets

| Section | Setting | Effect |
| --- | --- | --- |
| `[spacebar.tabs]` | `minimap = false` | Hide the minimap |
| `[spacebar.theme]` | `previews = false` | Disable hover previews |
| `[spacebar.theme]` | `particles = false` | Turn off sparks on updates |
| `[spacebar.battery]` | `warning = 15` | Highlight the battery below 15% |
| `[spacebar.on_click]` | `cpu = ["htop"]` | Open `htop` when you click CPU usage |

The `live` widget shows summaries from open components. To keep a summary visible, add its name, such as `"costs"`, to a widget list.

In Space, [connect a widget to a component](components.md#connect-spacebar) to act on changes.

<span id="screen-lock"></span>

## Screen lock (spacelock)

The default `lock` feature includes [Spacelock](https://github.com/orhun/ratspace/tree/main/crates/spacelock). Without it, automatic locking and shortcuts that require a lock, including suspend, are disabled. Spacelock also runs standalone on Wayland compositors that support `ext-session-lock-v1`.

Press <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>L</kbd> to lock. Type your local account password and press <kbd>Enter</kbd> to unlock.

<div id="screen-lock-demo"></div>

Preview effects in `ratspace config` under **Desktop → Screen lock** or edit `ratspace.toml`.

```toml
[spacelock]
idle_seconds = 300   # 0 disables automatic locking
animation = "random" # background, e.g. "saturn" or ["galaxy", "eclipse"]
shader = "random"    # lettering, e.g. "moonlight", "stardust" or "solar"
position = "center"  # center, top, bottom or a corner such as bottom-left
```

With `"random"`, the ASCII logo animates between scenes every 15 seconds. Use a list to rotate through favorites or a single name to keep an effect fixed.

> Spacelock locks the local display only. In windowed mode it covers just the Ratspace window. Other connected devices keep their access.

## Appearance

### Themes

Open **Themes** in `ratspace config` to preview a palette. For individual colors, edit `[theme]` for terminals, `[theme.space]` for stars and `[spacebar.theme]` for the status bar.

### Animations

Under `[compositor.animations]`, set durations in milliseconds, such as `tab_ms = 140`. Use `0` to skip one animation or `enabled = false` to disable all.

<details>
<summary>Toggle individual animations</summary>

Turn off individual effects with these settings.

| Setting | Effect |
| --- | --- |
| `startup = false` | Show the finished splash logo immediately. |
| `orbiting_borders = false` | Hide the moving light around panes reporting [work in progress](api.md#program-status). |
| `activity_traces = false` | Hide the four-second output graph in local and remote terminal titles. |

</details>

In Space, a small rat follows the connection when a component receives data. Set `transfer_style = "dot"` under `[compositor.animations]` to use a dot instead, or `transfer_ms = 0` to hide the animation.

Session rendering follows the display refresh rate up to 60 FPS. Change `max_fps` under `[output]` to set a different limit. Check it with `ratspace workspace stats`.

### Wallpaper

In `ratspace config`, open **Desktop > Terminal** or **Desktop > Space** to preview a PNG, JPEG or WebP wallpaper. Each view has its own setting.

```toml
[theme]
background_image = "~/Pictures/wallpaper.jpg"
pane_opacity = 0.8

[theme.space]
background_image = "~/Pictures/space.jpg"
```

`pane_opacity` ranges from `0.0` (transparent) to `1.0` (opaque). It only affects the multiplexer. Remove the Space wallpaper to restore the starfield. Relative paths start at the config directory.

## Desktop portals

In TTY sessions, Ratspace registers a native `org.freedesktop.impl.portal.desktop.ratspace` backend for `Settings` (dark/light appearance and accent color derived from `[theme]` and `[compositor.style]`), `Screenshot` (with explicit user-consent picker and `PickColor`), and optional `FileChooser`.

By default, file dialogs use your installed graphical portal (`gtk`, `kde`, or `lxqt`). To use Ratspace's built-in Explorer component in a floating dialog pane instead, enable it in `ratspace.toml` and run `ratspace reload`:

```toml
[compositor]
file_chooser = "explorer"
```

Explorer matches MIME filters by filename extension. It rejects the entire `SaveFiles` request if a proposed name is invalid or contains a directory. Switching back to `system` closes pending Explorer dialogs. If your portal frontend runs without a systemd user manager, restart it after changing routes.

Ratspace upgrades its own defaults in `$XDG_DATA_HOME/xdg-desktop-portal` and leaves custom routes unchanged. To use an external terminal file chooser such as `xdg-desktop-portal-termfilechooser` (`yazi` / `lf`), override the route in `~/.config/xdg-desktop-portal/ratspace-portals.conf`:

```ini
[preferred]
default=gtk;kde;lxqt
org.freedesktop.impl.portal.Settings=ratspace;gtk;kde
org.freedesktop.impl.portal.Screenshot=ratspace
org.freedesktop.impl.portal.FileChooser=termfilechooser
org.freedesktop.impl.portal.ScreenCast=wlr
```
