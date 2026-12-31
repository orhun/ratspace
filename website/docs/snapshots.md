# Snapshots

A snapshot saves a group of panes you can recreate in a new tab. To keep programs running, [detach from your session](sessions.md).

1. In Space (<kbd>Super</kbd>+<kbd>Space</kbd>), press <kbd>Super</kbd>+<kbd>S</kbd>.
2. Draw one rectangle that includes the **centers** of the panes you want.
3. Name the snapshot or keep the suggested name. <kbd>Enter</kbd> saves, <kbd>Esc</kbd> cancels.

<div id="walkthrough" data-demo="snapshots">

[Watch the snapshot walkthrough](https://ratspace.io/demo/snapshots.html)

</div>

Drag the dashed top edge to move the group. Click its name to fit it on screen. Zoom out to see larger signs above wide groups. Right-click a sign or the dashed top edge to change its color. Moving panes leaves the saved copy unchanged.

To **add panes or components**, press <kbd>Super</kbd>+<kbd>S</kbd> and draw around the whole group plus the new panes. Press <kbd>Enter</kbd> to update it, or type a new name to keep the original saved copy.

## Manage snapshots

Press <kbd>Super</kbd>+<kbd>C</kbd> and choose **Snapshots**.

| Key | Action |
| --- | --- |
| <kbd>Enter</kbd> | Open a fresh copy in a new tab |
| <kbd>n</kbd> | Draw a new snapshot |
| <kbd>d</kbd> | Duplicate a snapshot |
| <kbd>x</kbd> then <kbd>y</kbd> | Close the latest open group and keep the saved snapshot |
| <kbd>Delete</kbd> | Delete the snapshot and leave its panes open |

Closing a group leaves remote programs running and keeps panes shared with other tabs open.

## What comes back?

Snapshots restore layout, directories, component settings and connections. Shells start fresh. Ratspace asks before relaunching apps, agents or commands saved with `--resume`.

Ratspace reconnects [remote panes](remotes.md#import-into-your-current-desktop) automatically, even after you remove them locally. The original panes must still be running in the same remote session.

## Share a workflow

```sh
ratspace snapshot export review review.json
ratspace snapshot import review.json team-review
ratspace snapshot restore team-review
```

For a file you trust, add `--trust-remotes` to `snapshot import` to allow automatic connections to the hosts in the file.

**Check the JSON before sharing.** It may contain paths, agent IDs, commands and prompt templates.

## Camera bookmarks

A bookmark remembers your position and zoom in this session. It leaves the panes alone.

In Space, press <kbd>Super</kbd>+<kbd>B</kbd>, type a name and press <kbd>Enter</kbd>. Click the sign or its menu entry to return. Right-click either to change its color. You can also open the menu again and use the arrows to choose a bookmark. Press <kbd>Enter</kbd> to visit, <kbd>Tab</kbd> to change its color or <kbd>Delete</kbd> to remove it.

```sh
ratspace bookmark save frontend --color mint
ratspace bookmark list
ratspace bookmark go frontend
ratspace bookmark delete frontend
```

## Tours

In Space, press <kbd>Super</kbd>+<kbd>G</kbd> to fly between views without changing keyboard focus. The camera returns when the tour ends. Press <kbd>Esc</kbd> to return early, or pan to take over where you are.

With two or more bookmarks, the tour visits them in creation order. Otherwise it visits open snapshot groups if there are at least two, then falls back to panes from left to right.

```sh
ratspace tour list
ratspace tour start frontend tests --hold 4
ratspace tour start --source panes --loop
ratspace tour stop
```

Set the default route in `ratspace.toml` using bookmark or open snapshot names.

```toml
[tour]
stops = ["frontend", "tests"]
hold = 4 # seconds at each stop
speed = 1.0 # double this to travel twice as fast
```

### Record a tour

With FFmpeg installed, run this from a terminal while Space is visible.

```sh
ratspace tour record demo.mp4 --source panes
```

This saves one pass as a silent MP4, including any visible notifications. Press <kbd>Esc</kbd> to finish early. Resizing or detaching the viewer also ends the recording.
