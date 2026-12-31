# Spacebar

A single-line status bar for Wayland compositors with layer-shell support. Ratspace includes Spacebar in its binary and starts it when you attach a graphical viewer.

Click a tab or scroll over the numbers to switch tabs. Tiny rectangles show how the panes are arranged. Click the session name or a remote to open its component. The clock stays put. Each remote appears once beside the session name. Its miniature panes and live summaries use its planet color.

In Ratspace, hold the leader to see pixelated previews of your terminals, components and graphical apps on the minimap. Click a miniature to focus it or drag across tabs to switch. In Space, the map follows your actual layout. Click open space to jump there or drag the yellow viewport to pan. Set `minimap = false` under `[spacebar.tabs]` to disable the map.

`activity` shows the current task or percentage. Requests for input take priority. Click the text to focus the pane. When a job finishes, the task clears and Notifications handles the result.

A green dot under a tab marks recent terminal output. A pulsing dot marks a running task. A check mark means it finished and an exclamation mark means it failed or needs attention.

The `network` module shows the local IPv4 address. Hover to see the interface, traffic totals and round-trip time in milliseconds for each connected remote session.

Inside Ratspace, click a widget to open its tool in the current tab. Network opens [Impala](https://github.com/pythops/impala), Bluetooth opens [bluetui](https://github.com/pythops/bluetui), CPU opens `btop` and volume opens `wiremix`. Install the tools separately. Set a command for any system widget under `[spacebar.on_click]`, for example `volume = ["alsamixer"]`. Arguments are passed literally.

Hover over a tab or remote to see its panes, or the session name for a list of tabs. Hover over a task or live component to read a longer summary.

Hover over the clock for a calendar, volume for the output device or battery for the remaining charge. Disk shows usage and free space. Hover over CPU or memory to see the last minute of readings. Add `"temperature"` for a similar chart.

Set `previews = false` under `[spacebar.theme]` to turn off previews, or `animate_previews = false` to skip the animation. Use `animate_notices = false` to disable mode and layout fades. Set `particles = false` to turn off sparks around changed items.

## Inside Ratspace

Edit `~/.config/ratspace/ratspace.toml` and run `ratspace reload`.

```toml
[bar]
command = ["spacebar"]
visibility = "always" # always, auto, leader or hidden
position = "top"      # top or bottom

[spacebar]
integration = true
left = ["session", "remotes", "activity", "live"]
center = ["tabs"]
right = ["network", "bluetooth", "cpu", "memory", "disk", "volume", "battery", "clock"]
details = [] # while holding the leader

[spacebar.theme]
height = 36
font = "monospace"
font_size = 24.0
spacing = 24
stars = true
twinkle = true
previews = true
animate_previews = true
animate_notices = true
particles = true
background = "#111827"
foreground = "#d6deeb"
accent = "#f6c453"
muted = "#91a4bc"
success = "#a3be8c"
warning = "#eca09a"

# Click a system widget to open a pane in the current tab. Use [] to disable.
[spacebar.on_click]
network = ["sudo", "impala"]
bluetooth = ["bluetui"]
cpu = ["btop"]
volume = ["wiremix"]

[spacebar.tabs]
layout_preview = true
minimap = true
progress = true
attention = true
remote_colors = true

[spacebar.activity]
max_length = 40

# Set warning = 0 to disable a warning or override its color with warning_color.
[spacebar.cpu]
warning = 90 # percent used
# warning_color = "#f6c453"

[spacebar.memory]
warning = 90 # percent used

[spacebar.temperature]
warning = 80 # °C

[spacebar.battery]
format = "{icon} {percent}% {remaining}"
warning = 20 # percent remaining

[spacebar.disk]
paths = ["/"]
format = "{path} {available} free"
warning = 5 # percent free

[spacebar.volume]
warning = 101 # percent

[spacebar.clock]
format = "%d-%m-%Y %H:%M:%S"

[spacebar.i3status]
command = ["i3status"]
```

Warnings use `[spacebar.theme].warning` in the bar and hover previews. Battery and disk warn at or below their thresholds. CPU, memory, temperature and volume warn at or above theirs. Charging and muted audio skip the warning.

Move, Resize, Snapshot and layout changes appear next to the tabs. To show extra details while holding the leader, set `details = ["layout", "panes", "pane"]`. Stars twinkle in the gaps between labels. Under `[spacebar.theme]`, set `twinkle = false` to keep them still or `stars = false` for a plain background.

With `always`, tiled panes leave room for the bar. With `auto`, move the pointer to the configured edge to reveal it. With `leader`, hold the leader to see it. Both overlay modes leave the layout alone. Use `hidden` to disable the bar.

To replace Spacebar, set `command = ["waybar"]` or use another panel with `backend = "layer-shell"` under `[bar]`. External panels control their own placement. Existing [i3bar providers](https://i3wm.org/docs/i3bar-protocol.html) such as `command = ["i3status"]` still use Ratspace's built-in status renderer.

## Component summaries

`live` follows open components across tabs. Each local or imported instance gets its own entry. Click it to float that pane with its connections intact. Close the pane to clear its entry.

Pin a component by name in any module list. For example, `center = ["costs", "live"]` keeps Costs first without repeating it in `live`. When no pane is open, bundled Spacebar shows workspace totals for Costs, Notifications, Ports and Processes. Other pinned components show a launcher. Click to open a popup.

Registered components use `@name`. Implement [`Component::compact`](https://ratspace.io/docs/component-sdk.html#show-a-spacebar-summary) to supply the text.

## Standalone

From the repository root, run `cargo install --path crates/spacebar`. Start `spacebar` from your compositor's startup configuration. Use `spacebar -c PATH` for another file or `spacebar --no-ratspace` to skip workspace integration.

Spacebar reads `$XDG_CONFIG_HOME/spacebar/config.toml` (normally `~/.config/spacebar/config.toml`). Use the same settings as above without the `spacebar.` prefix. Ratspace also reads this file, then applies its inline overrides and bar position.

```toml
position = "bottom"
integration = false
left = ["network", "volume"]
center = ["clock"]
right = ["cpu", "memory", "battery"]

[clock]
format = "%d-%m-%Y %H:%M:%S"
```

## Modules

| Group | Names |
| --- | --- |
| Workspace | `tabs`, `session`, `remotes`, `layout`, `mode`, `pane`, `panes`, `components` |
| Reports | `activity`, `attention`, `live` |
| Components | `costs`, `notifications`, `ports`, `processes`, `worktrees`, `diff`, `runner`, `watcher`, `@name` |
| System | `network`, `volume`, `battery`, `clock`, `cpu`, `memory`, `temperature`, `disk`, `bluetooth` |
| External | `i3status`, `custom.NAME` |

Workspace modules use `RATSPACE_SOCKET` when available. Volume listens to PulseAudio or PipeWire's Pulse server. Modules without a data source disappear.

For another disk, use `paths = ["/", "/drv2"]` under `[spacebar.disk]`. Use `{available}` for free space or `{percent}%` for space used. Battery time appears when the device reports a discharge rate or a time estimate.

To mix i3bar blocks and scripts with Spacebar modules, add them to a list. Only use commands you trust. Spacebar runs custom commands with `sh -c` and reads their text output. The interval is in seconds.

```toml
[spacebar]
right = ["custom.kernel", "i3status", "clock"]

[spacebar.custom.kernel]
command = "uname -r"
interval = 3600
on_click = "notify-send Kernel \"$(uname -r)\""

[spacebar.i3status]
command = ["i3status"]
```
