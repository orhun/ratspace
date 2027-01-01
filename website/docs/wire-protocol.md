# Wire protocol

The [component SDK](component-sdk.md) sends rendered cells to a pane. A session host sends desktop updates to a viewer. Each connection uses its own binary format. For commands and workspace events, use the [JSON-RPC API](protocol.md).

## Display protocol

The [component SDK](component-sdk.md) reads newline-delimited JSON input and
tick requests on stdin. Components that register inputs also receive batches
of port messages and disconnection notices. It writes binary frames to stdout in order, resetting
on resize and sending only changed cells, images or settings. Identical frames produce no output.

Version 2 uses a little-endian 32-bit length followed by up to 8 MiB of
payload. A frame starts with the grid width and height (two `u16` values) and a flags byte.
Bit 0 resets the cells. Bit 1 replaces the image and bit 2 clears it. Otherwise the previous image stays in place.

When `RATSPACE_COMPONENT_SNAPSHOTS=1`, bit 3 indicates a settings change. A `u16` byte count and up to 16 KiB of UTF-8 JSON follow the flags, before any image. JSON `null` clears the settings. On restore the host sends `{"Restore":{...}}` before the first resize if settings were saved.

A replacement contains the cell rectangle (`x`, `y`, `width`, `height`) and pixel dimensions (all `u16`), then at most 6 MiB of premultiplied RGBA pixels.
Runs of cells with the same style follow. The grid holds up to 262,144 cells. See the
[codec](../../crates/ratspace-component/src/protocol.rs) for the wire format.

## Session stream

See [Session architecture](session-architecture.md) for how the host schedules updates and how viewers reconnect.

Send `session.stream` on the private socket to upgrade directly to binary frames. Use `ratspace-client` for the handshake, subscriptions and grid updates. This protocol is experimental.

1. The host writes `RSPC`, a little-endian 16-bit version (1) and 32-bit capability flags. The client replies with the shared capabilities. Both ends require cell updates.
2. Each packet starts with a kind (1 byte), pane ID (8 bytes), wire length and decoded length (4 bytes each). Integers are little-endian. Different lengths indicate an LZ4 block. Channel zero carries session control.
3. Read the workspace description, then subscribe to visible pane IDs and set an image size limit. Apply each binary grid update before acknowledging its pane. The host keeps one update in flight per pane and coalesces changes while waiting.
4. After reconnecting, check the session generation before reusing pane IDs. Discard old grids and subscribe again. Never replay pending input.

With `SPAWN`, `COMPONENTS` and `INPUT`, a viewer can request a new shell. A pane target inherits its working directory. With `SPAWN_HOME`, the viewer can set `home` to start in the host user's home directory instead. With `SPAWN_EXPLORER`, the host resolves the directory selected in Explorer. With `SPAWN_PROGRAM`, the viewer can also send a program and its arguments. The host publishes the workspace update before replying with the new pane ID.

With `SOURCE_READS`, `COMPONENTS` and `INPUT`, the owner checks [read permissions](component-sdk.md#read-local-and-remote-inputs) for each request. A `Source` packet targets a pane and carries a JSON token and query. The `SourceReply` channel is the request token. Its first byte indicates success (0), truncation (1) or error (2). The remaining bytes contain file contents, NUL-delimited Git porcelain v1 records or a UTF-8 error.

`SOURCE_STREAMS` adds directories and streaming queries. Each stream sends stdout
or file bytes (3) and stderr (4) in blocks up to 32 KiB. It ends with an error (2)
or JSON (5) with `code`, `stdout_truncated` and `stderr_truncated`. A signal sets
`code` to null. The host can send eight blocks before waiting for credit. Send
an empty `SourceCredit` on the same token per consumed block or one byte (1) to cancel.

With the optional `TERMINAL` capability, the host sends changed web link targets alongside cell updates. A viewer can request a plain text copy of a subscribed terminal's history for local review. Match replies to the request token and discard pending requests on disconnect.

With `PICTURE_PATCHES`, the host can send changed rows of an app image. Apply packets in stream order with [the client decoder](../../crates/ratspace-client/src/lib.rs). Keep the last complete picture as a baseline for that pane. A change of pane or image dimensions requires a fresh picture. Peers without this capability receive full images.

The local graphical viewer keeps its separate shared-memory and DMA-BUF path.
