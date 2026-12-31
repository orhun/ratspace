# Build a component

A component is a Rust program that draws a [Ratatui](https://ratatui.rs/) interface
in its own pane. In this guide, you'll build one that shows the filename
you select in [Explorer](components.md#explorer).

## Your first component

### 1. Run the counter

With Rust and Cargo installed, run these commands in a Ratspace terminal.

```sh
ratspace component new my-panel
cd my-panel
ratspace component run .
```

<details>
<summary>Ratspace can't find the SDK?</summary>

If you installed a release binary, run these commands instead. Keep the
checkout around. Cargo uses it to build your panel.

```sh
git clone --depth 1 https://github.com/orhun/ratspace
ratspace component new my-panel --sdk ratspace/crates/ratspace-component
cd my-panel
ratspace component run .
```

</details>

Click the [ratcn](https://ratcn.com/) button or press <kbd>Enter</kbd>.
The count should go up. Note the pane ID printed in the terminal, such as `pane-2`.

The [starter](../../crates/ratspace-component/examples/counter.rs) is a standalone
Cargo project. Ratspace runs the compiled binary in its own process, sends it
input and displays the cells it draws. It doesn't start a shell or allocate a PTY.
Only run components you trust. They have your user's permissions.

### 2. Listen for a file

From `my-panel`, replace `src/main.rs` with the code below. The SDK includes Ratatui and ratcn.

```rust
use ratspace_component::prelude::*;

const FILE: Port<String> = Port::state("file");

#[derive(Default)]
struct Selection(String);

impl Component for Selection {
    fn ports(&self) -> Ports {
        Ports::new().input(FILE)
    }

    fn message(&mut self, message: &PortMessage) -> bool {
        let Ok(Some(path)) = FILE.read(message) else { return false };
        self.0 = path.rsplit('/').next().unwrap_or_default().to_owned();
        true
    }

    fn render(&mut self, buffer: &mut Buffer) {
        let text = if self.0.is_empty() {
            "Select a file in Explorer"
        } else {
            &self.0
        };
        Paragraph::new(text).render(buffer.area, buffer);
    }
}

fn main() -> std::io::Result<()> {
    run(Selection::default())
}
```

`ports` declares the input. When a path arrives, `message` keeps the filename and
returns `true` so Ratspace calls `render` again.

### 3. Connect Explorer

Return to the same terminal in `my-panel`. Reload your pane and open Explorer.

```sh
ratspace component run .
ratspace component run explorer
```

The first command rebuilds your panel in place. If compilation fails, the
previous version keeps running. After a successful build, you should see
**Select a file in Explorer**. Connect the two panes using the IDs printed
above. Put Explorer first and your panel second.

```sh
ratspace component connect pane-3 pane-2
```

Select `Cargo.toml` in Explorer, then `Cargo.lock`. The filename in your panel
should change immediately. You can also [draw the connection in Space](components.md#connect-panes).

To test without Explorer, send a sample path from the terminal you used
to launch the panel. You should see **main.rs**.

```sh
ratspace component state "$RATSPACE_PANE" file --text src/main.rs
```

## Next steps

- [Draw a widget](component-sdk.md#draw-a-widget) that responds to the keyboard.
- [Publish data](component-sdk.md#connect-panes-and-share-data) for other panes to use.
- [Add a shortcut](component-sdk.md#add-a-shortcut) to open the panel from anywhere.

If the panel stays blank, check the [troubleshooting guide](component-sdk.md#troubleshooting).
