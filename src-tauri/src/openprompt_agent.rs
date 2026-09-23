//! Hosted OpenPrompt agent: local tool loop, Bedrock via `/api/desktop/agent/turn`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Single-turn timeout; a loaded cross-region profile can sit before the first token.
const TURN_TIMEOUT: Duration = Duration::from_secs(180);

/// Cap on tool-call rounds in one sub-task; past this, failover.
const MAX_STEPS: usize = 24;

/// Bytes of one tool result fed back to the model.
const MAX_TOOL_OUTPUT: usize = 24_000;

/// Ceiling on the whole conversation, matched to the route's own limit.
const MAX_PAYLOAD_BYTES: usize = 380_000;

/// How long one `run_command` may take before it is killed.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// The agent id this backend registers under in the shared roster.
pub const AGENT_ID: &str = "openprompt";

// ---- tools ----

/// Tools handed to the model (four verbs). A read-only turn drops `write_file`.
// ponytail: no dedicated edit/patch tool - read + write round-trips the whole
// file. Add `str_replace` if large files dominate the bill.
fn tool_specs(read_only: bool) -> Value {
    let mut specs = all_tool_specs();
    if read_only {
        if let Some(arr) = specs.as_array_mut() {
            arr.retain(|t| t["toolSpec"]["name"] != "write_file");
        }
    }
    specs
}

fn all_tool_specs() -> Value {
    json!([
        { "toolSpec": {
            "name": "read_file",
            "description": "Read a UTF-8 text file from the workspace. Paths are relative to the workspace root.",
            "inputSchema": { "json": {
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Path relative to the workspace root." } },
                "required": ["path"],
            }},
        }},
        { "toolSpec": {
            "name": "write_file",
            "description": "Create or overwrite a UTF-8 text file in the workspace. Write the file's complete new contents.",
            "inputSchema": { "json": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path relative to the workspace root." },
                    "content": { "type": "string", "description": "The file's full new contents." },
                },
                "required": ["path", "content"],
            }},
        }},
        { "toolSpec": {
            "name": "list_files",
            "description": "List files and directories under a workspace path. Use this before guessing at a path.",
            "inputSchema": { "json": {
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Directory relative to the workspace root; omit for the root." } },
            }},
        }},
        { "toolSpec": {
            "name": "run_command",
            "description": "Run a shell command in the workspace root and return its combined output. Use it to run tests, builds and git.",
            "inputSchema": { "json": {
                "type": "object",
                "properties": { "command": { "type": "string", "description": "The shell command to run." } },
                "required": ["command"],
            }},
        }},
    ])
}

/// Resolve a workspace path; refuse `..`, absolute, and symlink escapes.
fn resolve(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = rel.trim().trim_start_matches("./");
    if rel.is_empty() {
        return Err("Empty path.".into());
    }
    let candidate = Path::new(rel);
    if candidate.is_absolute() {
        return Err("Use a path relative to the workspace root.".into());
    }
    let root = std::fs::canonicalize(root).map_err(|e| format!("Workspace not found: {e}"))?;
    let joined = root.join(candidate);
    // Canonicalize an ancestor so `..`/symlink escapes are caught before the leaf exists.
    let mut probe = joined.as_path();
    let anchor = loop {
        if let Ok(real) = std::fs::canonicalize(probe) {
            break real;
        }
        match probe.parent() {
            Some(p) => probe = p,
            None => return Err("Path is outside the workspace.".into()),
        }
    };
    if !anchor.starts_with(&root) {
        return Err("Path is outside the workspace.".into());
    }
    Ok(joined)
}

fn truncate(mut s: String) -> String {
    if s.len() > MAX_TOOL_OUTPUT {
        let cut = (0..=MAX_TOOL_OUTPUT)
            .rev()
            .find(|i| s.is_char_boundary(*i))
            .unwrap_or(0);
        s.truncate(cut);
        s.push_str("\n… (truncated)");
    }
    s
}

/// Run one tool. Errors come back as text so the model can retry.
fn run_tool(root: &Path, name: &str, input: &Value) -> (String, bool) {
    let path_arg = || input["path"].as_str().unwrap_or("").to_string();
    match name {
        "read_file" => match resolve(root, &path_arg()).and_then(|p| {
            std::fs::read_to_string(&p).map_err(|e| format!("Couldn't read {}: {e}", path_arg()))
        }) {
            Ok(text) => (truncate(text), false),
            Err(e) => (e, true),
        },
        "write_file" => {
            let Some(content) = input["content"].as_str() else {
                return ("write_file needs a \"content\" string.".into(), true);
            };
            match resolve(root, &path_arg()) {
                Ok(p) => {
                    if let Some(dir) = p.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    match std::fs::write(&p, content) {
                        Ok(()) => (
                            format!("Wrote {} ({} bytes).", path_arg(), content.len()),
                            false,
                        ),
                        Err(e) => (format!("Couldn't write {}: {e}", path_arg()), true),
                    }
                }
                Err(e) => (e, true),
            }
        }
        "list_files" => {
            let rel = input["path"].as_str().unwrap_or(".").to_string();
            let target = if rel == "." || rel.is_empty() {
                Ok(root.to_path_buf())
            } else {
                resolve(root, &rel)
            };
            match target.and_then(|p| std::fs::read_dir(&p).map_err(|e| format!("{rel}: {e}"))) {
                Ok(rd) => {
                    let mut names: Vec<String> = rd
                        .flatten()
                        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                        .map(|e| {
                            let n = e.file_name().to_string_lossy().into_owned();
                            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                                format!("{n}/")
                            } else {
                                n
                            }
                        })
                        .collect();
                    names.sort();
                    (truncate(names.join("\n")), false)
                }
                Err(e) => (e, true),
            }
        }
        "run_command" => {
            let Some(cmd) = input["command"].as_str().filter(|c| !c.trim().is_empty()) else {
                return ("run_command needs a \"command\" string.".into(), true);
            };
            match run_command(root, cmd) {
                Ok(out) => (truncate(out), false),
                Err(e) => (e, true),
            }
        }
        other => (format!("Unknown tool: {other}"), true),
    }
}

/// Shell out in the workspace, with a hard timeout and both pipes drained.
fn run_command(root: &Path, cmd: &str) -> Result<String, String> {
    use std::io::Read;
    use std::process::Stdio;

    let shell = if cfg!(windows) { "cmd" } else { "sh" };
    let mut command = crate::proc::command(shell);
    // `/D` skips AutoRun, which is another way a console window appears.
    if cfg!(windows) {
        command.args(["/D", "/C", cmd]);
    } else {
        command.args(["-c", cmd]);
    }
    command
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = crate::acp::login_path() {
        command.env("PATH", path);
    }
    let mut child = command.spawn().map_err(|e| format!("Couldn't run: {e}"))?;
    let drain = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    };
    let out_h = drain(Box::new(child.stdout.take().ok_or("no stdout")?));
    let err_h = drain(Box::new(child.stderr.take().ok_or("no stderr")?));
    let deadline = std::time::Instant::now() + COMMAND_TIMEOUT;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                return Err(format!(
                    "Command timed out after {}s.",
                    COMMAND_TIMEOUT.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let stdout = String::from_utf8_lossy(&out_h.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default()).into_owned();
    let code = status.code().unwrap_or(-1);
    // Include the exit code; a silent non-zero looks like a passing suite.
    Ok(format!("exit {code}\n{stdout}{stderr}").trim().to_string())
}

/// True when the request never got an answer, as opposed to getting a bad one.
/// Only these are worth retrying - the server never saw a complete request.
fn is_transport_error(e: &ureq::Error) -> bool {
    matches!(
        e,
        ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::ConnectionFailed
    )
}

/// Append one line to the shared desktop log.
fn log_err(msg: &str) {
    crate::paths::log_line(&format!("openprompt-agent: {msg}"));
}

// ---- hosted turns ----

/// POST one turn to the hosted route and return the parsed answer.
fn post_turn(
    mode: &str,
    system: &str,
    messages: &Value,
    max_tokens: usize,
    read_only: bool,
    model: Option<&str>,
) -> Result<Value, String> {
    let token = crate::auth::id_token().ok_or(
        "Sign in to OpenPrompt to use the OpenPrompt agent - it runs on your account's hosted models.",
    )?;
    let mut payload = json!({
        "mode": mode,
        "system": system,
        "messages": messages,
        "tools": tool_specs(read_only),
        "maxTokens": max_tokens,
    });
    if let Some(m) = model {
        payload["model"] = json!(m);
    }
    let body = payload.to_string();
    if body.len() > MAX_PAYLOAD_BYTES {
        return Err("This conversation outgrew one turn - start a new chat.".into());
    }
    // Base64 so raw source in a tool result does not trip the WAF.
    let wrapped = json!({ "payload64": crate::hosted::b64(body.as_bytes()) });

    let url = format!("{}/api/desktop/agent/turn", crate::hosted::base());
    let send = || {
        ureq::post(&url)
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(TURN_TIMEOUT))
            .build()
            .header("Content-Type", "application/json")
            .header("Authorization", &format!("Bearer {token}"))
            .header(
                "User-Agent",
                concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
            )
            .send_json(&wrapped)
    };
    // Closed idle connections fail on write; one retry gets a fresh socket.
    let resp = match send() {
        Err(first) if is_transport_error(&first) => {
            log_err(&format!(
                "agent turn retry after transport failure: {first}"
            ));
            send()
        }
        other => other,
    };
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            log_err(&format!(
                "agent turn transport failure: url={url} body={} bytes err={e:?}",
                wrapped.to_string().len()
            ));
            return Err(format!(
                "Couldn't reach the OpenPrompt agent service at {url}: {e}"
            ));
        }
    };

    let status = resp.status().as_u16();
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Bad response (HTTP {status}): {e}"))?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| {
        format!(
            "HTTP {status} with a non-JSON body: {}",
            raw.chars().take(200).collect::<String>()
        )
    })?;
    // 402 / 429 are the pool running dry, not a broken service: say so in words
    // the failover classifier (`acp::is_limit_error`) recognises.
    let limit = matches!(status, 402 | 429);
    if let Some(e) = v["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(if limit {
            format!("Usage limit reached on the OpenPrompt agent (HTTP {status}): {e}")
        } else {
            e.to_string()
        });
    }
    if limit {
        return Err(format!(
            "Usage limit reached on the OpenPrompt agent (HTTP {status}) - it continues when the pool resets."
        ));
    }
    if status >= 400 {
        return Err(format!("HTTP {status} from the OpenPrompt agent service."));
    }
    Ok(v)
}

/// Tokens billed for one hosted turn, or summed across a sub-task's turns.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
}

fn usage_of(turn: &Value) -> Usage {
    let u = &turn["usage"];
    Usage {
        input: u["inputTokens"]
            .as_u64()
            .or_else(|| u["input_tokens"].as_u64())
            .unwrap_or(0),
        output: u["outputTokens"]
            .as_u64()
            .or_else(|| u["output_tokens"].as_u64())
            .unwrap_or(0),
    }
}

/// Run one sub-task: model turns and local tools until the model stops.
/// `read_only` turns (Plan mode, coordination) get no write tool and are told
/// to leave the tree alone.
pub fn run(
    cwd: &str,
    kind: &str,
    prompt: &str,
    read_only: bool,
    model: Option<&str>,
) -> Result<(String, Usage), String> {
    let root = Path::new(cwd);
    if !root.is_dir() {
        return Err(format!("Workspace not found: {cwd}"));
    }
    // The route bills whatever the account slot for this mode says, so a
    // per-task pick has to land there too, not only in the payload.
    if let Some(m) = model {
        ensure_slot(slot_for(kind), m);
    }
    let system = if read_only {
        format!(
            "You are the OpenPrompt agent, reading the user's repository at {cwd}.\n\
             This turn is read-only: inspect files with `read_file`, `list_files` and read-only \
             commands (`git status`, `git log`, `ls`, running tests). Do not create, edit or delete \
             anything, and do not run commands that change the tree.\n\
             Reply with exactly what was asked for - a plan, an assessment or a verdict - concrete \
             and self-contained. The reader sees your reply verbatim and cannot see your tool calls."
        )
    } else {
        format!(
            "You are the OpenPrompt agent, working directly in the user's repository at {cwd}.\n\
             Use the tools to inspect and change real files - do not describe edits you have not made, \
             and do not ask for permission; you already have it.\n\
             Read before you write: `write_file` replaces the whole file, so read it first unless you \
             are creating it.\n\
             Verify your work with `run_command` (tests, build, git diff) before reporting success, and \
             report failures with the actual output.\n\
             When the task is done, reply with a short, concrete account of what you changed - the next \
             agent in the pipeline sees your reply verbatim and cannot see your tool calls."
        )
    };

    let mut messages = json!([{ "role": "user", "content": [{ "text": prompt }] }]);
    let mut said = String::new();
    let mut usage = Usage::default();

    for _ in 0..MAX_STEPS {
        // Stop between turns - a tool loop can otherwise run for minutes.
        if crate::acp::aborted() {
            return Err(crate::acp::CANCELLED.into());
        }
        // A chat reply is billed like a plan: read the repo, write nothing.
        let api_mode = if kind == "chat" { "plan" } else { kind };
        let answer = post_turn(api_mode, &system, &messages, 4_096, read_only, model)?;
        let billed = usage_of(&answer);
        usage.input += billed.input;
        usage.output += billed.output;
        let content = answer["content"].as_array().cloned().unwrap_or_default();

        for block in &content {
            if let Some(t) = block["text"].as_str() {
                if !said.is_empty() {
                    said.push('\n');
                    crate::live::text("\n");
                }
                said.push_str(t);
                crate::live::text(t);
            }
        }

        let calls: Vec<&Value> = content
            .iter()
            .filter(|b| b.get("toolUse").is_some())
            .collect();
        if calls.is_empty() || answer["stopReason"] != "tool_use" {
            let out = said.trim().to_string();
            return if out.is_empty() {
                Err("The agent returned nothing.".into())
            } else {
                Ok((out, usage))
            };
        }

        // Echo the assistant turn; Converse rejects a tool result with no matching use.
        if let Some(arr) = messages.as_array_mut() {
            arr.push(json!({ "role": "assistant", "content": content }));
        }

        let results: Vec<Value> = calls
            .iter()
            .map(|b| {
                let use_ = &b["toolUse"];
                let name = use_["name"].as_str().unwrap_or("");
                let call_id = use_["toolUseId"].as_str().unwrap_or(name);
                let tool_kind = crate::live::kind_of_tool(name);
                let path = use_["input"]["path"].as_str();
                let title = match name {
                    "read_file" => format!("Read {}", path.unwrap_or("a file")),
                    "write_file" => format!("Write {}", path.unwrap_or("a file")),
                    "list_files" => format!("List {}", path.unwrap_or(".")),
                    "run_command" => format!(
                        "Run `{}`",
                        crate::agents::truncate_chars(
                            use_["input"]["command"].as_str().unwrap_or("").trim(),
                            80
                        )
                    ),
                    other => format!("Use {other}"),
                };
                crate::live::tool(call_id, tool_kind, &title, path, "running");
                // Belt and braces: a model that writes anyway on a read-only turn is refused.
                let (text, is_error) = if read_only && name == "write_file" {
                    (
                        "This turn is read-only - write_file is not available.".to_string(),
                        true,
                    )
                } else {
                    run_tool(root, name, &use_["input"])
                };
                crate::live::tool(
                    call_id,
                    tool_kind,
                    &title,
                    path,
                    if is_error { "error" } else { "done" },
                );
                json!({ "toolResult": {
                    "toolUseId": use_["toolUseId"],
                    "content": [{ "text": text }],
                    "status": if is_error { "error" } else { "success" },
                }})
            })
            .collect();
        if let Some(arr) = messages.as_array_mut() {
            arr.push(json!({ "role": "user", "content": results }));
        }
    }

    Err(format!(
        "The agent used all {MAX_STEPS} tool rounds without finishing."
    ))
}

/// True if signed in and the plan includes this agent.
pub fn available() -> bool {
    crate::auth::id_token().is_some() && crate::account::openprompt_agent_allowed()
}

/// [`available`] without touching the network: a stored session and the plan
/// last seen, rather than a minted token and a fresh fetch. For views that list
/// agents and must answer at once; the account sync loop keeps both current.
pub fn available_cached() -> bool {
    crate::auth::status()["signedIn"].as_bool() == Some(true)
        && crate::account::openprompt_agent_allowed_cached()
}

/// User switch, same as Disconnect on a CLI. Missing = on, so Pro accounts
/// that never toggled it keep the hosted agent in Agent Mode and on the notch.
pub fn enabled() -> bool {
    crate::store::read_store()["settings"]["agentMode"]["openprompt"]
        .as_bool()
        .unwrap_or(true)
}

/// Signed in, on a plan that includes it, and not switched off.
pub fn connected() -> bool {
    available() && enabled()
}

/// Connect or disconnect the hosted agent. Nothing to install; this is the switch.
pub fn set_enabled(on: bool) -> Result<(), String> {
    crate::store::update(|store| {
        let mut mode = if store["settings"]["agentMode"].is_object() {
            store["settings"]["agentMode"].clone()
        } else {
            json!({})
        };
        mode["openprompt"] = json!(on);
        store["settings"]["agentMode"] = mode;
        Ok(())
    })?;
    Ok(())
}

/// The account's per-mode model choice plus the catalog, straight from the API.
pub fn config() -> Result<Value, String> {
    let v = request_config("GET", None)?;
    remember(&v);
    Ok(v)
}

/// Change the model behind one or more modes: `{"code":"nova-pro"}`.
pub fn set_config(patch: &Value) -> Result<Value, String> {
    let v = request_config("PUT", Some(patch))?;
    remember(&v);
    Ok(v)
}

// ---- catalog cache: which Bedrock models the account may use, and which slot
// each mode currently points at. Refreshed on demand, at most every few minutes.

static CATALOG: Mutex<Option<(Instant, Value)>> = Mutex::new(None);

const CATALOG_TTL: Duration = Duration::from_secs(10 * 60);

fn remember(v: &Value) {
    if v["models"].is_array() {
        *CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), v.clone()));
    }
}

/// The cached agent config, fetched when missing or stale. `None` offline.
fn catalog() -> Option<Value> {
    if let Some((at, v)) = CATALOG.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        if at.elapsed() < CATALOG_TTL {
            return Some(v);
        }
    }
    config().ok()
}

/// Bedrock models the account may run, as `(key, label)` for the router.
/// Empty when signed out or the service is unreachable - the slot's own
/// model then answers, exactly as before.
pub fn models() -> Vec<(String, String)> {
    if !available() {
        return vec![];
    }
    catalog()
        .and_then(|c| c["models"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let key = m["key"].as_str()?.to_string();
            let label = m["label"].as_str().unwrap_or(&key).to_string();
            Some((key, label))
        })
        .collect()
}

/// The account slot a sub-task kind bills against.
pub fn slot_for(kind: &str) -> &'static str {
    match kind {
        "plan" | "reasoning" | "review" | "research" | "chat" => "plan",
        "test" => "test",
        _ => "code",
    }
}

/// Point `slot` at `model` on the account unless it already does. One PUT per
/// change, never per turn; a failure is logged and the slot's model answers.
fn ensure_slot(slot: &str, model: &str) {
    let current = catalog().map(|c| c["config"][slot].as_str().unwrap_or("").to_string());
    if current.as_deref() == Some(model) {
        return;
    }
    if let Err(e) = set_config(&json!({ slot: model })) {
        log_err(&format!("couldn't point the {slot} slot at {model}: {e}"));
    }
}

fn request_config(method: &str, body: Option<&Value>) -> Result<Value, String> {
    let token = crate::auth::id_token().ok_or(crate::hosted::SIGN_IN_REQUIRED)?;
    let url = format!("{}/api/desktop/agent", crate::hosted::base());
    let auth = format!("Bearer {token}");
    let ua = concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)");
    // ureq types GET vs PUT-with-body differently, so the verbs are built separately.
    let sent = match (method, body) {
        ("PUT", Some(b)) => ureq::put(&url)
            .config()
            .http_status_as_error(false)
            .build()
            .header("Content-Type", "application/json")
            .header("Authorization", &auth)
            .header("User-Agent", ua)
            .send_json(b),
        _ => ureq::get(&url)
            .config()
            .http_status_as_error(false)
            .build()
            .header("Authorization", &auth)
            .header("User-Agent", ua)
            .call(),
    };
    let resp = sent.map_err(|e| format!("Couldn't reach the OpenPrompt agent service: {e}"))?;

    let status = resp.status().as_u16();
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Bad response (HTTP {status}): {e}"))?;
    let v: Value =
        serde_json::from_str(&raw).map_err(|_| format!("HTTP {status} with a non-JSON body."))?;
    if let Some(e) = v["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(e.to_string());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_workspace() {
        let dir = std::env::temp_dir().join(format!("op-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.txt"), "hi").unwrap();

        assert!(resolve(&dir, "sub/a.txt").is_ok());
        assert!(resolve(&dir, "./sub/a.txt").is_ok());
        assert!(
            resolve(&dir, "new/deep/file.txt").is_ok(),
            "a file to be created still resolves"
        );

        for bad in ["../escape.txt", "sub/../../escape.txt", "/etc/passwd", "  "] {
            assert!(resolve(&dir, bad).is_err(), "{bad} must be refused");
        }
        let (msg, is_err) = run_tool(&dir, "read_file", &json!({ "path": "../escape.txt" }));
        assert!(is_err, "{msg}");
        let (msg, is_err) = run_tool(&dir, "read_file", &json!({ "path": "sub/a.txt" }));
        assert!(!is_err && msg == "hi");
        assert!(run_tool(&dir, "rm_rf", &json!({})).1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tool_output_truncates_safely() {
        let short = truncate("hello".into());
        assert_eq!(short, "hello");
        let long = truncate("é".repeat(MAX_TOOL_OUTPUT));
        assert!(long.len() <= MAX_TOOL_OUTPUT + 32);
        assert!(long.ends_with("… (truncated)"));
    }

    #[test]
    fn read_only_turns_offer_no_write_tool() {
        let names: Vec<String> = tool_specs(true)
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["toolSpec"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["read_file", "list_files", "run_command"]);
        assert_eq!(tool_specs(false).as_array().unwrap().len(), 4);
    }

    #[test]
    fn declared_tools_match_dispatch() {
        let specs = tool_specs(false);
        let names: Vec<&str> = specs
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["toolSpec"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["read_file", "write_file", "list_files", "run_command"]
        );
        let dir = std::env::temp_dir();
        for name in names {
            let (msg, _) = run_tool(&dir, name, &json!({}));
            assert!(
                !msg.starts_with("Unknown tool"),
                "{name} is declared but not dispatched"
            );
        }
    }

    #[test]
    fn usage_reads_turn_json() {
        assert_eq!(
            usage_of(&json!({"usage": {"inputTokens": 12, "outputTokens": 34}})),
            Usage {
                input: 12,
                output: 34
            }
        );
        assert_eq!(usage_of(&json!({})), Usage::default());
    }
}
