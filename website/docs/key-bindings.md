# Key bindings

Hold <kbd>Super</kbd> with the keys below unless the table shows the full shortcut. This modifier is called the **leader**. Change it in [Configuration](configuration.md#shortcuts). The [SSH terminal viewer](remotes.md#from-an-ssh-terminal) uses <kbd>Alt</kbd> by default.

## Panes and windows

| Key | Action |
| --- | --- |
| <kbd>N</kbd> or <kbd>Enter</kbd> | Open a terminal in the current directory. On the welcome screen, <kbd>Enter</kbd> alone works too. |
| <kbd>Shift</kbd> + <kbd>N</kbd> | Open a terminal in your home directory (`~`) |
| <kbd>Ctrl</kbd> + <kbd>N</kbd> | Open a shell in the [focused remote pane's directory](remotes.md#import-into-your-current-desktop) |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>N</kbd> | Open a shell in your home directory on that remote |
| <kbd>Q</kbd> or <kbd>Shift</kbd> + <kbd>Q</kbd> | Close the pane |
| <kbd>J</kbd> | Window Jump across all tabs. Press a letter or click a preview. Use arrows to change pages and <kbd>Esc</kbd> to cancel. |
| <kbd>H</kbd> / <kbd>L</kbd> | Previous or next pane. Zoom out to cycle across tabs. |
| <kbd>←</kbd> <kbd>→</kbd> <kbd>↑</kbd> <kbd>↓</kbd> | Focus the pane in that direction. When zoomed out, pan the canvas. |
| <kbd>M</kbd> / <kbd>R</kbd> | Move or resize with arrows. <kbd>Enter</kbd> finishes. |
| <kbd>&#92;</kbd> | Cycle through Split, Master stack, Grid and Scrolling |
| <kbd>F</kbd> | Float a pane or return it to the tiles |
| <kbd>Z</kbd> | Toggle fullscreen for the focused pane |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> | Switch between an app and its shell |
| <kbd>W</kbd> | Close the app |

## Tabs

| Key | Action |
| --- | --- |
| <kbd>[</kbd> / <kbd>]</kbd> | Previous or next tab |
| <kbd>P</kbd> | [Pin a pane](api.md#sticky-panes) to all tabs or unpin it |
| <kbd>T</kbd> | Open a tab in the current directory |
| <kbd>Shift</kbd> + <kbd>T</kbd> | Open a tab in your home directory (`~`) |
| <kbd>X</kbd> | Close the current tab |
| <kbd>1</kbd> to <kbd>9</kbd>, <kbd>0</kbd> | Switch to tabs 1 through 10 or create an empty tab |
| <kbd>Ctrl</kbd> + <kbd>1</kbd> to <kbd>9</kbd>, <kbd>0</kbd> | Switch to tabs 11 through 20 or create an empty tab |
| <kbd>Shift</kbd> + <kbd>1</kbd> to <kbd>9</kbd>, <kbd>0</kbd> | Move the pane to a tab (1 through 10) and follow it |

## Space

Each tab fills the screen while you work. Zoom out to see the groups together. Drag a pane clear of its group to give it a tab of its own. Drop it onto another group to tile it there.

Hold <kbd>Super</kbd> and drag with the right mouse button across a tile. A vertical stroke splits it side by side. A horizontal stroke stacks the panes. When zoomed out, the same gesture resizes a pane.

| Key | Action |
| --- | --- |
| <kbd>Space</kbd> | Zoom out or focus the selected tab |
| <kbd>Backspace</kbd> / <kbd>Shift</kbd> + <kbd>Backspace</kbd> | Go back or forward through recent panes |
| <kbd>Ctrl</kbd> + <kbd>=</kbd> / <kbd>Ctrl</kbd> + <kbd>-</kbd> | Zoom in or out in steps. At full size, an intact tab fills the screen. |
| <kbd>Ctrl</kbd> + <kbd>Home</kbd> | Reset the view to the focused pane |
| <kbd>Shift</kbd> + <kbd>C</kbd> | [Connect or disconnect panes](components.md#connect-panes) with the keyboard |
| <kbd>Shift</kbd> + <kbd>F</kbd> | Fit the connected workflow or restore the previous view |
| <kbd>O</kbd> | Arrange panes by tab and workflow, keeping their sizes and connections |
| <kbd>S</kbd> | [Draw a snapshot](snapshots.md) |
| <kbd>B</kbd> | [Bookmark the current view or fly to a saved place](snapshots.md#camera-bookmarks) |
| <kbd>G</kbd> | [Start or stop a tour](snapshots.md#tours) |

## Components and activity

| Key | Action |
| --- | --- |
| <kbd>U</kbd> | Open [Remotes](components.md#remotes) in a popup |
| <kbd>C</kbd> | Open the [component picker](components.md#open-a-component) |
| <kbd>V</kbd> | Start or stop [dictation](components.md#voice) |
| <kbd>Y</kbd> | Open the [clipboard history](components.md#clipboard) |
| <kbd>.</kbd> | Open the [emoji picker](components.md#emoji-picker) |
| <kbd>Shift</kbd> | Show the [status bar](configuration.md#status-bar) |
| <kbd>I</kbd> | Cycle through work in progress, starting with the task shown in Spacebar. <kbd>Shift</kbd> + <kbd>A</kbd> returns. |
| <kbd>A</kbd> / <kbd>Shift</kbd> + <kbd>A</kbd> | [Jump to an alert](api.md#program-status) or return |

## System and sessions

| Key | Action |
| --- | --- |
| <kbd>Shift</kbd> + <kbd>W</kbd> | Toggle the Wi-Fi popup ([impala](https://github.com/pythops/impala)) |
| <kbd>Shift</kbd> + <kbd>B</kbd> | Toggle the Bluetooth popup ([bluetui](https://github.com/pythops/bluetui)) |
| <kbd>Shift</kbd> + <kbd>V</kbd> | Toggle the volume mixer popup ([wiremix](https://github.com/tsowell/wiremix)) |
| <kbd>Shift</kbd> + <kbd>L</kbd> | [Lock the screen](configuration.md#screen-lock) |
| <kbd>Shift</kbd> + <kbd>S</kbd> | Lock Ratspace and suspend the local machine |
| <kbd>Shift</kbd> + <kbd>D</kbd> | Detach from your [session](sessions.md) |
| <kbd>Shift</kbd> + <kbd>R</kbd> | Reconnect the focused pane's [remote session](remotes.md) |

## Terminal

| Key | Action |
| --- | --- |
| <kbd>=</kbd> / <kbd>-</kbd> | Increase or decrease the pane font size. Add <kbd>Shift</kbd> for all panes. |
| <kbd>E</kbd> | Open scrollback in your editor ([Zellij example](https://zellij.dev/news/edit-scrollback-compact/)) |
| <kbd>Home</kbd> | Reset the focused pane font size. Add <kbd>Shift</kbd> to reset all panes. |

### Without the leader

In a terminal, use <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>C</kbd> to copy and <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>V</kbd> to paste. Change these shortcuts under `[bindings.terminal]`. The focused terminal can also copy text using OSC 52, including over SSH. Clipboard reads are ignored.

Hover over an underlined link to highlight it. <kbd>Shift</kbd>+click to open it, or drag to select text. <kbd>Ctrl</kbd>+click also opens links and jumps to paths like `src/main.rs:42:7` in [Explorer](components.md#explorer).

<details id="vi-mode">
<summary>Vi mode shortcuts</summary>

Press <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Space</kbd> to navigate scrollback. Press <kbd>i</kbd> to return to the prompt.

| Key | Action |
| --- | --- |
| <kbd>h</kbd> <kbd>j</kbd> <kbd>k</kbd> <kbd>l</kbd> or arrow keys | Move the cursor |
| <kbd>w</kbd> <kbd>b</kbd> <kbd>e</kbd> | Jump by word |
| <kbd>0</kbd> <kbd>^</kbd> <kbd>$</kbd> | Line start, first nonblank or end |
| <kbd>g</kbd> <kbd>G</kbd> | Oldest or newest row |
| <kbd>H</kbd> <kbd>M</kbd> <kbd>L</kbd> | Top, middle or bottom of the screen |
| <kbd>Ctrl</kbd>+<kbd>U</kbd> / <kbd>Ctrl</kbd>+<kbd>D</kbd> | Scroll half a page |
| <kbd>Ctrl</kbd>+<kbd>B</kbd> / <kbd>Ctrl</kbd>+<kbd>F</kbd> | Scroll a page |
| <kbd>v</kbd> / <kbd>V</kbd> / <kbd>Ctrl</kbd>+<kbd>V</kbd> | Select characters, lines or a block |
| <kbd>y</kbd> / <kbd>Y</kbd> | Copy the selection or copy to the end of the line |
| <kbd>/</kbd> or <kbd>?</kbd> | Search forward or backward (regex) |
| <kbd>n</kbd> / <kbd>N</kbd> | Next or previous match |
| <kbd>Tab</kbd> / <kbd>Shift</kbd>+<kbd>Tab</kbd> | Next or previous link |
| <kbd>Enter</kbd> | Confirm search or open link |
| <kbd>Esc</kbd> | Cancel search or clear selection |

</details>

## Screenshots

| Shortcut | Capture |
| --- | --- |
| <kbd>Print Screen</kbd> | Desktop |
| <kbd>Shift</kbd> + <kbd>Print Screen</kbd> | Region. Press <kbd>Esc</kbd> to cancel. |
| <kbd>Super</kbd> + <kbd>Print Screen</kbd> | Visible part of the focused pane |

Ratspace copies screenshots to the clipboard and saves them in `Pictures/Screenshots`. [Customize shortcuts](configuration.md#shortcuts).
