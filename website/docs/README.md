# Getting started

Ratspace is a programmable Wayland desktop for Linux, built around a terminal multiplexer. A browser and a shell can share a tab, and both keep running when you detach.

[Try the walkthrough](#try-it-out) · [Watch the hands-on demo on YouTube](https://www.youtube.com/watch?v=bAwZyfR4qH8) · [Why use Ratspace?](faq.md)

## Install Ratspace

[Find a package for your distribution on Repology](https://repology.org/project/ratspace/versions).

To install with Cargo, use Rust 1.101 or newer and the development libraries listed below.

```sh
cargo install ratspace
```

For a [headless server](sessions.md#run-without-a-display), keep SSH and P2P without the TTY and screen lock dependencies.

```sh
cargo install ratspace --no-default-features --features p2p
```

<details>
<summary>Cargo dependencies and source builds</summary>

The default `tty` feature needs the development libraries for libinput, libseat and libudev. The default `lock` feature needs PAM headers (`libpam0g-dev` on Debian or Ubuntu).

On Debian or Ubuntu, install the build dependencies with the following command.

```sh
sudo apt install build-essential pkg-config libdrm-dev libegl-dev \
  libfontconfig-dev libgbm-dev libgles-dev libinput-dev libpam0g-dev \
  libpixman-1-dev libseat-dev libudev-dev libwayland-dev libxkbcommon-dev
```

To build the latest code from Git, run the following command.

```sh
cargo install --git https://github.com/orhun/ratspace ratspace
```

</details>

<details>
<summary>Release binary or Nix</summary>

**[Release binary](https://github.com/orhun/ratspace/releases)** (x86-64 Linux, when available)

Install the libseat, libinput and PAM runtime libraries first, even on a headless server.

```sh
curl -fsSLO https://ratspace.io/install.sh && sh install.sh
export PATH="$HOME/.local/bin:$PATH"
```

**Nix**

```sh
nix run github:orhun/ratspace
```

</details>

## Run Ratspace

Run `ratspace` in a terminal to try it in a window, or from a Linux console (TTY) to use it as your desktop.

Press <kbd>Enter</kbd> on the welcome screen to open your first terminal.

<details id="display-manager">
<summary>Launch from a display manager (GDM, SDDM)</summary>

To select Ratspace from your login screen, create `/usr/share/wayland-sessions/ratspace.desktop` with the following contents.

```ini
[Desktop Entry]
Name=Ratspace
Comment=A programmable Wayland desktop
Exec=/usr/local/bin/ratspace --tty
Type=Application
DesktopNames=ratspace
```

Replace `/usr/local/bin/ratspace` with the full path to your `ratspace` binary (for example, `/home/<user>/.cargo/bin/ratspace` if installed with Cargo, since display managers typically don't include `~/.cargo/bin` in `PATH`).

</details>

<details id="x11-applications">
<summary>Run X11 applications</summary>

Xwayland lets you run X11 apps alongside Wayland apps in Ratspace.

1. Install [xwayland-satellite](https://github.com/Supreeeme/xwayland-satellite) and Xwayland. On Arch Linux, use the following command.

   ```sh
   sudo pacman -S xwayland-satellite xorg-xwayland
   ```

2. Check that your version supports starting Xwayland on demand. This command should exit successfully.

   ```sh
   xwayland-satellite --test-listenfd-support
   ```

3. In `ratspace.toml`, leave `DISPLAY` unset so Ratspace can assign each session its own display. If you already set it under `[env]`, comment it out.

   ```toml
   [env]
   # DISPLAY = ":0"
   ```

4. Start a new session with `ratspace open`. In a terminal there, check that `DISPLAY` has a value like `:1`. Try an X11 app such as `xterm` if installed.

   ```sh
   echo "$DISPLAY"
   xterm
   ```

Xwayland starts when the first X11 app connects. For GPU acceleration in a headless session, attach a graphical viewer before launching that app.

</details>

## Try it out

Change to a project directory. The default [shortcuts](key-bindings.md) use <kbd>Super</kbd> (the Windows key).

1. Run `firefox`. Use <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> to switch between Firefox and its shell in the same pane.
2. Press <kbd>Super</kbd>+<kbd>N</kbd> to open a terminal beside Firefox.
3. Press <kbd>Super</kbd>+<kbd>C</kbd> and choose [Explorer](components.md#explorer). Select a project file and press <kbd>p</kbd> to preview it.
4. Press <kbd>Super</kbd>+<kbd>Space</kbd> to see your panes on a canvas. Drag a pane by its title. Press the shortcut again to return to tiles.

<div id="walkthrough">

[Play the interactive walkthrough](https://ratspace.io/demo/guide.html)

</div>

**To leave programs running**, press <kbd>Super</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd>. Run `ratspace attach` to return to your [session](sessions.md). Closing the window stops it by default.
