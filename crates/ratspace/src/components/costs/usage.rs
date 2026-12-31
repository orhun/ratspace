//! Only the Costs process reads local JSONL files. Keep aggregate usage, never prompt text.
use rustc_hash::FxHashMap;
use serde_json::Value;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::Path,
};

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub(super) struct Tokens {
    pub input: u64,
    pub read: u64,
    pub write: u64,
    pub output: u64,
}

impl Tokens {
    pub fn all_input(self) -> u64 {
        self.input
            .saturating_add(self.read)
            .saturating_add(self.write)
    }

    // A replayed or older snapshot cannot lower our high water mark.
    fn delta(self, previous: &mut Self) -> Self {
        let diff = |n: u64, old: &mut u64| {
            let delta = n.saturating_sub(*old);
            *old = (*old).max(n);
            delta
        };
        Self {
            input: diff(self.input, &mut previous.input),
            read: diff(self.read, &mut previous.read),
            write: diff(self.write, &mut previous.write),
            output: diff(self.output, &mut previous.output),
        }
    }

    fn codex(usage: &Value) -> Option<Self> {
        Some(Self {
            input: usage["input_tokens"].as_u64()?,
            read: usage["cached_input_tokens"].as_u64().unwrap_or_default(),
            write: usage["cache_write_input_tokens"]
                .as_u64()
                .unwrap_or_default(),
            output: usage["output_tokens"].as_u64().unwrap_or_default(),
        })
    }

    fn price(self, model: &str, request_input: u64) -> Option<f64> {
        // Standard USD per million tokens from models.dev/api.json, 2026-12-30.
        // Multiplying by raw counts gives microdollars. Ignore dated snapshot suffixes.
        let model = model
            .strip_suffix("-20251001")
            .or_else(|| model.strip_suffix("-20251101"))
            .unwrap_or(model);
        let (input, read, write, output) = match model {
            "gpt-5.1" => (1.25, 0.125, 1.25, 10.),
            "gpt-5.2" | "gpt-5.3-codex" => (1.75, 0.175, 1.75, 14.),
            "gpt-5.4" => (2.5, 0.25, 2.5, 15.),
            "gpt-5.4-mini" => (0.75, 0.075, 0.75, 4.5),
            "gpt-5.4-nano" => (0.2, 0.02, 0.2, 1.25),
            "gpt-5.5" | "gpt-5.6" | "gpt-5.6-sol" => (5., 0.5, 6.25, 30.),
            "gpt-5.6-luna" => (0.2, 0.02, 0.25, 1.2),
            "gpt-5.6-terra" => (2., 0.2, 2.5, 12.),
            "gpt-6-sol" => (2., 0.2, 2.5, 10.),
            "gpt-6-luna" => (0.1, 0.01, 0.125, 0.5),
            "gpt-6-astra" => (10., 1., 12.5, 50.),
            "gpt-6.1-sol" | "gpt-6.2-sol" => (2., 0.1, 2.5, 10.),
            "gpt-6.1-terra" => (1., 0.05, 1.25, 5.),
            "gpt-6.2-astra" | "gpt-6.3-astra" => (8., 0.4, 10., 40.),
            "claude-sonnet-4-6" => (3., 0.3, 3.75, 15.),
            "claude-haiku-4-5" => (1., 0.1, 1.25, 5.),
            "claude-opus-4-5" | "claude-opus-4-6" | "claude-opus-4-7" | "claude-opus-4-8"
            | "claude-opus-5" => (5., 0.5, 6.25, 25.),
            "claude-opus-5-5" | "claude-opus-5-6" => (4., 0.2, 5., 20.),
            "claude-haiku-5-5" => (0.1, 0.01, 0.125, 0.5),
            "claude-sonnet-5" => (2., 0.2, 2.5, 10.),
            "claude-sonnet-5-5" | "claude-sonnet-5-6" => (2., 0.1, 2.5, 10.),
            "claude-fable-5" => (10., 1., 12.5, 50.),
            "claude-fable-5-1" => (10., 0.25, 12.5, 50.),
            "claude-fable-5-2" => (8., 0.2, 10., 40.),
            _ => return None,
        };
        // Context tiers apply to one request including cache hits, never the thread total.
        let prompt =
            self.input as f64 * input + self.read as f64 * read + self.write as f64 * write;
        let completion = self.output as f64 * output;
        let extended = matches!(model, "gpt-5.4" | "gpt-5.5")
            || model.starts_with("gpt-5.6")
            || model.starts_with("gpt-6");
        Some(if extended && request_input > 272_000 {
            prompt * 2. + completion * 1.5
        } else if model == "claude-haiku-5-5" && request_input > 100_000 {
            (prompt + completion) * 5.
        } else {
            prompt + completion
        })
    }
}

#[derive(Default)]
pub(super) struct Log {
    identity: (u64, u64),
    offset: u64,
    messages: FxHashMap<String, Tokens>,
    previous: Option<Tokens>,
    thread_id: Option<String>,
    forked: bool,
    thread_totals: bool,
    pub model: String,
    pub title: Option<String>,
    pub tokens: Tokens,
    pub micros: Option<f64>,
}

// Codex puts the record type first, before potentially megabytes of
// history. A compacted record can contain copies of earlier usage records.
fn relevant(line: &[u8]) -> bool {
    let head = &line[..line.len().min(256)];
    let has = |needle: &[u8]| memchr::memmem::find(head, needle).is_some();
    has(br#""custom-title""#)
        || has(br#""thread_name_updated""#)
        || has(br#""session_meta""#)
        || has(br#""token_usage_record""#)
        || has(br#""token_count""#)
        || has(br#""turn_context""#)
        || (!has(br#""payload""#) && memchr::memmem::find(line, br#""usage""#).is_some())
}

impl Log {
    pub fn refresh(&mut self, path: &Path) -> io::Result<()> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        let identity = (meta.dev(), meta.ino());
        if self.identity != identity || meta.len() < self.offset {
            *self = Self {
                identity,
                micros: Some(0.),
                ..Self::default()
            };
        }
        if meta.len() == self.offset || !meta.is_file() {
            return Ok(());
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        // Skip oversized records such as embedded images without allocating their full size.
        loop {
            line.clear();
            let mut size = (&mut reader).take(4 << 20).read_until(b'\n', &mut line)?;
            if size == 0 {
                break;
            }
            if !line.ends_with(b"\n") {
                if size < 4 << 20 {
                    break;
                }
                size += reader.skip_until(b'\n')?;
            } else if relevant(&line)
                && let Ok(event) = serde_json::from_slice::<Value>(&line)
            {
                self.record(&event);
            }
            self.offset += size as u64;
        }
        Ok(())
    }

    fn codex_delta(&mut self, total: &Value, request: &Value) -> (Tokens, u64) {
        let Some(current) = Tokens::codex(total) else {
            return (Tokens::default(), 0);
        };
        let request = Tokens::codex(request);
        // A fork can start with billions of inherited tokens. Its first total is
        // a baseline. Only the accompanying response belongs to this log.
        let delta = match &mut self.previous {
            Some(previous) => current.delta(previous),
            None => {
                self.previous = Some(current);
                if self.forked {
                    request.unwrap_or_default()
                } else {
                    current
                }
            }
        };
        // Codex includes cache reads and writes in input_tokens.
        let tokens = Tokens {
            input: delta
                .input
                .saturating_sub(delta.read)
                .saturating_sub(delta.write),
            ..delta
        };
        let request_input = request
            .filter(|r| r.input == delta.input)
            .map_or(0, |r| r.input);
        (tokens, request_input)
    }

    fn record(&mut self, event: &Value) {
        let p = &event["payload"];
        let title = match event["type"].as_str() {
            Some("custom-title") => event["customTitle"].as_str(),
            Some("session_meta") => {
                // Forks can include another copy of their parent's metadata.
                // Subagents share session_id, but each has a unique thread id.
                if self.thread_id.is_none() {
                    self.thread_id = p["id"].as_str().map(str::to_owned);
                    self.forked = p["forked_from_id"].is_string()
                        || p["history_base"]["thread_id"].is_string();
                } else if self.thread_id.as_deref() != p["id"].as_str() {
                    return;
                }
                p["name"].as_str()
            }
            Some("event_msg") if p["type"] == "thread_name_updated" => p["thread_name"].as_str(),
            _ => None,
        };
        if let Some(title) = title.filter(|t| !t.trim().is_empty()) {
            self.title = Some(title.chars().filter(|c| !c.is_control()).take(96).collect());
        }
        let (tokens, request_input) = match event["type"].as_str() {
            Some("turn_context") => {
                if let Some(model) = p["model"].as_str() {
                    self.model = model.to_owned();
                }
                return;
            }
            // New Codex emits both thread totals and a separate token_count
            // stream. They can diverge after resuming. Never add both.
            Some("token_usage_record") if p["thread_token_usage"]["input_tokens"].is_u64() => {
                // Ignore the matching legacy event even for a copied parent record.
                self.thread_totals = true;
                if let (Some(own), Some(record)) =
                    (self.thread_id.as_deref(), p["thread_id"].as_str())
                    && own != record
                {
                    return;
                }
                self.codex_delta(&p["thread_token_usage"], &p["usage"])
            }
            Some("event_msg") if !self.thread_totals && p["type"] == "token_count" => self
                .codex_delta(
                    &p["info"]["total_token_usage"],
                    &p["info"]["last_token_usage"],
                ),
            Some("assistant") => {
                let m = &event["message"];
                let t = &m["usage"];
                if !t.is_object() || m["model"] == "<synthetic>" {
                    return;
                }
                self.model = m["model"].as_str().unwrap_or_default().to_owned();
                let mut usage = Tokens {
                    input: t["input_tokens"].as_u64().unwrap_or_default(),
                    read: t["cache_read_input_tokens"].as_u64().unwrap_or_default(),
                    write: t["cache_creation_input_tokens"]
                        .as_u64()
                        .unwrap_or_default(),
                    output: t["output_tokens"].as_u64().unwrap_or_default(),
                };
                if let Some(id) = m["id"].as_str() {
                    // Streaming updates for the same message can increase the output count.
                    let previous = self.messages.entry(id.to_owned()).or_default();
                    usage = usage.delta(previous);
                    (usage, previous.all_input())
                } else {
                    (usage, usage.all_input())
                }
            }
            _ => return,
        };
        if tokens == Tokens::default() {
            return;
        }
        self.micros = self
            .micros
            .zip(tokens.price(&self.model, request_input))
            .map(|(a, b)| a + b);
        self.tokens.input = self.tokens.input.saturating_add(tokens.all_input());
        self.tokens.output = self.tokens.output.saturating_add(tokens.output);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn fork_counts_only_its_own_responses_across_refreshes() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        let mut log = Log::default();
        let response = |thread, input, cached, output| {
            json!({
                "type":"token_usage_record", "payload":{
                    "thread_id":thread, "session_id":"parent",
                    "usage":{"input_tokens":100, "cached_input_tokens":40,"output_tokens":10},
                    "thread_token_usage":{"input_tokens":input, "cached_input_tokens":cached,"output_tokens":output}
                }
            })
        };
        for event in [
            json!({"type":"session_meta","payload":{"id":"child","forked_from_id":"parent"}}),
            json!({"type":"session_meta","payload":{"id":"parent"}}),
            json!({"type":"turn_context","payload":{"model":"gpt-5.4"}}),
            response("parent", 1_000_000, 900_000, 10_000),
            json!({"type":"event_msg","payload":{"type":"token_count","info":{
                "total_token_usage":{"input_tokens":1_000_000},"last_token_usage":{"input_tokens":50}
            }}}),
            response("child", 1_000_100, 900_040, 10_010),
        ] {
            writeln!(f, "{event}").unwrap();
        }
        log.refresh(f.path()).unwrap();
        assert_eq!(log.tokens.input, 100);
        assert_eq!(log.micros, Some(310.));
        writeln!(f, "{}", response("child", 1_000_100, 900_040, 10_010)).unwrap();
        writeln!(f, "{}", response("child", 1_000_200, 900_080, 10_020)).unwrap();
        log.refresh(f.path()).unwrap();
        assert_eq!(log.tokens.input, 200);
        assert_eq!(log.tokens.output, 20);
        assert_eq!(log.micros, Some(620.));
    }

    #[test]
    fn legacy_fork_uses_last_request_or_starts_at_first_known_total() {
        for (last, expected) in [(json!({"input_tokens":20}), 30), (Value::Null, 10)] {
            let mut log = Log::default();
            log.record(
                &json!({"type":"session_meta","payload":{"id":"child","forked_from_id":"parent"}}),
            );
            for input in [1_000_020, 1_000_020, 1_000_030] {
                log.record(
                    &json!({"type":"event_msg","payload":{"type":"token_count","info":{
                        "total_token_usage":{"input_tokens":input},"last_token_usage":last
                    }}}),
                );
            }
            assert_eq!(log.tokens.input, expected);
        }
    }

    #[test]
    fn long_context_pricing_is_per_request_and_includes_cache_hits() {
        let mut log = Log {
            micros: Some(0.),
            ..Default::default()
        };
        log.record(&json!({"type":"turn_context","payload":{"model":"gpt-6.3-astra"}}));
        for n in 1..=2 {
            log.record(&json!({"type":"token_usage_record","payload":{
                "usage":{"input_tokens":272_000},
                "thread_token_usage":{"input_tokens":n * 272_000}
            }}));
        }
        let base = 544_000. * 8.;
        assert_eq!(log.micros, Some(base));
        log.record(&json!({"type":"token_usage_record","payload":{
            "usage":{"input_tokens":272_001,"cached_input_tokens":272_000,"output_tokens":1},
            "thread_token_usage":{"input_tokens":816_001,"cached_input_tokens":272_000,"output_tokens":1}
        }}));
        assert_eq!(log.micros, Some(base + 16. + 272_000. * 0.8 + 60.));
    }

    #[test]
    fn a_nonforked_log_with_only_aggregate_counts_does_not_trigger_long_context() {
        let mut log = Log {
            micros: Some(0.),
            ..Default::default()
        };
        log.record(&json!({"type":"turn_context","payload":{"model":"gpt-5.4"}}));
        log.record(&json!({"type":"token_usage_record","payload":{
            "thread_token_usage":{"input_tokens":1_000_000}
        }}));
        assert_eq!(log.tokens.input, 1_000_000);
        assert_eq!(log.micros, Some(2_500_000.));
    }

    #[test]
    fn streamed_claude_output_keeps_the_original_context_tier() {
        let mut log = Log {
            micros: Some(0.),
            ..Default::default()
        };
        for usage in [
            json!({"input_tokens":100_001,"output_tokens":1}),
            json!({"output_tokens":3}),
        ] {
            log.record(&json!({"type":"assistant","message":{
                "id":"a","model":"claude-haiku-5-5","usage":usage
            }}));
        }
        assert_eq!(log.micros.unwrap().round(), 50_008.);
    }

    #[test]
    fn codex_cumulative_cache_and_partial_appends() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        let mut log = Log::default();
        let event=br#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":10}}}}"#;
        f.write_all(b"{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5.4\"}}\n")
            .unwrap();
        f.write_all(event).unwrap();
        log.refresh(f.path()).unwrap();
        assert_eq!(log.tokens.input, 0);
        f.write_all(b"\n").unwrap();
        f.write_all(event).unwrap();
        f.write_all(b"\n").unwrap();
        log.refresh(f.path()).unwrap();
        assert_eq!(log.tokens.input, 100);
        assert_eq!(log.micros, Some(310.));
    }

    #[test]
    fn thread_usage_supersedes_diverging_legacy_counters() {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        let mut log = Log::default();
        for line in [
            r#"{"type":"turn_context","payload":{"model":"gpt-5.4"}}"#,
            r#"{"type":"token_usage_record","payload":{"thread_token_usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":10}}}"#,
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":20,"output_tokens":1}}}}"#,
            r#"{"type":"token_usage_record","payload":{"thread_token_usage":{"input_tokens":200,"cached_input_tokens":80,"output_tokens":20}}}"#,
        ] {
            writeln!(f, "{line}").unwrap();
        }
        log.refresh(f.path()).unwrap();
        assert_eq!(log.tokens.input, 200);
        assert_eq!(log.tokens.output, 20);
        assert_eq!(log.micros, Some(620.));
    }

    #[test]
    fn claude_deduplicates_messages_and_counts_cache_writes() {
        let mut log = Log {
            micros: Some(0.),
            ..Log::default()
        };
        let e = serde_json::json!({"type":"assistant","message":{"id":"a","model":"claude-sonnet-4-6","usage":{"input_tokens":10,"output_tokens":3,"cache_read_input_tokens":10,"cache_creation_input_tokens":4}}});
        log.record(&e);
        log.record(&e);
        assert_eq!(log.tokens.input, 24);
        assert_eq!(log.micros, Some(93.));
        assert_eq!(log.tokens.price("unknown", 0), None);
    }
}
