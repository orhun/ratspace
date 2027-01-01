# Session architecture

Run `ratspace open work --headless` on a server. The [session host](../../crates/ratspace/src/session/launch.rs) runs the Wayland compositor and owns the terminals, app surfaces, components and layout. Detaching a viewer leaves that process running.

![One host serves a local display through shared buffers and terminal viewers or imported panes through a session stream. Input travels back to the host.](session-architecture.svg)

## Two ways to see the same session

The **local display** uses a [private Unix socket](../../crates/ratspace/src/session/wire/mod.rs) to receive file descriptors for DMA-BUF or shared-memory frames. When no streaming viewers are connected, the host skips sampling panes for the network.

**Streaming viewers** use [ratspace-client](../../crates/ratspace-client/src/lib.rs). Each viewer subscribes to the panes it can see and sends input to the host by pane ID.

| What you run | Where the viewer runs |
| --- | --- |
| `ssh server`, then `ratspace attach work` | [ratspace-tui](../../crates/ratspace-tui/src/lib.rs) runs on the server. SSH carries the terminal display and keystrokes. |
| `ratspace attach server:work` from a graphical desktop | A local Ratspace session displays the remote desktop. |
| `ratspace workspace import server:work --tab 1` | Your current desktop adds a live tab alongside your local tabs. |

## What crosses the connection?

[ratspace-protocol](../../crates/ratspace-protocol/src/lib.rs) defines the [handshake and packets](wire-protocol.md#session-stream). After negotiating capabilities, the host sends the workspace layout. The viewer replies with visible pane IDs and an image size limit.

- **Terminals and components** send an initial grid, then changed cells. Components can also send images.
- **Graphical apps** send scaled captures when their surfaces change. A pending capture leaves the encoder free to process terminal updates.
- **Status and approvals** travel with workspace metadata, so a hidden pane can still ask for attention.

The [compositor](../../crates/ratspace/src/compositor/state/api/stream.rs) samples panes. A [worker](../../crates/ratspace/src/api/server/stream.rs) encodes, compresses and writes updates. The Wayland event loop never waits for a network write.

### Building a viewer

For a standalone client, disable the default features on [ratspace-client](../../crates/ratspace-client). Enable `p2p` for invitation parsing and encrypted connections. The host owns the running desktop. Your client owns device key storage, rendering and input. Decode updates in order and subscribe only to visible panes.

## When a viewer falls behind

Ratspace adapts [Herdr Core's flow control](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/crates/herdr-core/src/wire.rs#L175-L181) to pane updates. Each viewer has a [bounded byte budget](../../crates/ratspace-protocol/src/flow.rs) and **one outstanding grid update per pane**.

| Event | What the host does |
| --- | --- |
| A build prints its first line | Sends the logs pane's grid and waits for its acknowledgement. |
| The build prints 500 more lines | Keeps updating the terminal. The editor pane can still send changes within the remaining budget. |
| The viewer acknowledges the grid | Samples the latest screen and sends the difference. Intermediate screens never pile up. |

Apply each update to your local grid before calling `sender.ack(pane_id)`. Acknowledging a pane frees its share of the budget. Other viewers have separate budgets. Slow acknowledgements reduce the size and frequency of app images for that viewer. Sustained fast replies restore quality.

## SSH and P2P

Both transports expose the session stream through a restricted bridge. The local JSON-RPC socket stays private. A viewer can still type commands into a shell, so [pair only trusted devices](remotes.md#pair-devices).

- [SSH](../../crates/ratspace-client/src/ssh.rs) runs the bridge through OpenSSH using your existing aliases, keys and host verification.
- [P2P](../../crates/ratspace/src/p2p/channels.rs) uses a bidirectional stream for the handshake and input. Three more streams carry terminal and control updates, component frames and graphical frames, in that priority order.

## Imports and reconnects

The [importer](../../crates/ratspace/src/compositor/state/api/imports.rs) maps remote pane IDs to local IDs. Importing another pane from the same session reuses the connection. A pane follows its ID, while a tab follows its membership. Each host exports only its own panes, so two desktops can import from each other without creating a loop.

[Pane tools](../../crates/ratspace/src/compositor/state/api/remote_component.rs) run on the host that owns the files, processes or windows. The viewer requests a built-in by name and maps the resulting pane back to the local workspace. For local components, `Input.remote` identifies the owner. Treat paths from that input as remote paths.

The [notification feed](../../crates/ratspace/src/notifications/remote.rs) starts at connection time. Each viewer receives changes and action labels. The host checks the notification ID and revision before invoking an action. D-Bus action keys stay on the host.

After wake, Ratspace probes the current connection before replacing it. If the link drops, native imports dim and [retry](../../crates/ratspace/src/session/remote.rs) with increasing delays. The session **generation** identifies a particular run of `work`. If it matches, the viewer resubscribes and gets fresh frames. If it changed, run `ratspace retry server:work` to import the selection with fresh local pane IDs. Queued input, local connections, clipboard sharing and forwarded ports do not carry over to a replacement session.

[Terminal viewers](remotes.md#from-an-ssh-terminal) retry with delays from 1 to 30 seconds. They discard input during outages and stop if a different session takes the same name.

File copies use separate authenticated streams with 128 KiB chunks. They never queue file data ahead of keyboard events on the interactive stream.

## Measure network performance

The first benchmark measures packet round trips on loopback. The second pairs two local sessions and measures how long a keystroke takes to appear while transferring a 32 MiB file. The third simulates a 1 Mbit/s connection with 80 ms round trips, jitter and stalls.

```sh
cargo test -p ratspace-protocol --release --test network -- --ignored --nocapture
cargo test -p ratspace --test sessions p2p_transfer_benchmark -- --ignored --nocapture
cargo test -p ratspace --test sessions constrained_link_echo -- --ignored --nocapture
```
