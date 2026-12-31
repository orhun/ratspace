//! Clipboard history methods. Entries carry previews, never the full text.
use std::sync::Arc;

use serde_json::{Value, json};

use crate::{
    api::{Request, Response, RpcError},
    compositor::state::clipboard::{Preview, SharedHistory},
};

fn entry(preview: &Preview) -> Value {
    json!({
        "id": format!("clip-{}", preview.id),
        "text": preview.text,
        "lines": preview.lines,
    })
}

fn entry_id(request: &Request) -> Result<i64, RpcError> {
    i64::try_from(request.numeric_id("clip")?).map_err(|_| RpcError::invalid("invalid clip id"))
}

pub(super) fn handle(request: Request, history: &SharedHistory) -> Response {
    let result = match request.method.as_str() {
        "clipboard.list" => list(history, request.params.get("if_revision")),
        _ => delete(&request, history),
    };
    match result {
        Ok(value) => Response::success(request.id, value),
        Err(error) => Response::error(request.id, error.code, error.message),
    }
}

fn list(history: &SharedHistory, since: Option<&Value>) -> Result<Value, RpcError> {
    let history = history.lock().unwrap();
    // Read the revision first so a concurrent copy can never be missed.
    let revision = since.map(|_| history.revision()).transpose()?;
    if let Some(revision) = revision
        && since == Some(&json!(revision))
    {
        return Ok(Value::Null);
    }
    let previews = history.list()?;
    drop(history);
    let entries: Value = previews.iter().map(entry).collect();
    Ok(match revision {
        Some(revision) => {
            let mut result = json!({"revision": revision});
            result["entries"] = entries;
            result
        }
        None => entries,
    })
}

fn delete(request: &Request, history: &SharedHistory) -> Result<Value, RpcError> {
    let id = entry_id(request)?;
    let deleted = history.lock().unwrap().delete(id)?;
    if !deleted {
        return Err(RpcError::not_found("clipboard entry"));
    }
    Ok(json!({"deleted": true}))
}

pub(super) fn text(request: &Request, history: &SharedHistory) -> Result<Arc<str>, RpcError> {
    let id = entry_id(request)?;
    let text = history.lock().unwrap().get(id)?;
    text.ok_or_else(|| RpcError::not_found("clipboard entry"))
}

pub(super) fn set_limit(history: &SharedHistory, max_entries: usize) -> Result<(), RpcError> {
    let saved = history.lock().unwrap().set_max_entries(max_entries);
    saved.map_err(|error| {
        RpcError::new(
            -32000,
            format!("config reloaded, but the clipboard history limit was not saved: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_has_a_prefixed_id_and_its_preview() {
        let preview = Preview {
            id: 7,
            text: "one\ntwo".into(),
            lines: 2,
        };
        assert_eq!(
            entry(&preview),
            json!({"id": "clip-7", "text": "one\ntwo", "lines": 2})
        );
    }

    #[test]
    fn entry_id_accepts_only_ids_from_the_list() {
        let parse = |id: &str| {
            entry_id(&Request {
                jsonrpc: "2.0".into(),
                id: json!(1),
                method: "clipboard.select".into(),
                params: json!({"id": id}),
            })
        };
        assert_eq!(parse("clip-7").unwrap(), 7);
        for id in [
            "7",
            "pane-7",
            "clip-0",
            "clip--7",
            "clip-9223372036854775808",
        ] {
            assert_eq!(parse(id).unwrap_err().code, -32602, "{id}");
        }
    }
}
