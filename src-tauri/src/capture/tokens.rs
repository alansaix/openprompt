//! Tokens each turn billed, read from the transcripts the prompts come from.
//!
//! - **Claude** logs `message.usage` on its assistant lines - once per content
//!   block, so one API message repeats (or grows) the same usage over several
//!   lines. Those are folded by message id.
//! - **Codex** logs a running thread total (`token_count`); a turn's share is
//!   how far the total grew. Repeated events add nothing.
//! - **VS Code** (Copilot) puts `promptTokens` / `outputTokens` on each
//!   finished request, when it is appended or when its `result` lands.
//! - **Cursor** and **Antigravity** log no token counts at all.
//!
//! What a line bills goes to the prompt the transcript's last user turn became.
//! A user turn that was not kept (one of OpenPrompt's own asks, a paused
//! project) stops the billing until the next prompt, so nothing lands on a
//! prompt that did not cause it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde_json::Value;

use crate::paths::log_line;
use crate::usage::Tokens;

/// What one transcript line reports, before repeats are folded away.
#[derive(Debug, Clone, PartialEq)]
enum Reading {
    /// One API message (Claude); its later lines repeat the same usage.
    Message {
        id: String,
        tokens: Tokens,
        model: Option<String>,
    },
    /// The thread's running total (Codex), and the last call's own share.
    Total { total: Tokens, last: Tokens },
    /// One finished request (VS Code).
    Request {
        tokens: Tokens,
        model: Option<String>,
    },
    /// The model the calls that follow run on.
    Model(String),
}

fn readings(source: &str, line: &Value) -> Vec<Reading> {
    match source {
        "claude" => claude(line).into_iter().collect(),
        "codex" => codex(line).into_iter().collect(),
        "vscode" => vscode(line),
        _ => vec![],
    }
}

fn claude(line: &Value) -> Option<Reading> {
    if line["type"].as_str() != Some("assistant") {
        return None;
    }
    let m = &line["message"];
    let u = &m["usage"];
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let tokens = Tokens {
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        requests: 1,
    };
    // `<synthetic>` error turns carry an all-zero usage
    if tokens.total() == 0 {
        return None;
    }
    let id = m["id"]
        .as_str()
        .or_else(|| line["requestId"].as_str())
        .or_else(|| line["uuid"].as_str())?
        .to_string();
    let model = m["model"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.starts_with('<'))
        .map(str::to_string);
    Some(Reading::Message { id, tokens, model })
}

/// A Codex usage object. `input_tokens` includes the cached part, and
/// `total_tokens` is input + output, so the pieces here add up to it.
fn codex_tokens(u: &Value) -> Option<Tokens> {
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let (cached, written) = (n("cached_input_tokens"), n("cache_write_input_tokens"));
    Some(Tokens {
        input: n("input_tokens")
            .saturating_sub(cached)
            .saturating_sub(written),
        output: n("output_tokens"),
        cache_read: cached,
        cache_write: written,
        requests: 1,
    })
}

fn codex(line: &Value) -> Option<Reading> {
    let p = &line["payload"];
    match line["type"].as_str()? {
        "turn_context" => p["model"]
            .as_str()
            .filter(|m| !m.is_empty())
            .map(|m| Reading::Model(m.to_string())),
        // `token_usage_record` repeats these; the event is in every version.
        "event_msg" if p["type"].as_str() == Some("token_count") => {
            let info = &p["info"];
            Some(Reading::Total {
                total: codex_tokens(&info["total_token_usage"])?,
                last: codex_tokens(&info["last_token_usage"]).unwrap_or_default(),
            })
        }
        _ => None,
    }
}

fn vscode_tokens(meta: &Value) -> Option<Tokens> {
    let (input, output) = (meta["promptTokens"].as_u64(), meta["outputTokens"].as_u64());
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(Tokens {
        input: input.unwrap_or(0),
        output: output.unwrap_or(0),
        requests: 1,
        ..Default::default()
    })
}

/// VS Code names models `copilot/<model>`.
fn vscode_model(request: &Value) -> Option<String> {
    let id = request["modelId"].as_str()?;
    let id = id.strip_prefix("copilot/").unwrap_or(id);
    (!id.is_empty()).then(|| id.to_string())
}

/// A request: its tokens once it has a result, else just the model it runs on.
fn vscode_request(r: &Value) -> Option<Reading> {
    let model = vscode_model(r);
    let Some(mut tokens) = vscode_tokens(&r["result"]["metadata"]) else {
        return model.map(Reading::Model);
    };
    // The request's own counts span every tool round; the result's `outputTokens`
    // is the last round's alone.
    if let Some(n) = r["promptTokens"].as_u64() {
        tokens.input = n;
    }
    if let Some(n) = r["completionTokens"].as_u64() {
        tokens.output = n;
    }
    Some(Reading::Request { tokens, model })
}

/// Appended requests (`kind 2` under `requests`) and a request's `result`
/// landing later (`kind 1` at `requests/<n>/result`). A `kind 0` snapshot
/// bills only its newest request - the one capture takes from it, as
/// [`super::vscode::prompt`] does; the older ones were billed as they were
/// appended.
fn vscode(line: &Value) -> Vec<Reading> {
    if line["kind"].as_u64() == Some(0) {
        let newest = line["v"]["requests"].as_array().and_then(|rs| {
            rs.iter().rev().find(|r| {
                r["message"]["text"]
                    .as_str()
                    .is_some_and(|t| !t.trim().is_empty())
            })
        });
        return newest.and_then(vscode_request).into_iter().collect();
    }
    let k = line["k"].as_array().map(Vec::as_slice).unwrap_or_default();
    let key = |i: usize| k.get(i).and_then(Value::as_str);
    let appended = k.len() == 1 && key(0) == Some("requests");
    let result =
        k.len() == 3 && key(0) == Some("requests") && k[1].is_u64() && key(2) == Some("result");
    match line["kind"].as_u64() {
        Some(2) if appended => line["v"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(vscode_request)
            .collect(),
        Some(1) if result => vscode_tokens(&line["v"]["metadata"])
            .map(|tokens| Reading::Request {
                tokens,
                model: None,
            })
            .into_iter()
            .collect(),
        _ => vec![],
    }
}

/// One transcript's billing state.
#[derive(Debug, Default)]
pub(super) struct Tally {
    /// The stored prompt the current turn belongs to; `None` bills nothing.
    prompt: Option<i64>,
    /// Claude: the message being folded, and the usage already billed for it.
    message: Option<(String, Tokens)>,
    /// Codex: the thread total at the last `token_count`.
    total: Option<Tokens>,
    model: Option<String>,
}

impl Tally {
    /// A user turn: from here the tokens are `prompt`'s.
    pub(super) fn begin(&mut self, prompt: Option<i64>) {
        self.prompt = prompt;
        self.message = None;
    }

    /// What this reading adds to the turn, with the model it ran on. Runs for
    /// every reading, billed or not, so the running state stays right.
    fn fold(&mut self, r: Reading) -> Option<(Tokens, Option<String>)> {
        let add = match r {
            Reading::Model(m) => {
                self.model = Some(m);
                return None;
            }
            Reading::Message { id, tokens, model } => {
                if model.is_some() {
                    self.model = model;
                }
                match &mut self.message {
                    Some((seen, billed)) if *seen == id => {
                        let grew = tokens.minus(billed);
                        *billed = billed.max(&tokens);
                        grew
                    }
                    _ => {
                        self.message = Some((id, tokens.clone()));
                        tokens
                    }
                }
            }
            Reading::Total { total, last } => {
                let add = match &self.total {
                    Some(prev) if total.total() >= prev.total() => {
                        let mut grew = total.minus(prev);
                        grew.requests = u64::from(grew.total() > 0);
                        grew
                    }
                    // first sight of this thread, or it started over
                    _ => last,
                };
                self.total = Some(total);
                add
            }
            Reading::Request { tokens, model } => {
                if model.is_some() {
                    self.model = model;
                }
                tokens
            }
        };
        (!add.is_empty()).then(|| (add, self.model.clone()))
    }
}

/// Tokens waiting to be written, per prompt.
pub(super) type Billed = HashMap<i64, (Tokens, Option<String>)>;

pub(super) fn bill(billed: &mut Billed, prompt: i64, add: Tokens, model: Option<String>) {
    let e = billed.entry(prompt).or_default();
    e.0.add(&add);
    if model.is_some() {
        e.1 = model;
    }
}

static TALLIES: LazyLock<Mutex<HashMap<PathBuf, Tally>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A user turn in `transcript` became the stored prompt `prompt`, or was not
/// kept (`None`).
pub(super) fn begin_turn(transcript: &Path, prompt: Option<i64>) {
    if let Ok(mut t) = TALLIES.lock() {
        t.entry(transcript.to_path_buf()).or_default().begin(prompt);
    }
}

/// Fold one transcript line into `billed`.
///
/// The first line of a transcript this run has not seen a prompt in goes to
/// the last prompt read from it: a turn under way when the app started.
pub(super) fn observe(source: &str, transcript: &Path, line: &Value, billed: &mut Billed) {
    let found = readings(source, line);
    if found.is_empty() {
        return;
    }
    let Ok(mut all) = TALLIES.lock() else {
        return;
    };
    let tally = all
        .entry(transcript.to_path_buf())
        .or_insert_with(|| Tally {
            prompt: crate::db::open()
                .ok()
                .and_then(|c| crate::db::last_usage_prompt(&c, &transcript.to_string_lossy())),
            ..Default::default()
        });
    for r in found {
        if let (Some(add), Some(p)) = (tally.fold(r), tally.prompt) {
            bill(billed, p, add.0, add.1);
        }
    }
}

/// [`observe`] on the caller's own tally: a rescan replays lines the watcher
/// already passed and must not move the live tallies.
pub(super) fn replay(tally: &mut Tally, source: &str, line: &Value, billed: &mut Billed) {
    for r in readings(source, line) {
        if let (Some((add, model)), Some(p)) = (tally.fold(r), tally.prompt) {
            bill(billed, p, add, model);
        }
    }
}

/// Write what a batch of lines billed.
pub(super) fn flush(billed: Billed) {
    if billed.is_empty() {
        return;
    }
    let Ok(conn) = crate::db::open() else { return };
    for (prompt, (t, model)) in billed {
        if let Err(e) = crate::db::add_usage(&conn, prompt, &t, model.as_deref()) {
            log_line(&format!("usage write err={e}"));
        }
    }
}

/// Sources whose transcripts report tokens.
const TOKEN_SOURCES: [&str; 3] = ["claude", "codex", "vscode"];

/// Whether `source`'s transcripts report tokens, so its prompts get a tally.
pub(super) fn counts(source: &str) -> bool {
    TOKEN_SOURCES.contains(&source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn claude_line(id: &str, input: u64, output: u64, cache_read: u64) -> Value {
        json!({
            "type": "assistant",
            "message": {
                "model": "claude-opus-5-5",
                "id": id,
                "usage": {
                    "input_tokens": input,
                    "output_tokens": output,
                    "cache_read_input_tokens": cache_read,
                    "cache_creation_input_tokens": 0
                }
            }
        })
    }

    fn run(t: &mut Tally, source: &str, lines: &[Value]) -> Tokens {
        let mut sum = Tokens::default();
        for l in lines {
            for r in readings(source, l) {
                if let (Some((add, _)), Some(_)) = (t.fold(r), t.prompt) {
                    sum.add(&add);
                }
            }
        }
        sum
    }

    /// One message split over three lines is one request, billed once - at
    /// its final size when a later line reports more output.
    #[test]
    fn claude_repeated_message_lines_bill_once() {
        let mut t = Tally::default();
        t.begin(Some(1));
        let sum = run(
            &mut t,
            "claude",
            &[
                claude_line("msg_a", 2, 10, 100),
                claude_line("msg_a", 2, 294, 100),
                claude_line("msg_a", 2, 294, 100),
                claude_line("msg_b", 3, 40, 500),
            ],
        );
        assert_eq!(
            sum,
            Tokens {
                input: 5,
                output: 334,
                cache_read: 600,
                cache_write: 0,
                requests: 2
            }
        );
        assert_eq!(t.model.as_deref(), Some("claude-opus-5-5"));
        // a synthetic error turn bills nothing
        assert!(readings("claude", &claude_line("x", 0, 0, 0)).is_empty());
        // user lines are not usage
        assert!(readings("claude", &json!({"type": "user", "message": {"usage": {}}})).is_empty());
    }

    fn codex_count(total: (u64, u64, u64), last: (u64, u64, u64)) -> Value {
        let u = |(i, c, o): (u64, u64, u64)| {
            json!({ "input_tokens": i, "cached_input_tokens": c, "output_tokens": o,
                    "reasoning_output_tokens": 0, "total_tokens": i + o })
        };
        json!({
            "type": "event_msg",
            "payload": { "type": "token_count",
                         "info": { "total_token_usage": u(total), "last_token_usage": u(last) } }
        })
    }

    /// Codex bills by how far the running total grew; a repeated event adds nothing.
    #[test]
    fn codex_bills_the_growth_of_the_thread_total() {
        let mut t = Tally::default();
        let ctx = json!({ "type": "turn_context", "payload": { "model": "gpt-6-luna" } });
        t.begin(Some(7));
        let first = run(
            &mut t,
            "codex",
            &[
                ctx,
                codex_count((24190, 19200, 62), (24190, 19200, 62)),
                codex_count((48993, 42496, 104), (24803, 23296, 42)),
                // the same total again
                codex_count((48993, 42496, 104), (24803, 23296, 42)),
            ],
        );
        assert_eq!(
            first,
            Tokens {
                input: 48993 - 42496,
                output: 104,
                cache_read: 42496,
                cache_write: 0,
                requests: 2
            }
        );
        assert_eq!(first.total(), 48993 + 104, "adds up to Codex's own total");
        assert_eq!(t.model.as_deref(), Some("gpt-6-luna"));

        // the next prompt pays only for what came after it
        t.begin(Some(8));
        let second = run(
            &mut t,
            "codex",
            &[codex_count((74195, 66816, 119), (25202, 24320, 15))],
        );
        assert_eq!(second.total(), (74195 + 119) - (48993 + 104));

        // a thread seen mid-way (after a restart) bills the last call only
        let mut fresh = Tally::default();
        fresh.begin(Some(9));
        let late = run(
            &mut fresh,
            "codex",
            &[codex_count((74195, 66816, 119), (25202, 24320, 15))],
        );
        assert_eq!(late.total(), 25202 + 15);
        // a token_count with no info (rate limits only) is no reading
        assert!(readings(
            "codex",
            &json!({"type": "event_msg", "payload": {"type": "token_count", "info": null}})
        )
        .is_empty());
    }

    /// VS Code: tokens on an appended, finished request or on a `result` that lands later.
    #[test]
    fn vscode_bills_each_finished_request() {
        let mut t = Tally::default();
        t.begin(Some(3));
        let appended_done = json!({
            "kind": 2, "k": ["requests"],
            "v": [{ "modelId": "copilot/claude-haiku-4.5",
                    "message": { "text": "fix it" },
                    "result": { "metadata": { "promptTokens": 17353, "outputTokens": 598 } } }]
        });
        let appended_open = json!({
            "kind": 2, "k": ["requests"],
            "v": [{ "modelId": "copilot/gpt-5", "message": { "text": "and this" } }]
        });
        let landed = json!({
            "kind": 1, "k": ["requests", 1, "result"],
            "v": { "metadata": { "promptTokens": 20107, "outputTokens": 154 } }
        });
        let sum = run(&mut t, "vscode", &[appended_done]);
        assert_eq!((sum.input, sum.output, sum.requests), (17353, 598, 1));
        assert_eq!(t.model.as_deref(), Some("claude-haiku-4.5"));
        t.begin(Some(4));
        let sum = run(&mut t, "vscode", &[appended_open, landed]);
        assert_eq!((sum.input, sum.output, sum.requests), (20107, 154, 1));
        assert_eq!(
            t.model.as_deref(),
            Some("gpt-5"),
            "the result takes the request's model"
        );

        // A compacted snapshot bills the newest request - the turn capture takes
        // from it - and not the older ones, billed when they were appended.
        // The request's own totals (all tool rounds) win over the last round's.
        let request = |text: &str, input: u64| {
            json!({ "modelId": "copilot/auto", "message": { "text": text },
                    "promptTokens": input, "completionTokens": 80,
                    "result": { "metadata": { "promptTokens": input, "outputTokens": 23 } } })
        };
        let snapshot = json!({
            "kind": 0,
            "v": { "requests": [request("first", 100), request("newest", 18726), { "message": { "text": "" } }] }
        });
        t.begin(Some(5));
        let sum = run(&mut t, "vscode", &[snapshot]);
        assert_eq!((sum.input, sum.output, sum.requests), (18726, 80, 1));
        assert_eq!(t.model.as_deref(), Some("auto"));
        // an empty snapshot (a fresh session) bills nothing
        assert!(readings("vscode", &json!({"kind": 0, "v": {"requests": []}})).is_empty());
    }

    /// A turn that was not kept bills nothing, and neither does the prompt before it.
    #[test]
    fn an_unkept_turn_stops_the_billing() {
        let mut t = Tally::default();
        t.begin(Some(1));
        assert_eq!(
            run(&mut t, "claude", &[claude_line("a", 1, 1, 0)]).total(),
            2
        );
        t.begin(None);
        assert_eq!(
            run(&mut t, "claude", &[claude_line("b", 1, 1, 0)]).total(),
            0
        );
        // the next kept prompt starts from its own lines
        t.begin(Some(2));
        assert_eq!(
            run(&mut t, "claude", &[claude_line("c", 5, 5, 0)]).total(),
            10
        );
        // no tokens for tools that log none
        assert!(readings("cursor", &json!({"role": "assistant"})).is_empty());
    }

    /// A turn still running when the app restarts keeps billing the prompt that
    /// started it: the newest prompt still on record from that transcript.
    #[test]
    fn a_restarted_watcher_resumes_the_running_turn() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let mut ids = vec![];
        for (i, text) in ["first", "second", "elsewhere"].into_iter().enumerate() {
            crate::db::insert(&conn, "p", text, "claude", i as u64, None, None).unwrap();
            ids.push(conn.last_insert_rowid());
        }
        for (id, transcript) in [
            (ids[0], "/t/a.jsonl"),
            (ids[1], "/t/a.jsonl"),
            (ids[2], "/t/b.jsonl"),
        ] {
            crate::db::begin_usage(&conn, id, transcript).unwrap();
        }
        // a second begin keeps the first row
        crate::db::begin_usage(&conn, ids[1], "/t/b.jsonl").unwrap();
        assert_eq!(
            crate::db::last_usage_prompt(&conn, "/t/a.jsonl"),
            Some(ids[1])
        );
        // a deleted prompt is no longer the one to resume
        crate::db::delete_prompts(&conn, &[ids[1]]).unwrap();
        assert_eq!(
            crate::db::last_usage_prompt(&conn, "/t/a.jsonl"),
            Some(ids[0])
        );
        assert_eq!(crate::db::last_usage_prompt(&conn, "/t/none.jsonl"), None);
    }
}
