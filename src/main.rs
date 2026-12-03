mod compositor;
mod config;
mod multiplexer;
mod output;
mod terminal;

use compositor::Compositor;
use config::Config;
use multiplexer::{Multiplexer, Pane};

fn main() -> anyhow::Result<()> {
    println!("🐀🌌");

    let config = Config::load()?;
    let compositor = match std::env::args().nth(1).as_deref() {
        Some("--tty") => create_tty_compositor(&config)?,
        Some(argument) => anyhow::bail!("unknown argument: {argument}"),
        None => Compositor::new(&config)?,
    };
    let (cols, rows) = compositor.terminal_size();
    let pane = Pane::new(cols, rows, compositor.wayland_display(), &config.env)?;

    compositor.run(Multiplexer::new(pane))
}

fn create_tty_compositor(config: &Config) -> anyhow::Result<Compositor> {
    #[cfg(feature = "tty")]
    {
        Compositor::new_tty(config)
    }
    #[cfg(not(feature = "tty"))]
    {
        let _ = config;
        anyhow::bail!("TTY output is disabled; rebuild Ratspace with --features tty")
    }
}
