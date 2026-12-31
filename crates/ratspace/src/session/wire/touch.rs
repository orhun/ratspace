//! Touch coordinates are normalized on the display side. The session owns
//! hit testing, including output scaling and the Space camera.
use serde::{Deserialize, Serialize};
use smithay::backend::input::{AbsolutePositionEvent, Event, InputBackend, InputEvent, TouchEvent};

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Touch {
    Available,
    Down { id: i32, at: [f64; 2], time: u32 },
    Motion { id: i32, at: [f64; 2], time: u32 },
    Up { id: i32, time: u32 },
    Cancel,
    Frame,
}

impl Touch {
    pub fn capture<I: InputBackend>(
        event: &InputEvent<I>,
        window: impl FnOnce() -> Option<(i32, i32)>,
    ) -> Option<Self> {
        Some(match event {
            InputEvent::TouchDown { event } => Self::Down {
                id: event.slot().into(),
                at: position(event, window())?,
                time: event.time_msec(),
            },
            InputEvent::TouchMotion { event } => Self::Motion {
                id: event.slot().into(),
                at: position(event, window())?,
                time: event.time_msec(),
            },
            InputEvent::TouchUp { event } => Self::Up {
                id: event.slot().into(),
                time: event.time_msec(),
            },
            InputEvent::TouchCancel { .. } => Self::Cancel,
            InputEvent::TouchFrame { .. } => Self::Frame,
            _ => return None,
        })
    }
}

fn position<I: InputBackend>(
    event: &impl AbsolutePositionEvent<I>,
    window: Option<(i32, i32)>,
) -> Option<[f64; 2]> {
    // Smithay 0.7's Winit touch events normalize both axes by the width.
    // Use the physical coordinates and the actual window extent instead.
    match window {
        Some((w, h)) if w > 0 && h > 0 => {
            Some([event.x() / f64::from(w), event.y() / f64::from(h)])
        }
        Some(_) => None,
        None => Some([event.x_transformed(1), event.y_transformed(1)]),
    }
}
