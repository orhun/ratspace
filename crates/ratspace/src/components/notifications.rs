//! Desktop notifications, agent requests and program reports.
mod filter;
mod list;
pub(super) use list::draw_row;
mod review;
mod settings;
use super::monitor::{BLUE, GREEN, MUTED, Row, Snapshot};
use crate::{notifications::appearance::Kind as MessageKind, terminal::status::State};
use filter::Choice;
pub(super) use filter::Filter;
use ratspace_component::prelude::*;
pub(super) use review::{Kind, Review};
pub(super) use settings::Settings;

/// Build the session inbox entry once, even when several panels follow a source.
/// PTY alerts already have their own focus and duplicate suppression rules.
pub(crate) fn signal_notice(
    source: &crate::multiplexer::Pane,
    port: &str,
    data: &serde_json::Value,
) -> Option<crate::notifications::Notification> {
    use crate::notifications::{Notification, clean};

    source.data_scope()?;
    let component = source.component_name()?;
    if port == super::automation::CHANGED.name() {
        let files = data.as_array()?;
        let file = std::path::Path::new(files.last()?.as_str()?)
            .file_name()?
            .to_str()?;
        let body = match files.len() {
            1 => file.to_owned(),
            count => format!("{file} and {} more", count - 1),
        };
        return Some(Notification {
            app: clean(
                if component == "watcher" {
                    "Watcher"
                } else {
                    component
                },
                80,
            ),
            summary: "Files changed".into(),
            body: clean(&body, 1024),
            kind: MessageKind::Message,
            ..Default::default()
        });
    }
    let report: crate::terminal::status::Report = serde::Deserialize::deserialize(data).ok()?;
    report.validate().ok()?;
    if !matches!(report.state, State::Done | State::Error | State::Blocked) {
        return None;
    }
    // Each batch already emits changed, even on repeated saves of the same file.
    if component == "watcher" && report.state == State::Done {
        return None;
    }
    Some(Notification::program(report, component))
}

fn timestamp(time: Option<i64>, today: chrono::NaiveDate) -> Option<String> {
    let utc = chrono::DateTime::from_timestamp(time?, 0)?;
    let local = utc.with_timezone(&chrono::Local);
    let format = if local.date_naive() == today {
        "%H:%M"
    } else {
        "%d %b %H:%M"
    };
    Some(local.format(format).to_string())
}

#[derive(serde::Deserialize)]
pub(super) struct Inbox {
    pub muted: bool,
    pub notices: Vec<crate::notifications::Notification>,
}

pub(super) fn rows(
    snapshot: &Snapshot,
    notices: Vec<crate::notifications::Notification>,
    scope: Scope,
    filter: &mut Filter,
    inputs: &[workspace::Input],
) -> anyhow::Result<Vec<Row>> {
    let today = chrono::Local::now().date_naive();
    let mut rows = ordered_rows(snapshot, notices, scope, filter, inputs, today);
    // Keep requests and active reports above the bounded, newest-first journal.
    if let Ok(serde_json::Value::Array(entries)) =
        workspace::call("timeline.list", &serde_json::json!({}))
    {
        for event in entries {
            let Some(id) = event["pane"].as_str() else {
                continue;
            };
            if !snapshot.panes.iter().any(|pane| pane.id == id) {
                continue;
            }
            let label = event["label"].as_str().unwrap_or_default();
            let detail = event["detail"].as_str().unwrap_or_default();
            if !matches!(
                label,
                "Window opened"
                    | "Window closed"
                    | "Component opened"
                    | "Terminal opened"
                    | "Terminal closed"
                    | "Command started"
                    | "Command exited"
            ) {
                continue;
            }
            let title = snapshot.title(id);
            if !filter.include(Choice::Events, title, false) {
                continue;
            }
            rows.push(Row {
                time: timestamp(event["time"].as_i64(), today),
                review: None,
                key: format!("event-{}", event["sequence"]),
                target: id.into(),
                color: MUTED,
                label: title.to_owned(),
                detail: if detail.starts_with("app-") {
                    String::new()
                } else {
                    detail.into()
                },
                value: label.into(),
            });
        }
    }
    Ok(rows)
}

fn ordered_rows(
    snapshot: &Snapshot,
    notices: Vec<crate::notifications::Notification>,
    scope: Scope,
    filter: &mut Filter,
    inputs: &[workspace::Input],
    today: chrono::NaiveDate,
) -> Vec<Row> {
    filter.reset_counts();
    let mut rows = Vec::new();
    let mut reports = Vec::new();
    for pane in &snapshot.panes {
        if let Some(approval) = &pane.approval
            && filter.include(Choice::Approvals, snapshot.title(&pane.id), true)
        {
            rows.push(Row {
                time: None,
                key: format!("approval-{}-{}", pane.id, approval.request),
                target: pane.id.clone(),
                review: Some(Kind::Approval(approval.request)),
                label: format!("{} · Approval", snapshot.title(&pane.id)),
                value: "↵ Review".into(),
                color: Color::Rgb(229, 190, 114),
                detail: approval.question.clone(),
            });
        }
        let app = snapshot.app(pane);
        for report in &pane.statuses {
            reports.push((pane, app, report));
        }
    }
    let approvals = rows.len();
    // The host keeps receiving desktop messages even with no component open.
    // IDs increase on arrival and survive replacements. Advance even for
    // hidden messages so changing filters or scope never replays history.
    let previous = filter.newest_id;
    let newest = notices.iter().map(|n| n.id).max().unwrap_or_default();
    filter.newest_id = Some(previous.unwrap_or_default().max(newest));
    for notice in notices {
        let origin = snapshot
            .panes
            .iter()
            .find(|pane| Some(&pane.id) == notice.pane.as_ref());
        if scope == Scope::Pane && origin.is_none() {
            // One shared notification can belong to several linked inboxes.
            let from_widget = notice.app == "Ratspace"
                && notice
                    .summary
                    .strip_prefix("Spacebar · ")
                    .is_some_and(|name| {
                        inputs
                            .iter()
                            .any(|i| i.id.strip_prefix("spacebar:") == Some(name))
                    });
            if !from_widget {
                continue;
            }
        }
        if !filter.include(
            Choice::Messages,
            &notice.app,
            notice.urgent || matches!(notice.kind, MessageKind::Alert | MessageKind::Warning),
        ) {
            continue;
        }
        // A Runner's script or completion alert must not start itself.
        // Only accept Runner messages from explicitly connected inputs.
        if previous.is_some_and(|id| notice.id > id)
            && !notice.expired
            && (scope == Scope::Pane
                || origin.is_none_or(|pane| {
                    pane.component.as_deref() != Some("runner")
                        || inputs.iter().any(|i| i.id == pane.id)
                }))
        {
            let _ = super::automation::NOTIFICATION.send(&());
        }
        let target = snapshot
            .apps
            .iter()
            .find(|app| Some(&app.id) == notice.window.as_ref())
            .map(|app| app.id.clone())
            .or_else(|| notice.pane.clone().filter(|_| origin.is_some()))
            .unwrap_or_default();
        // A terminal report already has a short status. Keep it separate
        // from the program and host so the two never truncate each other.
        let (label, value) = if notice.pane.is_some()
            && notice.window.is_none()
            && notice.actions.is_empty()
            && matches!(
                notice.summary.as_str(),
                "Task finished" | "Task failed" | "Needs attention"
            ) {
            (notice.app, notice.summary)
        } else {
            let label = if notice.summary.is_empty() {
                notice.app
            } else {
                format!("{} · {}", notice.app, notice.summary)
            };
            let value = if notice.expired {
                "History"
            } else if notice.actions.is_empty() {
                "↵ Read"
            } else {
                "↵ Actions"
            };
            (label, value.to_owned())
        };
        rows.push(Row {
            time: timestamp(notice.time, today),
            key: format!("desktop-{}-{}", notice.id, notice.revision),
            target,
            color: if notice.expired {
                MUTED
            } else {
                notice.kind.color()
            },
            label,
            detail: notice.body,
            value,
            review: Some(Kind::Desktop {
                id: notice.id,
                revision: notice.revision,
                actions: notice.actions,
            }),
        });
    }
    let desktop = rows.len() - approvals;
    reports.sort_by_key(|(_, _, report)| std::cmp::Reverse(report.priority()));
    let mut urgent = 0;
    for (pane, app, report) in reports {
        let color = match report.state {
            State::Blocked => Color::Rgb(229, 190, 114),
            State::Error => Color::Rgb(234, 148, 151),
            State::Working => BLUE,
            State::Done => GREEN,
            State::Idle => MUTED,
            State::Clear => continue,
        };
        let pane_title = snapshot.title(&pane.id);
        let name = report
            .app
            .as_deref()
            .or_else(|| app.and_then(|a| a.app_id.as_deref()));
        // The last result is also retained as live state. Prefer the clickable
        // inbox entry when it is already visible in this filter.
        if pane.component.is_some()
            && matches!(report.state, State::Done | State::Error | State::Blocked)
            && rows[approvals..approvals + desktop].iter().any(|entry| {
                entry.target == pane.id
                    && (report.message.as_deref() == Some(&entry.detail)
                        || (name == Some("Watcher")
                            && report.state == State::Done
                            && entry.label.ends_with(" · Files changed")))
            })
        {
            continue;
        }
        let attention = matches!(report.state, State::Blocked | State::Error);
        if !filter.include(Choice::Reports, name.unwrap_or(pane_title), attention) {
            continue;
        }
        urgent += usize::from(attention);
        let state = report.label();
        let task = report.title.as_deref().or(report.id.as_deref());
        let label = match (name, task) {
            (Some(app), Some(task)) => format!("{app} · {task}"),
            (Some(app), None) if pane_title.split(" · ").any(|s| s.eq_ignore_ascii_case(app)) => {
                pane_title.to_owned()
            }
            (Some(s), _) | (_, Some(s)) => s.to_owned(),
            _ => pane_title.to_owned(),
        }
        .replace(char::is_control, "");
        let mut detail = report.message.clone().unwrap_or_default();
        if scope == Scope::Workspace && label != pane_title {
            detail = format!("{pane_title}  {detail}");
        }
        rows.push(Row {
            time: None,
            review: None,
            key: format!("{}:{}", pane.id, report.id.as_deref().unwrap_or_default()),
            target: app.map_or(&pane.id, |a| &a.id).clone(),
            color,
            label,
            detail,
            value: report
                .progress
                .map_or_else(|| state.to_owned(), |p| format!("{state} {p}%")),
        });
    }
    // Put actionable items ahead of desktop history, preserving order in each group.
    rows[approvals..approvals + desktop + urgent].rotate_right(urgent);
    rows
}

#[derive(serde::Deserialize)]
pub(super) struct Approval {
    request: u64,
    question: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn notification_times_are_local_and_include_dates_for_older_entries() {
        let local = chrono::Local::now();
        let today = local.date_naive();
        let stamp = Some(local.timestamp());
        assert_eq!(
            timestamp(stamp, today).unwrap(),
            local.format("%H:%M").to_string()
        );
        assert_eq!(
            timestamp(stamp, today.succ_opt().unwrap()).unwrap(),
            local.format("%d %b %H:%M").to_string()
        );
        assert_eq!(timestamp(None, today), None);
    }

    #[test]
    fn a_named_remote_pane_already_identifies_its_program() {
        let snapshot = serde_json::from_value(json!({
            "panes":[{"id":"pane-1","title":"bee:work · Codex · Fix search",
                "statuses":[{"app":"codex","state":"working","message":"Testing"}]}],
            "apps":[]
        }))
        .unwrap();
        let rows = ordered_rows(
            &snapshot,
            vec![],
            Scope::Workspace,
            &mut Filter::default(),
            &[],
            chrono::Local::now().date_naive(),
        );
        assert_eq!(rows[0].label, "bee:work · Codex · Fix search");
        assert_eq!(rows[0].detail, "Testing");
    }

    #[test]
    fn prioritizes_attention_and_keeps_each_task_linked_to_its_owner() {
        let snapshot = serde_json::from_value(json!({
            "panes":[
                {"id":"pane-1","statuses":[{"state":"done"},{"state":"working","app":"ci","id":"build/test","progress":68}]},
                {"id":"pane-2","statuses":[{"state":"error"},{"state":"blocked","message":"Approve?"}]}
            ],
            "apps":[{"id":"app-3","pane":"pane-2","frontmost":true,"app_id":"Firefox"}]
        })).unwrap();
        let rows = ordered_rows(
            &snapshot,
            vec![],
            Scope::Workspace,
            &mut Filter::default(),
            &[],
            chrono::Local::now().date_naive(),
        );
        assert_eq!(rows[0].target, "app-3");
        assert_eq!(rows[0].label, "Firefox");
        assert!(rows[0].detail.contains("Approve?"));
        assert_eq!(rows[1].value, "Error");
        assert_eq!(rows[2].value, "Working 68%");
        assert_eq!(rows[2].label, "ci · build/test");
        assert_eq!(rows[2].target, "pane-1");
        assert_eq!(rows[3].value, "Done");
    }
}
