# ratspace

What if your terminal managed more than just text? What if your whole desktop was just a terminal?

I'm building this live!

- https://www.youtube.com/@orhundev
- https://www.twitch.tv/orhundev

## Design

> TTY → Ratspace
                ├─ PTY-backed terminal panes
                └─ GUI pane ↔ nested compositor ↔ Firefox

> TTY login
>    │
> Ratspace session: shell + command lifecycle
>    ├─ text command ──> terminal renderer ──> display
>    └─ GUI command ───> Wayland runtime  ───> same display
>                                                  │
>                                       app exits ─┘

![](design.png)

## Terminal Renderer

The `ratatui-smithay` workspace crate rasterizes Ratatui cells into a damage-tracked Smithay buffer. It uses Parley for shaping and Swash glyph rasterization, then caches glyph masks and repaints changed cells.

## Bash and Zellij Integration

Add this to `~/.bashrc` to report the shell's PTY size and, inside Zellij, its pane bounds, visibility, and focus:

```bash
if [[ -n ${RATSPACE_BIN:-} ]] || command -v ratspace >/dev/null 2>&1; then
  eval "$("${RATSPACE_BIN:-ratspace}" init bash)"
fi
```

Run `ratspace reports` inside Ratspace to inspect the reports received by the compositor. Wayland windows launched from a reported shell are sized and positioned over that pane's content area. Windows belonging to panes in inactive tabs are hidden, and keyboard focus follows Zellij's focused pane.
