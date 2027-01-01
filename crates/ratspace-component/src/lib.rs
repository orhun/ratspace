#![cfg_attr(
    feature = "sdk",
    doc = r#" Write a Ratspace component as a standalone executable.
 Implement [`Component`] and call [`run`]. The host supplies input and a
 pane-local cell grid. Standard input and output belong to the protocol.

 Import [`prelude`] for Ratatui widgets, ratcn controls and input events.
 ```
 use ratspace_component::prelude::*;

 struct Status;

 impl Component for Status {
     fn render(&mut self, buffer: &mut Buffer) {
         ProgressWidget::new(0.75).label("Building").render(buffer.area, buffer);
     }
 }
 ```
"#
)]
#[cfg(feature = "sdk")]
pub use crossterm;
#[cfg(feature = "sdk")]
pub use ratatui;
#[cfg(feature = "sdk")]
pub use ratcn;
#[cfg(feature = "sdk")]
pub mod ports;
#[cfg(feature = "sdk")]
pub mod workspace;
#[cfg(feature = "sdk")]
pub use serde_json;

#[cfg(feature = "sdk")]
mod preview;
#[cfg(feature = "sdk")]
mod sdk;
#[cfg(feature = "sdk")]
pub use sdk::*;

#[doc(hidden)]
pub mod protocol;
