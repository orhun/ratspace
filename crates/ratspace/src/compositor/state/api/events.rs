//! Coalesce workspace changes for connected subscribers.
use super::{Request, Response, State, Subscriber, WorkspaceApi};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

impl State {
    pub(super) fn api_subscribe(&mut self, request: Request, subscriber: Subscriber) -> Response {
        self.api.prune();
        self.prune_approvals();
        if self.api.approvals.len() + self.api.subscribers.len() + self.api.ports.prune_watchers()
            >= 8
        {
            return Response::error(request.id, -32000, "too many event subscribers");
        }
        if matches!(
            request.method.as_str(),
            "component.watch" | "approval.request"
        ) {
            let result = if request.method == "approval.request" {
                self.ask(&request, subscriber)
            } else {
                self.watch_port(&request, subscriber)
            };
            return match result {
                Ok(value) => Response::success(request.id, value),
                Err(error) => Response::error(request.id, error.code, error.message),
            };
        }
        let snapshot = match self.api_snapshot(None) {
            Ok(snapshot) => snapshot,
            Err(error) => return Response::error(request.id, -32000, error.to_string()),
        };
        // Flush pending changes to existing subscribers before establishing the new baseline.
        self.api.publish(snapshot);
        self.api.subscribers.push(subscriber);
        Response::success(
            request.id,
            json!({
                "sequence": self.api.sequence, "workspace": self.api.last_workspace()
            }),
        )
    }

    /// Return the end of the coalescing window so the final change is delivered
    /// even if no more events arrive. Idle subscribers need no recurring timer.
    pub(in crate::compositor) fn publish_api_events(&mut self) -> Option<Instant> {
        self.prune_approvals();
        if self.api.subscribers.is_empty() {
            return None;
        }
        if let Some(last) = self.api.last_check {
            let due = last + Duration::from_millis(50);
            if Instant::now() < due {
                return Some(due);
            }
        }
        self.api.prune();
        if !self.api.subscribers.is_empty()
            && let Ok(snapshot) = self.api_snapshot(None)
        {
            self.api.publish(snapshot);
            if self.api.subscribers.is_empty() {
                self.api.last_event = None;
            }
        }
        None
    }
}

impl WorkspaceApi {
    fn prune(&mut self) {
        self.subscribers.retain(Subscriber::connected);
        if self.subscribers.is_empty() {
            self.last_event = None;
        }
    }

    fn last_workspace(&self) -> Option<&Value> {
        self.last_event
            .as_ref()
            .map(|event| &event["params"]["workspace"])
    }

    fn publish(&mut self, snapshot: Value) {
        self.last_check = Some(Instant::now());
        let changes = if let Some(previous) = self.last_workspace() {
            if previous == &snapshot {
                return;
            }
            let changes = workspace_changes(previous, &snapshot);
            self.sequence += 1;
            changes
        } else {
            // The first subscription establishes a baseline without an event.
            Vec::new()
        };

        // Move the tree into the queued event and share it with the next
        // comparison. Serializing it through json! would copy every pane.
        let mut event = json!({"jsonrpc": "2.0", "method": "event", "params": {
            "sequence": self.sequence, "type": "workspace.changed"
        }});
        event["params"]["workspace"] = snapshot;
        event["params"]["changes"] = Value::Array(changes);
        let event = Arc::new(event);
        self.subscribers
            .retain(|subscriber| subscriber.send(event.clone()));
        self.last_event = Some(event);
    }
}

fn workspace_changes(previous: &Value, current: &Value) -> Vec<Value> {
    let mut changes = Vec::new();
    if previous["session"] != current["session"] {
        changes.push(json!({"kind":"workspace","change":"updated","fields":["session"]}));
    }
    if previous["output"] != current["output"] {
        changes.push(json!({"kind":"workspace","change":"updated","fields":["output"]}));
    }
    if previous["mode"] != current["mode"] {
        changes.push(json!({"kind": "workspace", "change": "updated", "fields": ["mode"]}));
    }
    for (key, kind) in [("tabs", "tab"), ("panes", "pane"), ("apps", "app")] {
        if previous[key] == current[key] {
            continue;
        }
        let old = previous[key]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let new = current[key]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let old_by_id: rustc_hash::FxHashMap<_, _> = old
            .iter()
            .filter_map(|item| Some((item["id"].as_str()?, item)))
            .collect();
        let new_by_id: rustc_hash::FxHashMap<_, _> = new
            .iter()
            .filter_map(|item| Some((item["id"].as_str()?, item)))
            .collect();
        for item in old {
            if let Some(id) = item["id"].as_str()
                && !new_by_id.contains_key(id)
            {
                changes.push(json!({"kind": kind, "id": id, "change": "removed"}));
            }
        }
        for item in new {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            if let Some(old_item) = old_by_id.get(id) {
                if *old_item == item {
                    continue;
                }
                // Optional fields such as collapsed and compact disappear
                // entirely when the pane expands or its summary is cleared.
                let (Some(before), Some(after)) = (old_item.as_object(), item.as_object()) else {
                    continue;
                };
                let fields: Vec<_> = after
                    .iter()
                    .filter_map(|(key, value)| (before.get(key) != Some(value)).then_some(key))
                    .chain(before.keys().filter(|key| !after.contains_key(*key)))
                    .collect();
                if !fields.is_empty() {
                    changes.push(
                        json!({"kind": kind, "id": id, "change": "updated", "fields": fields}),
                    );
                }
            } else {
                changes.push(json!({"kind": kind, "id": id, "change": "added"}));
            }
        }
    }
    changes
}

#[test]
fn expanding_a_component_reports_removed_fields() {
    let before = json!({"panes":[
        {"id":"pane-1","collapsed":true,"compact":"4 files"},
        {"id":"pane-2","title":"unchanged"}
    ]});
    let after = json!({"panes":[{"id":"pane-1"},{"id":"pane-2","title":"unchanged"}]});
    let changes = workspace_changes(&before, &after);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["id"], "pane-1");
    assert_eq!(changes[0]["change"], "updated");
    let fields = changes[0]["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 2);
    assert!(fields.contains(&json!("collapsed")));
    assert!(fields.contains(&json!("compact")));
}

#[test]
fn unchanged_workspace_reuses_the_event_and_sequence() {
    let mut api = WorkspaceApi::default();
    let snapshot = json!({"mode":"space","panes":[{"id":"pane-1"}]});
    api.publish(snapshot.clone());
    let first = api.last_event.clone().unwrap();
    api.publish(snapshot.clone());
    assert!(Arc::ptr_eq(&first, api.last_event.as_ref().unwrap()));
    assert_eq!(api.sequence, 0);
    api.publish(json!({"mode":"space","panes":[]}));
    assert_eq!(api.sequence, 1);
    assert_eq!(first["params"]["workspace"], snapshot);
    let params = &api.last_event.as_ref().unwrap()["params"];
    assert_eq!(params["changes"][0]["change"], "removed");
    assert_eq!(params["workspace"]["panes"], json!([]));
}
