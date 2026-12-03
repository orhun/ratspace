#[cfg(feature = "tty")]
mod tty;
mod winit;

#[cfg(feature = "tty")]
pub(crate) use tty::TtyOutput;
pub(crate) use winit::WinitOutput;
