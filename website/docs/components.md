# Components

**Unix pipes for your desktop.**

A component is a small program with its own pane. Connect it to a terminal, a graphical app or another component to share data like file paths, screenshots and command output.

In a Git project, connect **Explorer → Diff**. Select a modified file in Explorer and its changes appear in Diff.

<div id="component-picker"></div>

<div class="component-start">
<section>

## Open a component

Press <kbd>Super</kbd>+<kbd>C</kbd> to open the picker over your workspace. Browse with the arrows or search with <kbd>/</kbd>.

Press <kbd>Enter</kbd> to open a pane or <kbd>Shift</kbd>+<kbd>Enter</kbd> for a popup. On the canvas, tools such as Runner grow as output arrives. Resize one by hand to keep that size. To run independently of the current pane, press <kbd>Space</kbd> to clear **Link pane** before opening.

In components that support it, press <kbd>c</kbd> to collapse the pane to a live summary and <kbd>e</kbd> to expand it.

</section>
<section>

## Connect panes

Zoom out with <kbd>Super</kbd>+<kbd>Space</kbd>. Drag **⊕** from sender to receiver. Drag from an unconnected local pane or a [Spacebar widget](#connect-spacebar) to empty Space to choose a component. A yellow marker follows each update. Click **⊖**, then a new pane to reconnect or empty space to disconnect.

For keyboard control, press <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> on any pane. Ratspace zooms out for you. Use the arrows or <kbd>j</kbd>/<kbd>k</kbd> to select a connection. Press <kbd>Enter</kbd> to connect **⊕**, <kbd>Delete</kbd> to disconnect **⊖** or <kbd>Esc</kbd> to cancel.

</section>
</div>

## Try it with two apps

1. Open a browser and a chat app in separate panes. Click the chat's message box.
2. Focus the browser and open **Window Capture**. It takes a screenshot.
3. In Space, drag **⊕** from Window Capture to the chat pane. If the app accepts pasted images, the screenshot appears in your draft.

## How panes share updates

| Kind | What the receiver gets | Example |
| --- | --- | --- |
| State | The latest value, even if you connect later | Explorer's selected file |
| Signal | An event after you connect | Watcher reports a save |
| Stream | New output as it arrives | Runner's test log |

In Notifications, Processes and Costs, press <kbd>Tab</kbd> to switch between connected panes and the **workspace** (all panes in this session).

Pick a sender and a receiver to see what passes between them.

<div id="connection-demo"></div>

<details id="component-actions" class="component-table">
<summary>What happens when you connect components?</summary>

| Connect | What happens |
| --- | --- |
| Watcher → [Runner](#runner) | Each matching save runs your command if auto-run is on. |
| Runner → Runner | With auto-run on, the second Runner starts only if the first succeeds. |
| Runner → [Notifications](#notifications) | Get the command, exit code and duration on success or failure. Cancelled runs stay quiet. |
| Notifications → Runner | With auto-run on, new messages matching the current filter trigger your command. |
| Watcher → Notifications | Get one alert per batch of matching file changes. |
| Watcher or Runner → Explorer, Diff or Worktrees | The view refreshes on file changes or command exits. |
| Explorer → [Diff](#diff) | Select a modified file to see its patch. |
| Runner → [Prompt Builder](#prompt-builder) | Use `{{errors}}` to include the last failure in a prompt. |
| [Voice](#voice) → Prompt Builder | Dictate a prompt and press <kbd>Enter</kbd> to fill `{{text}}`. |
| Window Capture → Prompt Builder | Use `{{screenshot}}` to attach the latest capture. |
| Prompt Builder → Diff | Press <kbd>b</kbd> in Diff to compare the next published prompt with the current one. |
| [Spacebar](#connect-spacebar) → Runner | Run a command when the reading changes. Use `$RATSPACE_WIDGET`, `$RATSPACE_TEXT` and `$RATSPACE_VALUE` (JSON) in your script. |
| Spacebar → Notifications | Show a notification when the reading changes. |
| Spacebar → Prompt Builder | Insert the current reading with `{{text}}`. |

</details>

<details id="component-ports" class="component-table">
<summary>Component inputs and outputs</summary>

| Component | Input | Output |
| --- | --- | --- |
| [Watcher](#watcher) | Directory and glob | Watched root and file changes (signal) |
| [Runner](#runner) | Root, file or Spacebar changes, notifications, successful exit or run signal | Directory, logs, latest output, errors and exit signal |
| [Window Capture](#window-capture) | App, terminal, component or capture trigger | PNG screenshot |
| [Voice](#voice) | Microphone, connected text or recording signals | Recording status, live partials and published text |
| [Prompt Builder](#prompt-builder) | Files, screenshots, diffs, logs or text | Reviewed prompt |
| [Diff](#diff) | Git changes, files, prompts, text or screenshots | Patch or image comparison |
| [Explorer](#explorer) | Directory, file, screenshot, diff or refresh signal | Selected path and refresh signal |
| [Notifications](#notifications) | Runner results, Watcher saves, Spacebar changes, alerts and approvals | New message signal, dismissals and replies |
| [Worktrees](#worktrees) | Git repository | Terminal in a worktree |
| [Processes and ports](#processes-and-ports) | Panes, workspace or Runner exit | Processes and listening ports |
| [Costs](#costs) | Usage reports | Token counts and cost estimates |
| [Snapshots](#snapshots) | Selected panes | Reusable workflow |
| [Sessions](#sessions) | Running and saved desktops | Attached session |
| [Remotes](#remotes) | SSH hosts and paired devices | Live panes, tabs or workspaces |

</details>

<span id="explore-a-project"></span>

## Development

### Explorer

[Drag a file](remotes.md#move-files-between-machines) onto another Explorer to copy it across machines. Press <kbd>t</kbd> to open a terminal in the selected folder or a file's parent directory, locally or on the remote host.

<kbd>Enter</kbd> previews text, Markdown and images. <kbd>Esc</kbd> goes back. Use <kbd>Shift</kbd>+<kbd>C</kbd> for Git changes, <kbd>d</kbd> for a diff and <kbd>s</kbd> to sort by date or name.

<div class="component-demo" data-example="explorer"></div>

### Diff

Review Git changes or compare files, screenshots, command output or published prompts. <kbd>b</kbd> pins a baseline. <kbd>g</kbd> returns to Git.

<div class="component-demo" data-example="diff"></div>

### Worktrees

Press <kbd>Enter</kbd> to open a terminal in the selected Git worktree.

<div class="component-demo" data-example="worktrees"></div>

<span id="automate-a-project"></span>

## Automation

### Watcher

Try `**/*.rs !**/generated/**` to watch Rust files outside generated directories. <kbd>Enter</kbd> starts or pauses watching. Watcher respects `.gitignore` and `.ignore`.

<div class="component-demo" data-example="watcher"></div>

### Runner

With Watcher focused, open Runner. Type `cargo test` or choose a preset with <kbd>Tab</kbd>. Press <kbd>Enter</kbd> to run once.

Press <kbd>Shift</kbd>+<kbd>Enter</kbd> for a new line. Click a live input to insert its variable, such as `$RATSPACE_PERCENT` from the battery widget.

To run on each matching save, press <kbd>Ctrl</kbd>+<kbd>A</kbd> while editing or <kbd>a</kbd> after a run. Press <kbd>Esc</kbd> to stop the command and turn off auto-run.

<div class="component-demo" data-example="runner"></div>

<span id="work-with-an-agent"></span>

## AI and input

### Prompt Builder

Connect an agent terminal and Window Capture. Type `Explain {{screenshot}}`. Review opens when all inputs are ready. Press <kbd>?</kbd> for examples or <kbd>Ctrl</kbd>+<kbd>T</kbd> for templates.

<div class="component-demo" data-example="prompt-builder"></div>

Check the destination before sending. A connection from Prompt Builder sets the destination. Otherwise, press <kbd>Tab</kbd> to choose one. In review, <kbd>Enter</kbd> pastes a draft.

**<kbd>Ctrl</kbd>+<kbd>P</kbd> submits once when the inputs are ready.** A shell may execute the prompt as a command.

### Window Capture

Open Window Capture from an app, terminal or component to save and copy a screenshot of that pane. <kbd>Tab</kbd> switches targets, <kbd>Enter</kbd> captures again and <kbd>a</kbd> captures changes without replacing your clipboard.

<div class="component-demo" data-example="window-capture"></div>

Press <kbd>r</kbd> to crop. Move with the arrows and hold <kbd>Shift</kbd> to resize.

### Voice

Press <kbd>Super</kbd>+<kbd>V</kbd> to dictate into the focused pane. Press it again to paste the transcript or <kbd>Esc</kbd> to cancel. Dictation never presses Enter.

For a draft you can edit, open **Voice**. Press <kbd>Space</kbd> to start and stop recording.

<div class="component-demo" data-example="voice"></div>

| Key | Action |
| --- | --- |
| <kbd>m</kbd> / <kbd>b</kbd> | Choose a microphone or switch engines for this session |
| <kbd>e</kbd> / <kbd>v</kbd> | Edit here or open `$EDITOR` inside Voice |
| <kbd>Enter</kbd> | Publish to connected panes |
| <kbd>a</kbd> | Auto-publish finished recordings |
| <kbd>?</kbd> | Show all shortcuts |

<details>
<summary>Set up local dictation</summary>

1. Install PipeWire's `pw-record` and `pw-dump`.
2. Install [Whisper](https://github.com/ggml-org/whisper.cpp/tree/master/examples/cli) (`whisper-cli`) for multilingual dictation or [Vosk](https://alphacephei.com/vosk/) (Python 3 and `vosk`) for streaming words.
3. In Voice, press <kbd>b</kbd> to choose the engine, then <kbd>d</kbd> to check setup. Press <kbd>Enter</kbd> to download its model.

Recognition runs locally, including when you dictate into a remote terminal. See [voice settings](../../crates/ratspace/config/ratspace.toml) for custom models and commands.

</details>

### Costs

Track Codex and Claude Code token usage, estimated costs and [reported totals](api.md#session-costs).

<div class="component-demo" data-example="costs"></div>

<span id="monitor-your-workspace"></span>

## Monitoring

### Processes and ports

Check memory use. Press <kbd>p</kbd> to see which processes own each port.

<div class="component-demo" data-example="processes-and-ports"></div>

### Notifications

Press <kbd>Enter</kbd> to review a message or [approval](api.md#ask-for-approval). Press <kbd>f</kbd> to filter messages or <kbd>s</kbd> to change [banners and sounds](notifications.md#sound).

<div class="component-demo" data-example="notifications"></div>

## Desktop

### Sessions

[Switch desktops](sessions.md#switch-sessions) while your programs keep running.

<div class="component-demo" data-example="sessions"></div>

### Remotes

Press <kbd>Super</kbd>+<kbd>U</kbd>. Select a session, tab or pane and press <kbd>o</kbd> to launch an app there. Type `firefox` or use ↑ and ↓ for frequently used programs on that session. Press Enter to bring the new pane here.

Press <kbd>n</kbd> to add a [remote machine](remotes.md) or <kbd>S</kbd> to show SSH aliases. Select a pane and press <kbd>Enter</kbd> to import or focus it.

Select a session, tab or pane and press <kbd>Shift</kbd>+<kbd>N</kbd> to open a new terminal there. <kbd>Shift</kbd>+<kbd>F</kbd> controls [file dragging](remotes.md#move-files-between-machines) from this machine. Press <kbd>?</kbd> for shortcuts.

<div class="component-demo" data-example="remotes"></div>

### Snapshots

[Save a group of panes](snapshots.md) with <kbd>n</kbd>. Press <kbd>Enter</kbd> to open a fresh copy.

<div class="component-demo" data-example="snapshots"></div>

### Clipboard

Press <kbd>Super</kbd>+<kbd>Y</kbd> to search [text you copied](configuration.md#clipboard-history). <kbd>Enter</kbd> copies an entry again and <kbd>Delete</kbd> removes it.

<div class="component-demo" data-example="clipboard"></div>

Type words in any order to filter. Search covers the first 1 KiB of each entry.

Copies marked as sensitive by a password manager stay inside Ratspace and aren't saved.

### Emoji Picker

Press <kbd>Super</kbd>+<kbd>.</kbd> and type to search. Use <kbd>←</kbd> and <kbd>→</kbd> to switch between emoji, kaomoji, Unicode and Nerd Font icons. Press <kbd>Enter</kbd> to insert or <kbd>Ctrl</kbd>+<kbd>Y</kbd> to copy.

<div class="component-demo" data-example="emoji-picker"></div>

Inspired by [latuicon](https://github.com/coko7/latuicon).

## Connect Spacebar

Run a command when your battery level changes.

1. Open [Runner](#runner) and zoom out.
2. Drag the battery icon from [Spacebar](configuration.md#status-bar) onto Runner.
3. Type `echo "Battery at $RATSPACE_PERCENT%"` and press <kbd>Ctrl</kbd>+<kbd>A</kbd> to enable auto-run.

<div id="widget-demo"></div>

The command runs when the charge level or charging status changes. Detaching pauses updates.

## Create a component

Use the [CLI](api.md#component-ports) to send data from a script. [Build your first component](build-a-component.md) with [Ratatui](https://ratatui.rs/) and [ratcn](https://ratcn.com/).
