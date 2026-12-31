//! A tour moves the camera only. Resolve the route once, then follow live
//! geometry so a moved pane is never visited at an obsolete position.
use super::{Space, State, Target};
use crate::{
    api::{
        Request, RpcError,
        server::recording::{FPS, Recorder},
    },
    multiplexer::PaneId,
    session::Name,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Source {
    #[default]
    Auto,
    Bookmarks,
    Snapshots,
    Panes,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Options {
    source: Source,
    stops: Option<Vec<Name>>,
    hold: Option<f64>,
    speed: Option<f64>,
    repeat: bool,
}

enum TargetView {
    Place(Name),
    Group(Vec<PaneId>),
    Pane(PaneId),
}

struct Stop {
    label: String,
    view: TargetView,
}

pub(in crate::compositor::state) struct Tour {
    recorder: Option<Box<Recorder>>,
    stops: Vec<Stop>,
    index: usize,
    pub(super) origin: ((f64, f64), f32),
    repeat: bool,
    hold: Duration,
    flight: Duration,
    deadline: Instant,
}

impl Space {
    fn route(&self, source: Source, names: &[Name]) -> Result<Vec<Stop>> {
        let bookmarks = || {
            self.bookmarks.iter().map(|b| Stop {
                label: b.name.to_string(),
                view: TargetView::Place(b.name.clone()),
            })
        };
        let frames = || {
            self.frames.iter().map(|f| Stop {
                label: f.name.to_string(),
                view: TargetView::Group(f.panes.clone()),
            })
        };
        if !names.is_empty() {
            ensure!(names.len() <= 128, "too many tour stops");
            ensure!(source != Source::Panes, "use --source panes without names");
            return names
                .iter()
                .map(|name| {
                    let mut matches = bookmarks()
                        .filter(|_| source != Source::Snapshots)
                        .chain(frames().filter(|_| source != Source::Bookmarks))
                        .filter(|s| s.label == name.as_str());
                    let first = matches
                        .next()
                        .with_context(|| format!("no bookmark or open snapshot named {name}"))?;
                    ensure!(
                        matches.next().is_none(),
                        "multiple stops named {name}, choose a source or use all stops"
                    );
                    Ok(first)
                })
                .collect();
        }
        let stops = match source {
            Source::Auto if self.bookmarks.len() >= 2 => bookmarks().collect(),
            Source::Auto if self.frames.len() >= 2 => frames().collect(),
            Source::Bookmarks => bookmarks().collect(),
            Source::Snapshots => frames().collect(),
            _ => {
                let mut panes: Vec<_> = self
                    .items
                    .iter()
                    .filter_map(|item| {
                        let Target::Terminal(id) = item.target else {
                            return None;
                        };
                        Some((item.x, item.y, id))
                    })
                    .collect();
                panes.sort_by(|a, b| {
                    a.0.total_cmp(&b.0)
                        .then(a.1.total_cmp(&b.1))
                        .then(a.2.cmp(&b.2))
                });
                panes
                    .into_iter()
                    .map(|(_, _, id)| Stop {
                        label: id.external(),
                        view: TargetView::Pane(id),
                    })
                    .collect()
            }
        };
        Ok(stops)
    }
}

impl State {
    pub(in crate::compositor::state) fn record_tour(
        &mut self,
        req: &Request,
        recorder: Recorder,
    ) -> Result<Value, RpcError> {
        if self
            .attachment
            .as_ref()
            .is_none_or(|peer| peer.surface.is_none())
            || self.locked()
        {
            return Err(RpcError::invalid(
                "recording requires an unlocked graphical viewer",
            ));
        }
        if req.params["repeat"] == true {
            return Err(RpcError::invalid("recording requires a finite route"));
        }
        self.tour_request(req)?;
        self.space.tour.as_mut().unwrap().recorder = Some(Box::new(recorder));
        Ok(json!({"size":self.output_size,"fps":FPS}))
    }

    pub(in crate::compositor::state) fn mark_tour_damage(&mut self) {
        if let Some(record) = self
            .space
            .tour
            .as_mut()
            .and_then(|tour| tour.recorder.as_mut())
        {
            record.dirty = true;
        }
    }

    fn visit_stop(&mut self, stop: &Stop, flight: Duration) -> Result<bool> {
        let bounds = match &stop.view {
            TargetView::Place(name) => {
                let Some(b) = self.space.bookmarks.iter().find(|b| &b.name == name) else {
                    return Ok(false);
                };
                let (x, y) = b.center;
                self.animate_space_camera((x, y, x, y), b.font, flight);
                return Ok(true);
            }
            TargetView::Group(ids) => {
                let Some(b) = self.space.snapshot_bounds(ids.iter().copied()) else {
                    return Ok(false);
                };
                let (x, y) = (self.space.x.floor(), self.space.y.floor());
                (
                    x + b.left as f64,
                    y + b.top as f64 - 4.,
                    x + b.right as f64 + 1.,
                    y + b.bottom as f64 + 1.,
                )
            }
            TargetView::Pane(id) => {
                let Some(item) = self.space.item(&Target::Terminal(*id)) else {
                    return Ok(false);
                };
                let (x, y, w, h) = self.space.geometry(item);
                (x, y, x + f64::from(w), y + f64::from(h))
            }
        };
        let current = self
            .terminal_renderer
            .as_ref()
            .context("missing renderer")?
            .font_size();
        let size = self.fit_space_bounds(bounds, self.space.mux_font_size)?;
        self.terminal_renderer
            .as_mut()
            .unwrap()
            .set_space_font_size(current)?;
        self.animate_space_camera(bounds, size, flight);
        Ok(true)
    }

    pub(in crate::compositor::state) fn tour_request(
        &mut self,
        req: &Request,
    ) -> Result<Value, RpcError> {
        match req.method.as_str() {
            "tour.stop" => {
                self.stop_tour(true);
                Ok(json!(true))
            }
            "tour.status" => Ok(match &self.space.tour {
                Some(t) => {
                    json!({"running":true,"stop":t.stops[t.index].label,"number":t.index+1,"total":t.stops.len()})
                }
                None => json!({"running":false}),
            }),
            _ => {
                let opts = if req.params.is_null() {
                    Options::default()
                } else {
                    serde_json::from_value(req.params.clone())
                        .map_err(|_| RpcError::invalid("invalid tour parameters"))?
                };
                Ok(self.start_tour(opts, req.method == "tour.list")?)
            }
        }
    }

    pub(in crate::compositor::state) fn toggle_tour(&mut self) {
        if self.space.tour.is_some() {
            self.stop_tour(true);
        } else if let Err(error) = self.start_tour(Options::default(), false) {
            self.notify(
                crate::notifications::appearance::Kind::Warning,
                "Cannot start tour",
                error.to_string(),
                None,
            );
        }
    }

    fn start_tour(&mut self, opts: Options, list: bool) -> Result<Value> {
        ensure!(
            self.space.visible && self.fullscreen.is_none(),
            "switch to Space first"
        );
        let defaults = &self.tour_settings;
        let hold = opts.hold.unwrap_or(defaults.hold);
        let speed = opts.speed.unwrap_or(defaults.speed);
        crate::config::TourSettings::validate(hold, speed)?;
        let names = opts
            .stops
            .as_deref()
            .unwrap_or(if opts.source == Source::Auto {
                &defaults.stops
            } else {
                &[]
            });
        let stops = self.space.route(opts.source, names)?;
        let route = json!(stops.iter().map(|s| s.label.as_str()).collect::<Vec<_>>());
        if list {
            return Ok(route);
        }
        ensure!(!self.detached(), "attach a display to play a tour");
        ensure!(
            !self.workspace_focus_blocked() && self.space.wire.is_none(),
            "finish the current action first"
        );
        ensure!(self.space.tour.is_none(), "a tour is already running");
        ensure!(!stops.is_empty(), "no tour stops available");
        let (w, h) = self.terminal_size();
        let center = (
            self.space.x + f64::from(w) / 2.,
            self.space.y + f64::from(h) / 2.,
        );
        let font = self
            .terminal_renderer
            .as_ref()
            .context("missing renderer")?
            .font_size();
        self.space.pending_zoom = 0.;
        self.space.temporary_view = None;
        self.shell_key_repeat = None;
        let flight = self.animations.camera.div_f64(speed);
        ensure!(self.visit_stop(&stops[0], flight)?, "tour stop unavailable");
        let hold = Duration::from_secs_f64(hold);
        self.space.tour = Some(Tour {
            recorder: None,
            stops,
            index: 0,
            origin: (center, font),
            repeat: opts.repeat,
            hold,
            flight,
            deadline: Instant::now() + flight + hold,
        });
        Ok(route)
    }

    pub(in crate::compositor::state) fn stop_tour(&mut self, restore: bool) {
        if let Some(t) = self.space.tour.take() {
            self.cancel_space_camera();
            if restore && self.space.visible && self.terminal_renderer.is_some() {
                let ((x, y), font) = t.origin;
                self.animate_space_camera((x, y, x, y), font, t.flight);
            }
        }
    }

    pub(in crate::compositor::state) fn tick_tour(&mut self, now: Instant) -> Result<()> {
        if self.locked()
            || !self.space.visible
            || self.fullscreen.is_some()
            || self.space.transition.is_some()
        {
            self.stop_tour(false);
            return Ok(());
        }
        if let Some(mut recorder) = self.space.tour.as_mut().and_then(|t| t.recorder.take()) {
            let frame = smithay::utils::Rectangle::from_size(self.output_size.into());
            recorder.capture(|| self.snapshot_region(frame))?;
            self.space.tour.as_mut().unwrap().recorder = Some(recorder);
        }
        if self.space.tour.as_ref().is_none_or(|t| now < t.deadline) {
            return Ok(());
        }
        let mut tour = self.space.tour.take().unwrap();
        for _ in 0..tour.stops.len() {
            let next = tour.index + 1;
            if next == tour.stops.len() && !tour.repeat {
                break;
            }
            tour.index = next % tour.stops.len();
            if self.visit_stop(&tour.stops[tour.index], tour.flight)? {
                tour.deadline = now + tour.flight + tour.hold;
                self.space.tour = Some(tour);
                return Ok(());
            }
        }
        self.space.tour = Some(tour);
        self.stop_tour(true);
        Ok(())
    }
}
