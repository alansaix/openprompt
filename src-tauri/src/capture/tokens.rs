//! Tokens each turn billed, read from the transcripts the prompts come from.
//!
//! - **Claude** logs `message.usage` on its assistant lines - once per content
//!   block, so one API message repeats (or grows) the same usage over several
//!   lines. Those are folded by message id.
//! - **Codex** logs a running thread total (`token_count`); a turn's share is
//!   how far the total grew. Repeated events add nothing.
//! - **VS Code** (Copilot) puts `promptTokens` / `outputTokens` on each
//!   finished request, when it is appended or when its `result` lands.
//! - **Copilot CLI** logs one total for the whole run when the session
//!   closes. It goes to the session's last prompt.
//! - **Cursor** (Grok Build) logs no token counts in its transcripts. Its
//!   usage list has them, per model call and conversation: see
//!   `cursor_usage.rs`, which adds them to the same prompts.
//! - **Antigravity** logs no token counts at all.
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
    /// One finished request (VS Code), or one finished run (Copilot CLI).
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
        "copilot" => copilot_cli(line).into_iter().collect(),
        _ => vec![],
    }
}

fn copilot_cli(line: &Value) -> Option<Reading> {
    use super::copilot::CliUsage;
    Some(match super::copilot::cli_usage(line)? {
        CliUsage::Model(m) => Reading::Model(m),
        CliUsage::Run(tokens, model) => Reading::Request { tokens, model },
    })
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
const TOKEN_SOURCES: [&str; 4] = ["claude", "codex", "vscode", "copilot"];

/// Whether `source`'s transcripts report tokens, so its prompts get a tally.
pub(super) fn counts(source: &str) -> bool {
    TOKEN_SOURCES.contains(&source)
}
