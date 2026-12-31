//! Write a Ratspace component as a standalone executable.
//! Implement [`Component`] and call [`run`]. The host supplies input and a
//! pane-local cell grid. Standard input and output belong to the protocol.
//!
//! Import [`prelude`] for Ratatui widgets, ratcn controls and input events.
//! ```
//! use ratspace_component::prelude::*;
//!
//! struct Status;
//!
//! impl Component for Status {
//!     fn render(&mut self, buffer: &mut Buffer) {
//!         ProgressWidget::new(0.75).label("Building").render(buffer.area, buffer);
//!     }
//! }
//! ```
pub use crossterm;
pub use ratatui;
pub use ratcn;
pub mod ports;
pub mod workspace;
pub use serde_json;

/// Common component types. Use `widgets::List` for Ratatui's list and
/// `ratcn::List` for the interactive control.
pub mod prelude {
    pub use crate::ports::{
        Message as PortMessage, PROGRAM_ATTENTION, PROGRAM_COMPLETED, PROGRAM_STATUS,
        PROGRAM_USAGE, Payload, Port, Ports, TERMINAL_OUTPUT,
    };
    pub use crate::{Component, crossterm, ratatui, ratcn, run, workspace, workspace::Scope};
    pub use crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    pub use ratatui::{
        prelude::*,
        widgets::{self, Block, Paragraph},
    };
    pub use ratcn::{
        BarChartWidget, ButtonWidget, CanvasWidget, CheckboxWidget, CycleWidget, InputWidget,
        ListWidget, ProgressWidget, SelectWidget, TableWidget, TabsWidget, TextAreaWidget, Theme,
        ToasterWidget, TooltipWidget,
        runtime::{EventResult, Ratcn},
    };
}

use crossterm::event::Event;
use ratatui::{buffer::Buffer, layout::Rect};
use std::io::{self, BufRead, IsTerminal};

mod preview;

/// Source of the interactive starter used by `ratspace component new`.
#[doc(hidden)]
pub const STARTER: &str = include_str!("../examples/counter.rs");

/// One instance lives for the lifetime of one pane.
pub trait Component {
    /// Paint the entire pane. The origin is (0, 0), even in Space.
    fn render(&mut self, buffer: &mut Buffer);

    /// A short, single-line Spacebar summary. Return None to remove it.
    /// Use existing state here. Ratspace calls this after a render and only
    /// sends changes. The text is visible to viewers of this workspace.
    fn compact(&self) -> Option<String> {
        None
    }

    /// Reusable settings for saved workflows, up to 16 KiB of JSON. Return
    /// null to opt out. Never include secrets, rendered output or live IDs.
    fn snapshot_config(&self) -> serde_json::Value {
        serde_json::Value::Null
    }

    /// Called before the first resize when restoring a configured component.
    /// Settings may come from an imported file. Validate them and require
    /// user confirmation before starting commands or sending data.
    fn restore_config(&mut self, _config: &serde_json::Value) {}

    /// Declare typed ports once at startup. Empty declarations require no API calls.
    fn ports(&self) -> ports::Ports {
        ports::Ports::default()
    }

    /// Handle a matching input from a connected pane. Return true to redraw.
    fn message(&mut self, _message: &ports::Message) -> bool {
        false
    }

    /// Forget cached values when a source disconnects, exits or is replaced.
    fn disconnected(&mut self, _source: &str) -> bool {
        false
    }

    /// Handle pane-local input. Return true to redraw.
    fn event(&mut self, _event: Event) -> bool {
        false
    }

    /// Called about every two seconds while visible. Return true only if something changed.
    fn tick(&mut self) -> bool {
        false
    }
}

/// Run in a native pane, or preview in an interactive terminal with Ctrl+C to quit.
///
/// Ratspace owns the input and output pipes in a native pane. Use stderr for diagnostics.
pub fn run(mut component: impl Component) -> io::Result<()> {
    match std::env::var_os("RATSPACE_COMPONENT_PROTOCOL") {
        Some(version) if version == protocol::VERSION => {}
        Some(_) => return Err(io::Error::other("incompatible Ratspace component protocol")),
        None if io::stdin().is_terminal() && io::stdout().is_terminal() => {
            return preview::run(component);
        }
        None => return Err(io::Error::other("run in a terminal or a Ratspace pane")),
    }
    let input = io::stdin();
    let requests = input
        .lock()
        .lines()
        .map(|line| Ok(Incoming::<()>::Request(serde_json::from_str(&line?)?)));
    drive(&mut component, requests, |_, _| false)
}

enum Incoming<T> {
    Request(protocol::Request),
    Local(T),
    Closed,
}

/// A bounded wakeup channel for a component's own workers. Sending applies
/// backpressure. A false result means the pane is gone.
pub struct EventSender<T>(std::sync::mpsc::SyncSender<io::Result<Incoming<T>>>);

impl<T> Clone for EventSender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> EventSender<T> {
    pub fn send(&self, event: T) -> bool {
        self.0.send(Ok(Incoming::Local(event))).is_ok()
    }
}

/// Run a native component that also receives events from background workers.
/// Only the component thread handles events and paints. Closing the pane ends
/// the loop even when worker threads still hold senders.
pub fn run_with_events<C: Component, T: Send + 'static>(
    create: impl FnOnce(EventSender<T>) -> C,
    on_event: impl FnMut(&mut C, T) -> bool,
) -> io::Result<()> {
    if !std::env::var_os("RATSPACE_COMPONENT_PROTOCOL").is_some_and(|v| v == protocol::VERSION) {
        return Err(io::Error::other("run in a native Ratspace pane"));
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(32);
    let mut component = create(EventSender(tx.clone()));
    std::thread::Builder::new()
        .name("component-events".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                let item =
                    line.and_then(|line| Ok(Incoming::Request(serde_json::from_str(&line)?)));
                if tx.send(item).is_err() {
                    return;
                }
            }
            let _ = tx.send(Ok(Incoming::Closed));
        })?;
    drive(&mut component, rx, on_event)
}

fn drive<C: Component, T>(
    component: &mut C,
    events: impl IntoIterator<Item = io::Result<Incoming<T>>>,
    mut on_event: impl FnMut(&mut C, T) -> bool,
) -> io::Result<()> {
    component.ports().register()?;
    let mut output = io::BufWriter::new(io::stdout().lock());
    let mut buffer = Buffer::empty(Rect::default());
    let mut encoder = protocol::Encoder::default();
    let mut size = Rect::default();
    let spacebar = std::env::var_os("RATSPACE_COMPONENT_SPACEBAR").is_some();
    let snapshots = std::env::var_os("RATSPACE_COMPONENT_SNAPSHOTS").is_some();
    for event in events {
        let redraw = match event? {
            Incoming::Closed => break,
            Incoming::Local(event) => on_event(component, event),
            Incoming::Request(request) => match request {
                protocol::Request::Input(Event::Resize(w, h)) => {
                    size = protocol::area(w, h)?;
                    component.event(Event::Resize(w, h));
                    true
                }
                protocol::Request::Input(event) => component.event(event),
                protocol::Request::Restore(config) => {
                    component.restore_config(&config);
                    false
                }
                protocol::Request::Tick => component.tick(),
                protocol::Request::Updates(updates) => {
                    let mut changed = false;
                    for update in updates {
                        changed |= match update {
                            ports::Update::Data(message) => component.message(&message),
                            ports::Update::Disconnected(id) => component.disconnected(&id),
                        };
                    }
                    changed
                }
            },
        };
        if redraw && !size.is_empty() {
            buffer.resize(size);
            buffer.reset();
            component.render(&mut buffer);
            if snapshots {
                encoder.set_config(component.snapshot_config());
            }
            if spacebar {
                encoder.set_compact(component.compact());
            }
            encoder.send(&mut output, &mut buffer)?;
        }
    }
    Ok(())
}

#[doc(hidden)]
pub mod protocol;
