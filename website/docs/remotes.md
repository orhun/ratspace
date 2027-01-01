# Remotes

<nav class="remote-tree" aria-label="Choose a remote workflow">
  <strong>Are you running Ratspace on this device?</strong>
  <ul>
    <li>
      <small>Yes</small>
      <strong>Do you want to keep your local panes visible?</strong>
      <ul>
        <li><small>Yes</small> <a href="#import-into-your-current-desktop">Import panes</a></li>
        <li><small>No</small> <a href="#open-the-full-remote-desktop">Full desktop</a></li>
      </ul>
    </li>
    <li><small>No</small> <a href="#from-an-ssh-terminal">Use an SSH terminal</a></li>
  </ul>
</nav>

## From Ratspace

Run `ratspace open work --headless` on the server to start a session named `work`. Skip this step if a session is already running.

On your computer, press <kbd>Super</kbd>+<kbd>U</kbd> to open [Remotes](components.md#remotes).

- **This machine** lists your other running sessions.
- **SSH** works without pairing if you can log in without a prompt. Press <kbd>n</kbd> to add `user@server` or <kbd>S</kbd> to show SSH aliases.
- **P2P** works without SSH. [Pair your devices](#pair-devices) once.

Press <kbd>Enter</kbd> on a machine to list sessions. Press <kbd>r</kbd> to refresh.

<details>
<summary>Install Ratspace over SSH or forget a host</summary>

If the server needs Ratspace, press <kbd>y</kbd> to copy your local build to `~/.local/bin/ratspace` on a compatible Linux server. Press <kbd>Esc</kbd> to cancel.

<kbd>Delete</kbd> forgets a saved host. Your SSH config and live panes stay intact.

</details>

## Pair devices

For P2P, [install Ratspace](./#install-ratspace) on both machines.

- **With SSH access**, select the unpaired host in [Remotes](components.md#remotes), press <kbd>Shift</kbd>+<kbd>P</kbd> and confirm with <kbd>y</kbd>.
- **Without SSH**, press <kbd>p</kbd> in Remotes, then <kbd>y</kbd> to copy the invitation. On the other machine, press <kbd>+</kbd> in Remotes and paste the code or the full `ratspace join` command.

From a shell, run `ratspace pair` on the server and run the printed `ratspace join` command on your laptop.

To access the server without granting it access to your laptop, use `ratspace join --one-way INVITATION` on your laptop. Revoke an existing pairing before changing direction.

> By default, both devices can see each other's screen and run commands. Keep the single-use invitation private. It expires in five minutes.

<div data-remote-demo="pair"></div>

Run `ratspace remotes` to see paired devices and SSH hosts. **Paired** means this computer trusts the device, even when it's offline. If a name matches both, Ratspace uses P2P.

Use `ratspace devices` for full device IDs and `ratspace devices --revoke laptop` to revoke access.

### Launch an app

In Remotes, choose a session, press <kbd>o</kbd>, type `firefox` and press Enter. The browser runs on the server and opens alongside your local panes. To return to a running app, expand its tab and press Enter on the pane.

<span id="use-components-with-remote-panes"></span>

### Import into your current desktop

[Open Remotes](#from-ratspace), expand a machine and press <kbd>i</kbd> on a session, tab or pane. Press <kbd>w</kbd> anywhere inside a session to import it all.

To start a shell from **Remotes**, select a session, tab or pane and press <kbd>Shift</kbd>+<kbd>N</kbd> or click **New pane**.

<div data-remote-demo="import"></div>

You can import from several sessions at once. Focus an imported pane to open another shell on the same machine and in the same session.

| Shortcut | Where the new shell starts |
| --- | --- |
| <kbd>Super</kbd>+<kbd>Ctrl</kbd>+<kbd>N</kbd> | The focused pane's remote directory |
| <kbd>Super</kbd>+<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> | Your home directory on that remote |
| <kbd>Super</kbd>+<kbd>N</kbd> | Your local machine |

Remotes and `ratspace workspace imports` show the round-trip time in milliseconds for active SSH and P2P connections.

Press <kbd>Super</kbd>+<kbd>Q</kbd> to remove a pane locally (<kbd>R</kbd>) or close it on the server (<kbd>C</kbd>).

[Import or open panes from the CLI](api.md#import-panes).

<details>
<summary>Focus, resize or reconnect a pane</summary>

- Press <kbd>Enter</kbd> on a ✓ pane to focus it.
- Terminals and components follow your pane size. A local display on the server takes priority.
- After sleep, remote panes dim while Ratspace reconnects. To retry now, focus a pane and press <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>R</kbd>. This reconnects all panes from that session.
- If the server restarted, press <kbd>r</kbd> on the session in Remotes or run `ratspace retry server:work` locally. Press <kbd>d</kbd> in Remotes to disconnect.

</details>

### Open the full remote desktop

[Open Remotes](#from-ratspace) and press <kbd>a</kbd> on a session to see its tabs, panes and apps. To open the session `work` on `server` from the command line, run this locally.

```sh
ratspace attach server:work
```

<div data-remote-demo="attach"></div>

New terminals open on the server. <kbd>Super</kbd>+<kbd>Q</kbd> closes the remote pane directly. Press <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> to return to your previous session and leave remote programs running.

## From an SSH terminal

Only the server needs Ratspace. SSH in, then attach. Skip the `open` command if the [session](sessions.md) already exists.

```sh
ssh server
ratspace open work --headless
ratspace attach work
```

<div data-remote-demo="ssh"></div>

The terminal viewer uses <kbd>Alt</kbd> as its leader. To change it, set `tui_leader` under `[keyboard]` in [ratspace.toml](configuration.md) to `"alt"`, `"ctrl"` or `"super"`.

Use <kbd>Alt</kbd>+<kbd>Space</kbd> to arrange panes and <kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> to detach. Your programs keep running.

To keep the terminal viewer running through a network outage, run `ratspace attach --tui server:work` **locally**. It reconnects to the same session and discards input while offline. If you ran the viewer inside SSH and lost that shell, SSH in and attach again.

<details>
<summary>Terminal controls and graphics</summary>

| Hold <kbd>Alt</kbd> and press | Action |
| --- | --- |
| <kbd>?</kbd> | Show key bindings. Press <kbd>Esc</kbd> to close. |
| <kbd>N</kbd> or <kbd>Enter</kbd> | Open a terminal. In an empty session, <kbd>Enter</kbd> alone works too. |
| <kbd>T</kbd> / <kbd>C</kbd> | Open a tab or pick a component |
| <kbd>H</kbd> / <kbd>L</kbd> | Focus a pane |
| <kbd>1</kbd> to <kbd>9</kbd>, <kbd>0</kbd> | Switch to tabs 1 through 10 |
| <kbd>M</kbd> / <kbd>R</kbd> | Move or resize with arrows. Press <kbd>Enter</kbd> to finish |
| Arrow keys | Pan in Space |
| <kbd>=</kbd> / <kbd>-</kbd> / <kbd>Home</kbd> | Zoom in, out or reset |

Force terminal mode with `ratspace attach --tui work`.

Graphical apps use colored blocks and accept clicks and typing. For a sharper focused app on terminals with Kitty Unicode placeholders, try `RATSPACE_TUI_GRAPHICS=kitty ratspace attach --tui work`.

</details>

## Sharing

### Move files between machines

Drag a file between [Explorer](components.md#explorer) panes to copy it to `Downloads/Ratspace` on the receiving machine. Drop it on a terminal to paste the saved path too. Existing files are kept. The limit is 256 MiB per file.

File dragging is on by default. To turn it off, open [Remotes](components.md#remotes) on the source machine, press <kbd>Shift</kbd>+<kbd>F</kbd> and confirm with <kbd>Enter</kbd>.

[CLI downloads](api.md#transfer-files) and component reads by path require `"read-file"` in [`components.remote_reads`](component-sdk.md#read-local-and-remote-inputs) on the source machine. Run `ratspace reload` there after editing the config.

### Paste a screenshot

Copy an image and press <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>V</kbd> in a remote terminal. Ratspace saves it on the remote host and pastes the path. This works with any program that accepts a file path.

Images up to 16 MiB work without clipboard sharing. For PNGs copied **outside** a nested Ratspace window, install `wl-paste` on Wayland or `xclip` on X11.

<span id="share-text-or-a-port"></span>

### Share clipboard text

Select the imported session in Remotes.

Sharing is off by default. Run `ratspace -s work workspace clipboard on` on the server and press <kbd>c</kbd> in Remotes on your laptop. Press <kbd>c</kbd> again to stop.

<kbd>Super</kbd>+<kbd>Y</kbd> opens [Clipboard](components.md#clipboard) on your machine for imported panes, or on the host when you attach to its whole desktop. Sharing sends new text copies up to 128 KiB, including entries you copy again with <kbd>Enter</kbd>. It never syncs the history database.

### Forward a port

Open a remote dev server in your local browser.

1. For P2P, run `ratspace allow-port laptop 3000` on the server. SSH uses its forwarding policy.
2. On your laptop, select the session in Remotes, press <kbd>f</kbd> and enter `8080:3000` (local port first).
3. Open `http://127.0.0.1:8080`.

<div data-remote-demo="port"></div>

To stop, press <kbd>s</kbd> and enter `8080`. Revoke P2P access with `ratspace allow-port laptop 3000 --remove` on the server.

See [Session architecture](session-architecture.md) for implementation details.
