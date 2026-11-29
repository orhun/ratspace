mod compositor;
mod config;
mod shell;
mod terminal;

use anyhow::Context;
use compositor::Compositor;
use terminal::{Terminal, pty::PtySession};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("init") => {
            let shell = args.next().unwrap_or_default();
            anyhow::ensure!(args.next().is_none(), "usage: ratspace init bash");
            match shell.as_str() {
                "bash" => print!("{}", shell::bash_init()),
                _ => anyhow::bail!("unsupported shell: {shell} (supported: bash)"),
            }
            Ok(())
        }
        Some("report") => match args.next().as_deref() {
            None => shell::report_current_shell(),
            Some("--remove") => {
                let shell_pid = args
                    .next()
                    .context("usage: ratspace report --remove <shell-pid>")?
                    .parse()?;
                anyhow::ensure!(
                    args.next().is_none(),
                    "usage: ratspace report --remove <shell-pid>"
                );
                shell::remove_shell_report(shell_pid)
            }
            Some(_) => anyhow::bail!("usage: ratspace report [--remove <shell-pid>]"),
        },
        Some("reports") => {
            anyhow::ensure!(args.next().is_none(), "usage: ratspace reports");
            shell::print_shell_reports()
        }
        Some("--tty") => run(true),
        Some(argument) => anyhow::bail!("unknown argument: {argument}"),
        None => run(false),
    }
}

fn run(tty: bool) -> anyhow::Result<()> {
    println!("🐀🌌");
    let compositor = if tty {
        create_tty_compositor()?
    } else {
        Compositor::new()?
    };
    let (cols, rows) = compositor.terminal_size();
    let screen = Terminal::new(cols, rows)?;
    let shell = PtySession::new(
        cols,
        rows,
        compositor.wayland_display(),
        compositor.shell_report_socket(),
    )?;

    compositor.run(screen, shell)
}

fn create_tty_compositor() -> anyhow::Result<Compositor> {
    #[cfg(feature = "tty")]
    {
        Compositor::new_tty()
    }
    #[cfg(not(feature = "tty"))]
    {
        anyhow::bail!("TTY output is disabled; rebuild Ratspace with --features tty")
    }
}
