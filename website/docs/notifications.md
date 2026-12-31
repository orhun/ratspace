# Notifications

Press <kbd>Super</kbd>+<kbd>C</kbd> and choose **Notifications** for desktop messages, [program reports](api.md#program-status) and [approval requests](api.md#ask-for-approval).

Connect [Runner](components.md#runner) → Notifications to get an alert when a command finishes or fails.

## Where messages appear

In Space, banners appear beside the source pane when possible. Otherwise they appear in your chosen corner.

<div id="banner-demo"></div>

[Imported panes](remotes.md#import-into-your-current-desktop) show alerts here. If you click an action, it runs on the server. For graphical apps, Ratspace must handle desktop notifications on that machine.

## Sound

Press <kbd>m</kbd> or click **Mute** to silence alerts across the session. Banners stay visible. Press <kbd>m</kbd> again to restore your sound.

Open Notifications and press <kbd>s</kbd>. Select **Sound** with <kbd>↓</kbd>, then use <kbd>←</kbd> or <kbd>→</kbd> to choose a mode. Press <kbd>r</kbd> to preview and <kbd>Enter</kbd> to save.

| Sound | What you hear |
| --- | --- |
| `space` | A short chime (default) |
| `voice` | The title and message read aloud by [`voice.reader`](components.md#voice) |
| `file` | Your own sound. Press <kbd>e</kbd>, enter a path such as `~/Sounds/ping.ogg` and press <kbd>Enter</kbd>. |
| `off` | Silent banners |

The chime and custom files use `pw-play`. Speech defaults to `espeak-ng`. A cloud reader will receive notification text.

## Read and respond

Click a banner to focus its source and run the default action. Right-click to dismiss it.

| Key | In Notifications |
| --- | --- |
| <kbd>Enter</kbd> | Review a message or run the selected action |
| <kbd>←</kbd> / <kbd>→</kbd> | Choose an action |
| <kbd>y</kbd> / <kbd>n</kbd> | Approve or deny a request |
| <kbd>o</kbd> / <kbd>d</kbd> | Open the source app or dismiss the message |
| <kbd>f</kbd> | Filter by source or type |
| <kbd>m</kbd> | Mute or unmute alerts |
| <kbd>s</kbd> | Preview banners and sounds |
| <kbd>Tab</kbd> | Switch between connected panes and the whole workspace |

<details id="configuration">
<summary>Configure banners and sounds in ratspace.toml</summary>

Settings save to [ratspace.toml](configuration.md). Run `ratspace reload` after manual edits.

```toml
[notifications]
enabled = true
sound = "space"        # space, voice, file or off
muted = false
sound_file = ""        # used with sound = "file"
position = "top-right" # top-left, top-right, bottom-left or bottom-right
timeout = 5            # seconds
font_size = 26         # pixels, 12 to 48
width = 46             # columns
margin = 12            # pixels
max_visible = 3
```

</details>

<details id="test-a-notification">
<summary>Test a notification</summary>

Run either command in a Ratspace terminal. The first sends a terminal alert. The second uses the desktop notification service.

```sh
printf '\033]9;Terminal task finished\007'
notify-send "Build complete" "All tests passed"
```

If only the first works, another desktop or session may be handling D-Bus notifications.

Terminal programs can use OSC 9, 99 or 777. A bell also works when the terminal is unfocused.

</details>
