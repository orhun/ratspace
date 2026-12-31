//! Combine explicitly reported session totals with estimates from local agent usage.
use crate::agent as discover;
mod usage;

use super::{
    monitor::{BLUE, GREEN, MUTED, PANEL, Row, Snapshot},
    processes,
};
use ratspace_component::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::json;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tui_piechart::{PieChart, PieSlice};

const PALETTE: [Color; 5] = [
    BLUE,
    GREEN,
    Color::Rgb(243, 192, 109),
    Color::Rgb(189, 164, 231),
    Color::Rgb(228, 147, 152),
];

fn usd(n: u64) -> String {
    if n > 0 && n < 10_000 {
        let fraction = format!("{n:06}");
        return format!("$0.{}", fraction.trim_end_matches('0'));
    }
    let cents = n.saturating_add(5_000) / 10_000;
    format!("${}.{:02}", cents / 100, cents % 100)
}

fn tokens(count: u64) -> String {
    if count < 1000 {
        return count.to_string();
    }
    let mut n = count as f64;
    let mut suffix = "";
    for unit in ["K", "M", "B", "T", "Q", "E"] {
        if n < 999.5 {
            break;
        }
        n /= 1000.;
        suffix = unit;
    }
    let digits = if n < 9.995 {
        2
    } else if n < 99.95 {
        1
    } else {
        0
    };
    let value = format!("{n:.digits$}");
    let value = if digits == 0 {
        &value
    } else {
        value.trim_end_matches('0').trim_end_matches('.')
    };
    format!("{value}{suffix}")
}

#[derive(Default)]
pub(super) struct Tracker {
    pub empty: &'static str,
    logs: FxHashMap<PathBuf, Tracked>,
    slices: Vec<f64>,
    previous: Vec<Session>,
    total: String,
    metric: &'static str,
}

struct Tracked {
    pane: String,
    agent: discover::Agent,
    log: usage::Log,
    live: bool,
    name: Option<String>,
    name_checked: Option<Instant>,
}

#[derive(PartialEq)]
struct Session {
    pane: String,
    name: String,
    model: String,
    micros: Option<u64>,
    estimated: bool,
    input: u64,
    output: u64,
}

// Logs and cost reports bypass the port router. Ignore sorting and slice colors
// when identifying the panes whose actual usage changed.
fn changed_sources<'a>(before: &'a [Session], after: &'a [Session]) -> FxHashSet<&'a str> {
    let mut previous: FxHashMap<_, _> = before.iter().map(|s| ((&s.pane, &s.name), s)).collect();
    let mut sources = FxHashSet::default();
    for session in after {
        if previous.remove(&(&session.pane, &session.name)) != Some(session) {
            sources.insert(session.pane.as_str());
        }
    }
    sources.extend(previous.values().map(|s| s.pane.as_str()));
    sources
}

impl Tracker {
    pub(super) fn compact(&self) -> String {
        if !self.previous.is_empty() && self.previous.iter().all(|s| s.micros.is_none()) {
            let count = self.previous.iter().fold(0u64, |sum, s| {
                sum.saturating_add(s.input).saturating_add(s.output)
            });
            return format!("{} tokens", tokens(count));
        }
        self.total.clone()
    }

    pub fn rows(&mut self, snapshot: &Snapshot, scope: Scope) -> anyhow::Result<Vec<Row>> {
        let included =
            |pane: &str| scope == Scope::Workspace || snapshot.panes.iter().any(|p| p.id == pane);
        let ledger = workspace::call("cost.list", &json!({}))?;
        let mut sessions = Vec::new();
        for s in ledger["sessions"].as_array().into_iter().flatten() {
            let pane = s["pane"].as_str().unwrap_or_default();
            if included(pane) {
                sessions.push(Session {
                    pane: pane.into(),
                    name: s["session"].as_str().unwrap_or_default().into(),
                    model: s["model"]
                        .as_str()
                        .unwrap_or_else(|| snapshot.title(pane))
                        .into(),
                    micros: s["usd_micros"].as_u64(),
                    estimated: false,
                    input: s["input_tokens"].as_u64().unwrap_or_default(),
                    output: s["output_tokens"].as_u64().unwrap_or_default(),
                });
            }
        }
        // Keep completed sessions visible while this component stays open.
        self.empty = "Run Codex or Claude Code to track usage";
        let mut active = Vec::new();
        for (pid, owner) in processes::tree(processes::roots(snapshot, scope)) {
            if let Some(session) = discover::find(pid, || {
                let footer =
                    workspace::call("pane.capture", &json!({"id":owner.pane, "tail":4})).ok()?;
                Some(footer["text"].as_str()?.to_owned())
            }) {
                let path = match session.path {
                    Ok(path) => path,
                    Err(message) => {
                        self.empty = message;
                        continue;
                    }
                };
                self.empty = "Session found. Waiting for token usage.";
                active.push(path.clone());
                let t = self.logs.entry(path).or_insert_with(|| Tracked {
                    live: true,
                    name: None,
                    name_checked: None,
                    pane: owner.pane.into(),
                    agent: session.agent,
                    log: usage::Log::default(),
                });
                t.pane = owner.pane.into();
            }
        }
        for (path, t) in &mut self.logs {
            if !included(&t.pane) {
                continue;
            }
            // Read once more after exit to pick up the final usage record.
            let live = active.contains(path);
            if (t.live || live) && t.log.refresh(path).is_err() {
                self.empty = "Cannot read the session log.";
            }
            if live
                && t.agent == discover::Agent::Codex
                && t.name_checked
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(10))
            {
                t.name = discover::session_name(path);
                t.name_checked = Some(Instant::now());
            }
            t.live = live;
            if t.log.tokens == usage::Tokens::default() {
                continue;
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let id = stem.rsplit('-').next().unwrap_or_default();
            let short: String = id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(6)
                .collect();
            let mut name = format!("{} · {short}", t.agent.name());
            if let Some(title) = t.name.as_ref().or(t.log.title.as_ref()) {
                name.push_str("  ");
                name.push_str(title);
            }
            sessions.push(Session {
                pane: t.pane.clone(),
                name,
                model: t.log.model.clone(),
                micros: t.log.micros.map(|m| m.round() as u64),
                estimated: true,
                input: t.log.tokens.input,
                output: t.log.tokens.output,
            });
        }
        sessions.sort_by(|a, b| b.micros.cmp(&a.micros).then_with(|| a.name.cmp(&b.name)));
        let total = sessions
            .iter()
            .filter_map(|s| s.micros)
            .fold(0, u64::saturating_add);
        let partial = sessions.iter().any(|s| s.micros.is_none());
        let estimated = sessions.iter().any(|s| s.estimated);
        self.total = if partial && total == 0 {
            "Unpriced".into()
        } else if partial {
            format!("{} priced", usd(total))
        } else if estimated {
            format!("≈ {}", usd(total))
        } else {
            usd(total)
        };
        self.metric = if partial || total == 0 {
            "Token share"
        } else {
            "Cost share"
        };
        // Compare exact counts before rounding them for display.
        if self.previous != sessions {
            let sources = changed_sources(&self.previous, &sessions);
            if !sources.is_empty()
                && let Ok(id) = std::env::var("RATSPACE_PANE")
            {
                let _ = workspace::call("component.received", &json!({"id":id, "sources":sources}));
            }
            self.previous = sessions;
        }
        self.slices.clear();
        Ok(self
            .previous
            .iter()
            .enumerate()
            .map(|(i, s)| {
                self.slices.push(if partial || total == 0 {
                    s.input.saturating_add(s.output) as f64
                } else {
                    s.micros.unwrap_or_default() as f64
                });
                Row {
                    time: None,
                    review: None,
                    key: format!("{}/{}", s.pane, s.name),
                    target: s.pane.clone(),
                    color: PALETTE[i % PALETTE.len()],
                    label: s.name.clone(),
                    value: match s.micros {
                        None => "Unpriced".into(),
                        Some(n) if s.estimated => format!("≈ {}", usd(n)),
                        Some(n) => usd(n),
                    },
                    detail: format!("↑ {}  ↓ {}  {}", tokens(s.input), tokens(s.output), s.model),
                }
            })
            .collect())
    }

    pub fn chart(&self, buf: &mut Buffer, rows: &[Row]) -> u16 {
        let area = buf.area;
        if area.height < 4 {
            return 0;
        }
        if area.height < 10 || area.width < 28 {
            Line::from(format!(" Total  {}", self.total))
                .fg(GREEN)
                .render(Rect::new(0, 1, area.width, 1), buf);
            return 1;
        }
        let h = (area.height / 3).clamp(4, 9);
        let slices = rows
            .iter()
            .zip(&self.slices)
            .filter(|(_, n)| **n > 0.)
            .map(|(row, n)| PieSlice::new(row.label.as_str(), *n, row.color))
            .collect::<Vec<_>>();
        let w = (h * 2 + 2).min(area.width / 2);
        if !slices.is_empty() {
            PieChart::new(slices)
                .show_legend(false)
                .show_percentages(false)
                .high_resolution(true)
                .pie_char('●')
                .style(Style::default().bg(PANEL))
                .render(Rect::new(1, 1, w, h), buf);
        }
        let x = w + 2;
        let y = h / 2;
        let text = |line| Rect::new(x, line, area.width.saturating_sub(x), 1);
        Line::from(self.metric).fg(MUTED).render(text(y), buf);
        Line::from(self.total.as_str())
            .bold()
            .fg(GREEN)
            .render(text(y + 1), buf);
        Line::from(format!(
            "{} session{}",
            rows.len(),
            if rows.len() == 1 { "" } else { "s" }
        ))
        .fg(MUTED)
        .render(text(y + 2), buf);
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_compact_without_losing_small_totals() {
        for (n, expected) in [
            (0, "0"),
            (123, "123"),
            (1234, "1.23K"),
            (999_999, "1M"),
            (5_025_802, "5.03M"),
            (2_322_216_455, "2.32B"),
        ] {
            assert_eq!(tokens(n), expected);
        }
    }

    #[test]
    fn only_usage_changes_light_up_the_corresponding_connection() {
        let session = |pane: &str, input| Session {
            pane: pane.into(),
            name: "test".into(),
            model: "test".into(),
            micros: None,
            estimated: false,
            input,
            output: 0,
        };
        let before = [session("pane-1", 1_000_000), session("pane-2", 200)];
        let mut after = [session("pane-2", 200), session("pane-1", 1_000_000)];
        assert!(changed_sources(&before, &after).is_empty());
        after[1].input += 1;
        assert_eq!(
            changed_sources(&before, &after)
                .into_iter()
                .collect::<Vec<_>>(),
            ["pane-1"]
        );
    }
}
