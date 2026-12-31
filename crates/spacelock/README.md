# spacelock

Animated Wayland screen locker for Linux. Requires `ext-session-lock-v1`, a keyboard and a password-based PAM configuration. Install the PAM development headers and libxkbcommon before building.

```sh
cargo install --path crates/spacelock
spacelock --preview --animation saturn --shader moonlight
```

The Ratatui preview leaves your screen unlocked. Press **b** to change the background, **s** to change the lettering, **Space** for both or **q** to quit. Run `spacelock --help` for all names.

Run `spacelock` to lock. By default, Spacelock shuffles 34 backgrounds and 17 lettering effects. Every 15 seconds the ASCII logo breaks apart, ripples or spins into the next scene. Use `--position` to move it to the top, bottom or a corner, for example `--position bottom-left`. Pass `--animation` or `--shader` to keep either one fixed. To lock after five minutes on Sway, run `swayidle -w timeout 300 'spacelock'`.

Start typing to show the password prompt at the bottom center. Enter your local account password and press Enter. Escape clears the prompt. Spacelock uses `/etc/pam.d/spacelock` when present and the system `login` service otherwise. It accepts a single hidden password prompt. Check the PAM policy before use on systems that require multiple authentication steps. Run as your regular user.

Ratspace embeds the same renderer and authentication in its local display process. The standalone command is for compositors that advertise the Wayland lock protocol.

The original effects gallery is adapted from [ratatui-showcase](https://github.com/gold-silver-copper/ratatui-showcase/tree/d0eb43c6f14ce949e22d9c6137a63319c2593455) under its [MIT license](src/scene/shaders/LICENSE). Without hardware Vulkan, Spacelock uses software alternatives for complex shaders. The logo transitions and the Clifford, De Jong and Lorenz particle animations work on both paths.
