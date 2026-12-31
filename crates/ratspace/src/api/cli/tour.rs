use crate::session::Name;
use anyhow::Result;
use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Preview the stops in order.
    List(Route),
    /// Play once or loop until interrupted.
    Start(Playback),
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
    #[arg(long,default_value="auto",value_parser=["auto","bookmarks","snapshots","panes"])]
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
    /// Repeat until canceled.
    #[arg(long = "loop")]
    repeat: bool,
}

impl Action {
    pub(super) fn request(self) -> Result<(&'static str, Value)> {
        Ok(match self {
            Self::Start(options) => {
                crate::config::TourSettings::validate(
                    options.hold.unwrap_or(1.),
                    options.speed.unwrap_or(1.),
                )?;
                ("tour.start", serde_json::to_value(options)?)
            }
            Self::List(route) => ("tour.list", serde_json::to_value(route)?),
            Self::Stop => ("tour.stop", json!({})),
            Self::Status => ("tour.status", json!({})),
        })
    }
}
