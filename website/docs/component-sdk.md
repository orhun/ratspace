# Component SDK

Start with [Build a component](build-a-component.md) to create a pane that follows Explorer's selection. Use this page when you want to add features to your own component.

- **Build** · [Drawing and input](#draw-a-widget) · [Background work](#background-work)
- **Connect** · [Ports](#connect-panes-and-share-data) · [Local and remote files](#read-local-and-remote-inputs) · [Commands](#run-an-approved-command) · [Remote execution](#run-a-component-on-the-source-machine)
- **Integrate** · [Snapshots](#snapshot-settings) · [Shortcuts](#add-a-shortcut) · [Coding agents](#give-an-agent-a-task) · [Troubleshooting](#troubleshooting)

## Draw a widget

The prelude includes Ratatui widgets, [ratcn](https://ratcn.com/) controls and
Crossterm events. Draw the entire pane on each `render`. The SDK sends
only the cells that changed. Resizing triggers a redraw automatically.

| Method | When Ratspace calls it |
| --- | --- |
| `ports` | Once at startup to declare inputs and outputs |
| `event` | On a key, mouse, paste, focus or resize event |
| `message` | For each matching update from a connected pane |
| `disconnected` | When a source closes, disconnects or gets replaced |
| `tick` | About every two seconds while the pane is visible |
| `render` | When the pane needs to be drawn |

Return `true` from an event, message, disconnect or tick handler when the
display needs to change. Ratspace draws once after a batch of messages.
Keep file reads and commands [off the UI thread](#background-work).

<details>
<summary>Example with a progress bar and keyboard input</summary>

Try this as a separate `src/main.rs`. Press <kbd>Enter</kbd> to advance the bar.
Ignoring key repeats keeps a held key from counting as several steps.

```rust
use ratspace_component::prelude::*;

struct Progress(u8);

impl Component for Progress {
    fn event(&mut self, event: Event) -> bool {
        if let Event::Key(key) = event
            && key.kind == crossterm::event::KeyEventKind::Press
            && key.code == KeyCode::Enter
        {
            self.0 = (self.0 + 1) % 5;
            return true;
        }
        false
    }

    fn render(&mut self, buffer: &mut Buffer) {
        let [title, bar] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
        ]).areas(buffer.area);
        Paragraph::new("Press Enter to advance").bold().render(title, buffer);
        ProgressWidget::new(self.0 as f64 / 4.0).render(bar, buffer);
    }
}

fn main() -> std::io::Result<()> {
    run(Progress(0))
}
```

Run `cargo run` to preview a component that uses `run` in a regular terminal.
Press <kbd>Ctrl</kbd>+<kbd>C</kbd> to quit. Test connections, workspace calls
and native images inside Ratspace.

</details>

### Show a Spacebar summary

Add this method to the `Progress` implementation above. Spacebar shows it while the pane is open. Clicking the percentage opens the same pane as a popup.

```rust
fn compact(&self) -> Option<String> {
    Some(format!("Build {}%", self.0 * 25))
}
```

Return `None` to clear the summary. Use data you already have. Ratspace calls this after rendering and sends only changes. Keep it to one line, up to 160 UTF-8 bytes. Workspace viewers and API clients can read the text.

### Mouse, titles and images

- Mouse coordinates start at `(0, 0)` inside the pane. For clickable controls,
  see how the counter pairs `render_into` with `handle_event`.
- Call `workspace::set_title("README.md")?` when the selected file changes.
  Pass an empty string to clear the caption.
- For a native image, call `ratspace_component::protocol::draw_image` on each
  render. Reuse the pixel `Arc` while the image stays the same. Skip the call
  to clear it. See the [image format](wire-protocol.md#display-protocol).

## Connect panes and share data

A port is a named input or output. Both ends must agree on its name, kind and data type.

| Kind | What the receiver gets | Example |
| --- | --- | --- |
| State | The current value on connect, then changes | Explorer's selected file |
| Signal | Each action after connecting | Watcher reports a save |
| Stream | New chunks as they arrive | Runner's command output |

### Send and receive updates

In the [tutorial](build-a-component.md#2-listen-for-a-file), `FILE.read(message)` returns `Ok(Some(path))` for a matching
selection, `Ok(None)` for another port and an error for malformed data.
An empty string means Explorer has cleared the selection.

To publish a path, declare `Ports::new().output(FILE)` and call `FILE.send(&path)?`.
The [meter example](../../crates/ratspace-component/examples/meter.rs) shows
all three kinds, including how to clear data when a pane disconnects.

The JSON examples use `ratspace_component::serde_json::Value`.

| What you want to receive | Input declaration |
| --- | --- |
| Explorer or Diff selection | `Port::<String>::state("file")` |
| Diff's patch excerpt | `Port::<String>::state("diff")` |
| Window Capture's local PNG path | `Port::<String>::state("screenshot")` |
| Prompt Builder's confirmed text | `Port::<String>::state("prompt")` |
| Watcher's batch of changed paths | `Port::<Value>::signal("changed")` |
| Runner's output | `Port::<String>::stream("stdout")` or `"stderr"` |
| Runner's exit code | `Port::<i64>::signal("exit")` |
| Spacebar reading | `Port::<Value>::state("spacebar")` |
| Spacebar display text | `Port::<String>::state("text")` |
| Spacebar change | `Port::<Value>::signal("changed")` |

A [Spacebar connection](components.md#connect-spacebar) has a source ID like
`spacebar:battery`. Both `spacebar` and `changed` carry the same object.
Only state arrives on connect. Check the source ID before treating a
`changed` signal as a Watcher file list.

```json
{"widget":"battery","text":"42%","value":{"percent":42,"status":"Discharging"}}
```

For your own data types, implement `Payload` on a Serde type. Give both
components the same versioned identifier, such as `const TYPE: &'static str = "build.result.v1";`.

<details>
<summary>Try all three port kinds with the meter</summary>

From the Ratspace repository, run the following in a Ratspace terminal.
The meter counts terminal output, publishes its total as state and accepts
a reset signal.

```sh
cargo build -p ratspace-component --example meter
ratspace component run ./target/debug/examples/meter
printf 'hello\n'
ratspace component signal "$RATSPACE_PANE" reset
```

To follow the total from another terminal, replace `pane-4` with the meter's ID.

```sh
ratspace component watch pane-4 total
```

</details>

### Multiple sources and streams

Use `message.source` to keep each pane's data separate. Remove its cached
values in `disconnected`. For a busy stream, send up to 64 samples per
`send_batch` call. Inspect the receipt's `dropped` count and watch
`message.sequence` for gaps per source and port.

To consume raw terminal output, declare `.input(TERMINAL_OUTPUT)`, then call
`TERMINAL_OUTPUT.read(message)` and `chunk.bytes()?`. Chunks may split a
UTF-8 character or contain escape sequences and private text.

For [program reports](api.md#program-status), use `PROGRAM_STATUS` and
`PROGRAM_USAGE` for the latest values. Use `PROGRAM_ATTENTION` and
`PROGRAM_COMPLETED` for new requests, errors and completions.

See [built-in inputs and outputs](components.md#how-panes-share-updates),
[CLI examples](api.md#component-ports) and the [port protocol](protocol.md#component-ports).

## Background work

Use `ratspace_component::run_with_events` when a slow operation could block
typing or drawing. A worker sends results through an `EventSender` and
the component updates its state on the UI thread. The queue holds 32 events.
A full queue makes the sender wait. Stop sending when `send` returns `false`.

<details>
<summary>Example that counts changed files in a linked Git project</summary>

This complete component reads Git status once at startup. Launch it with
`ratspace component run .` from a project terminal. It needs a native pane.

```rust
use ratspace_component::{prelude::*, run_with_events};

struct Summary(String);

impl Component for Summary {
    fn render(&mut self, buffer: &mut Buffer) {
        Paragraph::new(self.0.as_str()).render(buffer.area, buffer);
    }
}

fn summary() -> std::io::Result<String> {
    let Some(input) = workspace::inputs()?.into_iter().next() else {
        return Ok("Connect a project terminal".into());
    };
    let status = input.git().status()?;
    let count = status.changes.len();
    let suffix = if status.truncated { "+" } else { "" };
    Ok(format!("{count}{suffix} changed files"))
}

fn main() -> std::io::Result<()> {
    run_with_events(
        |events| {
            std::thread::spawn(move || {
                let text = summary().unwrap_or_else(|e| e.to_string());
                events.send(text);
            });
            Summary("Reading Git status...".into())
        },
        |panel, text| {
            panel.0 = text;
            true
        },
    )
}
```

For continuous updates, connect [Watcher](components.md#watcher) and request
a fresh count when its `changed` signal arrives.

</details>

## Read local and remote inputs

`workspace::inputs()?` returns linked panes in connection order. Each input
includes its ID, title, working directory when available and current port
values in `state`. `input.remote` identifies an [imported pane](remotes.md#import-into-your-current-desktop).

Use the input's methods for file and Git operations. Ratspace resolves them
in the pane's directory on the machine that owns it. A remote path can point
to an unrelated file on your machine.

| Call | Where to find the result |
| --- | --- |
| `input.read_dir(".")?` | `entries` with each name and kind |
| `input.read_file("Cargo.toml")?` | `bytes` |
| `input.git().status()?` | `changes` with repository-relative paths and Git status codes |
| `input.git().diff()?` | Unstaged patch in `stdout`, diagnostics in `stderr` |

Remote reads are off by default. Enable only what you need in the source
machine's [configuration](configuration.md), then run `ratspace reload`.

```toml
[components]
remote_reads = ["git-status", "git-diff", "read-file", "read-dir"]
```

Use relative paths without symlinks or `..`. Listings, files and Git status
results are capped at 512 KiB. Check `truncated` before using them.
For larger files, `input.read_file_stream(path, callback)` delivers up to
8 MiB in chunks and returns `true` if there's more.

Ratspace runs up to three reads at once per host. Extra requests wait up to
eight seconds in the queue. If two components request the same file, listing
or Git status at the same time in one session, they share the read.

### Pane or workspace scope

A pane-scoped component closes when its last connected source closes.
Use `ratspace component run . --scope workspace` to keep it open.

- `Scope::current().snapshot()?` returns a view of the linked panes or the
  whole workspace, depending on scope.
- `Scope::Workspace.activate()?` and `Scope::Pane.activate()?` change the
  component's lifetime. Keep the chosen scope in your own state.
- Port messages and input operations still require a live connection in either scope.

## Run an approved command

To let a component call `input.exec("cargo", ["test"])?`, add this rule
on the machine running the tests. Use the path from `command -v cargo`,
then run `ratspace reload`.

```toml
[[components.commands]]
name = "cargo"
executable = "/usr/bin/cargo"
args = ["test"]
```

Commands are off by default. The name and arguments must match exactly,
even locally. Only approve commands you trust connected viewers to run
as your user. For example, `cargo test` can execute project code.

For short commands, `input.exec` collects both output streams. A nonzero
exit is a command result. Check `result.status.success()` and use
`result.stderr` for diagnostics. A lost connection or a denied command
returns an error.

<details>
<summary>Stream test output into a local log</summary>

Call this function from a worker. Returning an error from the callback
cancels the command. Blocks contain bytes and may split a UTF-8 character.

```rust
use ratspace_component::workspace::{Chunk, Exit, Input};
use std::io::Write;

fn log_tests(input: &Input) -> std::io::Result<Exit> {
    let mut log = std::fs::File::create("test.log")?;
    input.exec_stream("cargo", ["test"], |block| match block {
        Chunk::Stdout(bytes) => log.write_all(bytes),
        Chunk::Stderr(bytes) => std::io::stderr().write_all(bytes),
    })
}
```

</details>

Use `input.git().diff_stream(callback)` for large patches. Each host runs
up to two commands at once, with a 60-second timeout per command. Ratspace
delivers up to 8 MiB of stdout and 1 MiB of stderr. Check `stdout_truncated`
and `stderr_truncated` on the returned `Exit` or on `result.status` for buffered
output. See [limits and output formats](protocol.md#source-queries).

## Run a component on the source machine

If your component needs direct access to a remote project, install its binary
there. Register it in that machine's config and run `ratspace reload`.

```toml
[components.registered.git-panel]
executable = "/home/me/.local/bin/git-panel"
placement = "source"
```

From your desktop, use the imported pane's local ID.

```sh
ratspace component run @git-panel --pane pane-2
```

Trusted viewers can launch this binary with your permissions. To include it
in your picker, register the same name locally with `placement = "source"`.

## Snapshot settings

To remember a preference in a [snapshot](snapshots.md), implement both
methods on your component. For example, a panel with a `compact: bool`
field can save its current layout.

```rust,ignore
fn snapshot_config(&self) -> ratspace_component::serde_json::Value {
    ratspace_component::serde_json::json!({ "compact": self.compact })
}

fn restore_config(&mut self, config: &ratspace_component::serde_json::Value) {
    self.compact = config["compact"].as_bool().unwrap_or(false);
}
```

Settings travel with the next redraw. Keep them under 16 KiB of JSON.
Return `Value::Null` to clear them. Ratspace restores settings before the first
resize. Leave out secrets and live pane IDs. Validate imported values and
ask before running commands.

## Add a shortcut

Run `ratspace component run . --json` and copy the executable path from
`component`. Add this entry to the `keys` array under `[bindings.multiplexer]`
in [your config](configuration.md#shortcuts). If the array doesn't exist,
copy the [default bindings](../../crates/ratspace/config/ratspace.toml) first
so you keep the other shortcuts.

```toml
{ key = "u", action = "ToggleComponent", component = "/absolute/path/to/my-panel" },
```

Run `ratspace reload`. With the default leader, press <kbd>Super</kbd>+<kbd>U</kbd>
to toggle the panel. Add `popup = true` to open it as a floating pane.

## Give an agent a task

Try this prompt in a Ratspace terminal with your coding agent.

> Create a component with `ratspace component new git-summary`. Show the
> number of changed files in the connected terminal's Git project. Use
> `input.git().status()` on a worker. Launch it with
> `ratspace component run git-summary --json`, then check the returned pane
> ID with `ratspace component inspect ID`.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| The panel doesn't update | Use `ratspace component inputs ID` to check the source. Compare both panes with `ratspace component ports ID --json`. |
| The CLI timed out waiting for a frame | Check `ratspace pane list` before retrying. The CLI waits five seconds for the first frame. Move slow startup work to a worker. |
| The panel disappears after logging | Use `eprintln!` for diagnostics. Ratspace owns stdin and stdout for the [display protocol](wire-protocol.md#display-protocol). |
| A remote operation is denied | Check the config on the machine that owns the pane and run `ratspace reload` there. |
