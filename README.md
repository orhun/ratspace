# ratspace

What if your terminal managed more than just text? What if your whole desktop was just a terminal?

![](assets/ratspace.png)

I'm building this live!

- https://www.youtube.com/@orhundev
- https://www.twitch.tv/orhundev

## Design

> TTY → Ratspace  
> ├─ multiplexer → PTY-backed shell panes  
> └─ Wayland compositor → GUI windows in the active pane

> TTY login
> │
> Ratspace session: compositor + pane layout  
>  ├─ each shell pane ──> PTY ──> VT screen ──> terminal renderer  
>  └─ Wayland window ───> positioned and sized to its pane

![](assets/design.png)

## Terminal Renderer

The `ratatui-smithay` workspace crate rasterizes Ratatui cells into a damage-tracked Smithay buffer. It uses Parley for shaping and Swash glyph rasterization, then caches glyph masks and repaints changed cells.

## Multiplexer

Still cooking this part!
