# Changelog

### ratspace v0.6.0 🐀🌌

Watch [Ratspace in Action](https://www.youtube.com/watch?v=2uRFdvZN07o) to see how to send a voice prompt and a screenshot to a remote coding agent, automate tasks with Spacebar and customize your desktop.

- **[Spacebar](https://ratspace.io/docs/configuration.html#status-bar)**: The new default status bar shows running tasks, component summaries and system stats. Hold `Super` and click a pane on the live minimap to focus it, or press `Super+I` to jump to a running task.
- **[Spacelock](https://ratspace.io/docs/configuration.html#screen-lock)**: Lock with `Super+Shift+L` or after five minutes of inactivity. The animated ASCII logo has eight transitions, 34 backgrounds and 17 lettering effects. Spacelock and Spacebar also run standalone.
- **[Voice](https://ratspace.io/docs/components.html#voice)**: Dictate into a local or remote pane with `Super+V`. See words appear as you speak, edit the transcript in `$EDITOR` or publish it automatically. Whisper and Vosk run locally.
- **[Clipboard](https://ratspace.io/docs/components.html#clipboard)**: Search clipboard history with `Super+Y`. [Screenshots](https://ratspace.io/docs/key-bindings.html#screenshots) now save and copy in one step. Open the [Emoji Picker](https://ratspace.io/docs/components.html#emoji-picker) with `Super+.` for emoji, kaomoji, Unicode and Nerd Font icons.
- **[Interactive configuration](https://ratspace.io/docs/configuration.html)**: Run `ratspace config` to preview 40 new themes, pick colors and record shortcuts. `Ctrl+S` backs up your config, saves changes and reloads settings.
- **[Session upgrades](https://ratspace.io/docs/sessions.html#upgrade-a-running-session)**: `ratspace session upgrade work` keeps shells and terminal jobs running, reopens built-in components and reconnects imported panes. Relaunch graphical apps afterward. Sessions running 0.5.0 need a one-time restart.
- **[Remotes](https://ratspace.io/docs/remotes.html#pair-devices)**: Pair over SSH or press `y` in Remotes to copy a one-time invitation without adding it to Ratspace history or sharing it with remote sessions. Check latency in Remotes and retry a connection with `Super+Shift+R`. The [terminal viewer](https://ratspace.io/docs/remotes.html#from-an-ssh-terminal) reconnects automatically.
- **[Remote file transfers](https://ratspace.io/docs/remotes.html#move-files-between-machines)**: Drag files between machines with Explorer or [transfer them from the CLI](https://ratspace.io/docs/api.html#transfer-files). [Paste a screenshot](https://ratspace.io/docs/remotes.html#paste-a-screenshot) into a remote terminal to upload it and insert its path.
- **[Remote panes](https://ratspace.io/docs/remotes.html#import-into-your-current-desktop)**: `Super+Ctrl+N` opens a shell in the focused remote pane's directory. In [Explorer](https://ratspace.io/docs/components.html#explorer), press `t` to open a terminal in the selected folder locally or remotely.
- **[Components](https://ratspace.io/docs/components.html#open-a-component)**: Open standalone or connected components as panes or popups. Drop a connection onto empty Space to open the picker. Collapse supported components to live summaries or capture them with [Window Capture](https://ratspace.io/docs/components.html#window-capture).
- **[Runner](https://ratspace.io/docs/components.html#runner)**: Click live inputs to insert variables into multiline commands. Chain commands on success or trigger them from file changes, matching notifications or [Spacebar widgets](https://ratspace.io/docs/components.html#connect-spacebar).
- **[Costs](https://ratspace.io/docs/components.html#costs)**: See session names and compact token counts. Forked Codex sessions exclude inherited usage and long-context pricing now applies per request.
- **[Remote desktops](https://ratspace.io/docs/remotes.html#open-the-full-remote-desktop)**: When attached, you now open and close panes directly on the remote machine. Remote terminals and components resize with their panes. Detach to return to your previous session.
- **[Space](https://ratspace.io/docs/key-bindings.html#space)**: Set a separate [wallpaper](https://ratspace.io/docs/configuration.html#wallpaper) for Space. Shift-drag to select panes and move them together. Panes snap into alignment. `Super+O` arranges workflows. Fit a connected group with `Super+Shift+F` or [connect panes](https://ratspace.io/docs/components.html#connect-panes) with `Super+Shift+C`.
- **[Activity indicators](https://ratspace.io/docs/configuration.html#animations)**: A light circles working panes, terminal titles show recent output as a graph and tiny rats follow data along connections.
- **[Desktop controls](https://ratspace.io/docs/key-bindings.html#system-and-sessions)**: Use hardware keys for audio and brightness. Open Wi-Fi, Bluetooth and volume tools in popups. `Super+Shift+S` locks and suspends the local machine.
- **[X11 applications](https://ratspace.io/docs/#x11-applications)**: Run X11 apps alongside Wayland apps with `xwayland-satellite`. [Autostart](https://ratspace.io/docs/configuration.html#autostart) launches your programs once per session.
- **[Notifications](https://ratspace.io/docs/notifications.html)**: Filter messages by source or type, mute alerts or [hear them read aloud](https://ratspace.io/docs/notifications.html#sound). Remote task completions and attention requests appear locally.
- **[Touchscreen and input](https://ratspace.io/docs/configuration.html#input)**: Tap to focus, swipe to scroll and pinch to zoom in Space. Enable hover focus or flat mouse acceleration. Terminals now support dead keys.
- **[Snapshots](https://ratspace.io/docs/snapshots.html#manage-snapshots)**: Close a group without deleting its workflow. Restoring it reconnects remote panes that are still running.
- **[Component SDK](https://ratspace.io/docs/component-sdk.html#read-local-and-remote-inputs)**: Read files and Git diffs from the connected pane's machine, [stream approved commands](https://ratspace.io/docs/component-sdk.html#run-an-approved-command) and [publish Spacebar summaries](https://ratspace.io/docs/component-sdk.html#show-a-spacebar-summary).
- **[Website](https://ratspace.io/)**: Switch between light and dark themes from the header. The docs remember your choice. [Try two components together](https://ratspace.io/docs/components.html#connection-demo) to see what they share.

**[Default shortcuts](https://ratspace.io/docs/key-bindings.html)**: Detach changed from `Super+D` to `Super+Shift+D`. `Super+0` opens tab 10 and `Super+Ctrl+1` through `Super+Ctrl+0` open tabs 11 to 20. Use `Super+Home` to reset the pane font size and `Super+Ctrl+Home` to reset the Space view.

**[Installation](https://ratspace.io/docs/#install-ratspace)**: The release binary requires PAM for screen locking. On headless servers, use `cargo install ratspace --no-default-features --features p2p` to skip PAM and TTY dependencies.

### ratspace v0.5.0 🐀🌌

Watch [Ratspace First Look](https://www.youtube.com/watch?v=bAwZyfR4qH8) for a hands-on tour of graphical apps, connected components and remote sessions.

- **[Remote desktops](https://ratspace.io/docs/remotes.html#open-the-full-remote-desktop)**: Connect to Ratspace sessions over SSH or encrypted P2P.
- **[Remotes component](https://ratspace.io/docs/components.html#remotes)**: Browse sessions in a live tree, install Ratspace over SSH or [pair devices](https://ratspace.io/docs/remotes.html#pair-devices) with a one-time invitation or QR code.
- **[Remote workflows](https://ratspace.io/docs/remotes.html#use-components-with-remote-panes)**: Inspect remote files, processes and agent costs. Receive notifications and answer approvals locally. Opt in to [clipboard sharing or port forwarding](https://ratspace.io/docs/remotes.html#share-text-or-a-port).
- **[Workspace imports](https://ratspace.io/docs/remotes.html#import-into-your-current-desktop)**: Mix panes, tabs or whole workspaces from multiple local and remote sessions.
- **[TUI frontend](https://ratspace.io/docs/remotes.html#from-an-ssh-terminal)**: Run `ratspace attach work` over SSH to use Space, components and graphical apps in a terminal.
- **[Session architecture](https://ratspace.io/docs/session-architecture.html)**: Multiple viewers can share one session. The [session protocol](https://ratspace.io/docs/protocol.html#session-stream) sends changed cells and scaled app images independently to each viewer.
- **[Pane controls](https://ratspace.io/docs/configuration.html#key-bindings)**: Use `Super+Z` for fullscreen or the fullscreen button in Wayland apps. In the multiplexer, focus panes with `Super+Arrow` and choose split directions with `SplitRight` and `SplitDown` bindings.
- **[Command shortcuts](https://ratspace.io/docs/configuration.html#run-a-command)**: Bind `Exec` to run a background command or `ExecPopup` to toggle a floating program.
- **[Terminal](https://ratspace.io/docs/configuration.html#key-bindings)**: Copy and paste now default to `Ctrl+Alt+C` and `Ctrl+Alt+V`. Shift+click opens highlighted links. Programs in the focused terminal can copy text via OSC 52, even over SSH.
- **[API and CLI](https://ratspace.io/docs/api.html#remote-workspaces)**: Script workspace imports and open a shell in an empty session with [`ratspace -s work spawn`](https://ratspace.io/docs/sessions.html#manage-sessions). CLI help groups commands by task. Lists now use tables.
- **Screen sharing**: Record or share your screen, current tab, a visible pane area or a custom region. TTY sessions use PipeWire and [xdg-desktop-portal-wlr](https://github.com/emersion/xdg-desktop-portal-wlr) 0.8 or newer.
- **[Installation](https://ratspace.io/docs/#install-ratspace)**: `cargo install ratspace` now includes TTY and P2P support by default. A Nix flake is available with `nix run github:orhun/ratspace`.

### ratspace v0.4.0 🐀🌌

- **[Snapshots](https://ratspace.io/docs/snapshots.html)**: Press `Super+S` in Space and draw around panes to save a workflow. Move the group together or use the [Snapshots component](https://ratspace.io/docs/components.html#snapshots) to open a fresh copy. [Share workflows as JSON](https://ratspace.io/docs/snapshots.html#share-a-workflow).
- **[New components](https://ratspace.io/docs/components.html)**: Run tests on save with [Watcher](https://ratspace.io/docs/components.html#watcher) and [Runner](https://ratspace.io/docs/components.html#runner), review changes in [Diff](https://ratspace.io/docs/components.html#diff) or send a screenshot from [Window Capture](https://ratspace.io/docs/components.html#window-capture) to [Prompt Builder](https://ratspace.io/docs/components.html#prompt-builder).
- **[Notifications](https://ratspace.io/docs/components.html#notifications)** replaces Activity. Review [desktop alerts](https://ratspace.io/docs/notifications.html), program reports and [approval requests](https://ratspace.io/docs/api.html#ask-for-approval) in one inbox. Press `Super+A` to jump to a request and `Super+Shift+A` to return.
- **[Space](https://ratspace.io/docs/components.html#connect-panes)**: Cycle across tabs with `Super+H` and `Super+L`, rewire connections from either end and [paste component outputs](https://ratspace.io/docs/components.html#paste-into-a-terminal-or-app) directly into terminals and apps.
- **[Sticky panes](https://ratspace.io/docs/api.html#sticky-panes)**: Press `Super+P` to pin a pane across all tabs or choose specific tabs with the CLI and [window rules](https://ratspace.io/docs/api.html#group-apps-automatically).
- **[Terminal](https://ratspace.io/docs/configuration.html#key-bindings)**: New panes and tabs inherit the current directory. Use `Ctrl+Shift+Space` for Vi mode, `Super+E` to edit scrollback or Ctrl+click to open URLs and file references.
- **[Explorer](https://ratspace.io/docs/components.html#explorer)** replaces Preview and Artifacts with inline file previews, native images and sorting by modification time. [Processes](https://ratspace.io/docs/components.html#processes-and-ports) now shows listening ports.
- **[Desktop](https://ratspace.io/docs/configuration.html#wallpaper)**: Set a wallpaper and pane opacity. Wayland dialogs float over their parent without resizing it. Zooming in Space keeps app layouts stable.
- **[Sessions](https://ratspace.io/docs/sessions.html)**: Closing the window now stops the session by default. Press `Super+D` to detach or set `detach_on_close = true` under `[compositor]`. Every desktop gets a name. Rename or switch sessions from the [picker](https://ratspace.io/docs/sessions.html#switch-sessions).
- **[Shortcut changes](https://ratspace.io/docs/configuration.html#key-bindings)**: Unused tab numbers open an empty tab. `Super+Enter` opens a terminal. `Super+Shift+Enter` switches between an app and its shell. Use `Super+C` for all components, with recent picks first.
- **[Component SDK](https://ratspace.io/docs/component-sdk.html#connect-panes-and-share-data)**: Connect typed state, signals and streams. Render native images, [save component settings](https://ratspace.io/docs/component-sdk.html#snapshot-settings) and [publish or watch ports from the CLI](https://ratspace.io/docs/api.html#component-ports).
- **[Rendering](https://ratspace.io/docs/configuration.html#animations)**: GPU frame sharing, smaller redraws and fewer updates for hidden apps. Set `output.max_fps` to adjust the 60 FPS default. Check the rendering path with `ratspace workspace stats`.
- **[Comparison](https://ratspace.io/docs/comparison.html)**: See how Ratspace fits alongside terminal tools, coding workspaces and Wayland desktops.

### ratspace v0.3.0 🐀🌌

- **[Persistent sessions](https://ratspace.io/docs/sessions.html)**: Start with `ratspace open work`, detach with `Super+D` and reconnect with `ratspace attach work`. Terminals, apps and components keep running on the same machine.
- **[Session recovery](https://ratspace.io/docs/sessions.html#restore-after-a-restart)**: After a reboot, `ratspace open work` restores your layout, directories and component connections. Ratspace asks before resuming agents and saved commands.
- **[Session picker](https://ratspace.io/docs/sessions.html#switch-sessions)**: Switch desktops, reload settings or delete sessions from the CLI or the Sessions component.
- **[Headless mode](https://ratspace.io/docs/sessions.html#run-without-a-display)**: Run a desktop without a display using `ratspace open work --headless`. On a [Linux console](https://ratspace.io/docs/#run-ratspace), `ratspace` now detects TTY mode automatically.
- **[Shortcuts](https://ratspace.io/docs/configuration.html#key-bindings)**: Super is the new default leader. Existing settings take precedence. Move a pane with `Super+Shift` and a tab number or [group apps automatically](https://ratspace.io/docs/api.html#group-windows-by-tab).
- **[Live config reload](https://ratspace.io/docs/configuration.html)**: Tune [animation timings](https://ratspace.io/docs/configuration.html#animations) and two-finger scrolling, then run `ratspace reload` without restarting your apps.
- **Wayland apps**: Child dialogs open in linked panes. Firefox extension popups stay inside the browser. Electron apps can detect the Wayland session.
- **[Components](https://ratspace.io/docs/components.html#open-a-component)**: Search with `/`, navigate with `hjkl` and see data travel along [connections](https://ratspace.io/docs/components.html#connect-panes). Built-ins launch from any directory.
- **Desktop**: The splash screen now accepts `Enter` and `q`. Terminal text and stars render faster. Apps with enhanced keyboard input can distinguish `Shift+Enter` from `Ctrl+Enter`.
- **[Website](https://ratspace.io/)**: Watch Ratspace launch from a TTY and try a [coding agent workflow](https://ratspace.io/#components) with connected components.
- **[Building from source](https://ratspace.io/docs/#install-ratspace)**: Ratspace now requires Rust 1.101 or newer.

### ratspace v0.2.0 🐀🌌

- **[Native components](https://ratspace.io/docs/components.html)**: Explorer, Preview, Activity, Costs, Processes, Ports, Artifacts and Worktrees.
- **[Connected workflows](https://ratspace.io/docs/components.html#connect-panes)**: Drag connections between panes and components to share live data.
- **[Component SDK](https://ratspace.io/docs/component-sdk.html)**: Build your own desktop components with [Ratatui](https://ratatui.rs/) and [ratcn](https://ratcn.com/).
- **[Workspace API and CLI](https://ratspace.io/docs/api.html)**: Control your desktop programmatically, run commands, capture output and subscribe to events.
- **[Program status](https://ratspace.io/docs/api.html#program-status)**: Report progress, errors and attention requests directly from programs.
- **[Desktop improvements](https://ratspace.io/docs/configuration.html)**: Clipboard support, independent pane font sizes, keyboard move mode and XDG configuration.
- **[New website and documentation](https://ratspace.io/)**: Interactive demos and a visual tour of the architecture.
