mod record;
use crate::session::Name;
use anyhow::Result;
use clap::{Args, Subcommand};
pub(super) use record::save;
use serde::Serialize;
use serde_json::Value;

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Preview the stops in order.
    List(Route),
    /// Play once or loop until interrupted.
    Start {
        #[command(flatten)]
        options: Playback,
        /// Repeat until canceled.
        #[arg(long = "loop")]
        repeat: bool,
    },
    /// Record one pass of the visible desktop as a silent MP4 (requires FFmpeg).
    Record {
        file: std::path::PathBuf,
        #[command(flatten)]
        options: Playback,
    },
    /// Return to the original view.
    Stop,
    /// Print the current stop.
    Status,
}

#[derive(Args, Serialize)]
pub(crate) struct Route {
    /// Visit specific bookmarks or open snapshot groups in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stops: Vec<Name>,
    /// With auto, prefer bookmarks, then snapshot groups, then panes.
    #[arg(long, default_value = "auto", value_parser = ["auto", "bookmarks", "snapshots", "panes"])]
    source: String,
}

#[derive(Args, Serialize)]
pub(crate) struct Playback {
    #[command(flatten)]
    #[serde(flatten)]
    route: Route,
    /// Seconds to stay at each stop.
    #[arg(long)]
    hold: Option<f64>,
    /// Camera speed multiplier.
    #[arg(long)]
    speed: Option<f64>,
}

impl Playback {
    pub(super) fn params(self) -> Result<Value> {
        crate::config::TourSettings::validate(self.hold.unwrap_or(1.), self.speed.unwrap_or(1.))?;
        Ok(serde_json::to_value(self)?)
    }
}
