//! The OpenPrompt agent: a Bedrock-backed agent that needs no local CLI.
//!
//! The loop runs here, on the user's machine, because only this side can read
//! and write their files. Each model turn goes to `/api/desktop/agent/turn` on
//! openprompt.tech, which authenticates with the same Cognito session the
//! website uses, picks the account's model for this mode, calls Bedrock
//! Converse, and meters the tokens. Tool calls come back down and are executed
//! locally against the workspace.
//!
//! That split is the whole point: the account owns the model choice and the
//! quota, the machine owns the filesystem.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

/// A single turn's budget. Bedrock's own ceiling is lower, but a cross-region
/// profile under load can sit for a while before the first token.
const TURN_TIMEOUT: Duration = Duration::from_secs(180);

/// Cap on tool-call rounds in one sub-task. A model that has not finished by
/// here is looping, and the pipeline's failover is a better answer than waiting.
const MAX_STEPS: usize = 24;

/// Bytes of one tool result fed back to the model. A 2 MB file in the transcript
/// costs more than it teaches, and the token meter is the user's money.
const MAX_TOOL_OUTPUT: usize = 24_000;

/// Ceiling on the whole conversation, matched to the route's own limit.
const MAX_PAYLOAD_BYTES: usize = 380_000;

/// How long one `run_command` may take before it is killed.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// The agent id this backend registers under in the shared roster.
pub const AGENT_ID: &str = "openprompt";

// ---- tools ----

/// The tool surface handed to the model. Deliberately small: four verbs cover
/// every coding task, and each extra tool is schema the model pays for on every
/// turn.
// ponytail: no dedicated edit/patch tool - read + write round-trips the whole
// file, which is correct and costs tokens. Add a `str_replace` tool if large
// files start dominating the bill.
fn tool_specs() -> Value {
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

/// Resolve a model-supplied path inside the workspace.
///
/// The path comes from a language model, so it is untrusted input: `..`, an
/// absolute path, or a symlink out of the tree all have to be refused rather
/// than normalised away. The parent directory is canonicalized (the file itself
/// may not exist yet, for a write).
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
    // Canonicalize whichever ancestor exists, so an escape via `..` or a symlink
    // is caught whether or not the leaf is there yet.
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

/// Run one tool call. Errors are returned as text with `is_error` set, never as
/// a failed turn - a model that asked for a missing file should get "not found"
/// and try again, not kill the sub-task.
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
    use std::process::{Command, Stdio};

    let shell = if cfg!(windows) { "cmd" } else { "sh" };
    let flag = if cfg!(windows) { "/C" } else { "-c" };
    let mut command = Command::new(shell);
    command
        .args([flag, cmd])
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
    // The model needs the exit code as much as the text - a silent non-zero
    // exit is how "the tests pass" gets reported for a failing suite.
    Ok(format!("exit {code}\n{stdout}{stderr}").trim().to_string())
}

// ---- hosted turns ----

/// POST one turn to the hosted route and return the parsed answer.
fn post_turn(mode: &str, system: &str, messages: &Value, max_tokens: usize) -> Result<Value, String> {
    let token = crate::auth::id_token().ok_or(
        "Sign in to OpenPrompt to use the OpenPrompt agent - it runs on your account's hosted models.",
    )?;
    let payload = json!({
        "mode": mode,
        "system": system,
        "messages": messages,
        "tools": tool_specs(),
        "maxTokens": max_tokens,
    });
    let body = payload.to_string();
    if body.len() > MAX_PAYLOAD_BYTES {
        return Err("This conversation outgrew one turn - start a new chat.".into());
    }
    // Base64 for the same reason hosted.rs does it: a tool result is raw source,
    // and raw source trips the WAF's managed rules.
    let wrapped = json!({ "payload64": crate::hosted::b64(body.as_bytes()) });

    let url = format!("{}/api/desktop/agent/turn", crate::hosted::base());
    let resp = ureq::post(&url)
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
        .map_err(|e| format!("Couldn't reach the OpenPrompt agent service: {e}"))?;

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
    if let Some(e) = v["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(e.to_string());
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

/// Run one sub-task to completion: model turn → local tools → model turn, until
/// the model stops asking for tools. Returns everything it said, plus the tokens
/// every turn billed (the same numbers the account quota spent).
pub fn run(cwd: &str, kind: &str, prompt: &str) -> Result<(String, Usage), String> {
    let root = Path::new(cwd);
    if !root.is_dir() {
        return Err(format!("Workspace not found: {cwd}"));
    }
    let system = format!(
        "You are the OpenPrompt agent, working directly in the user's repository at {cwd}.\n\
         Use the tools to inspect and change real files - do not describe edits you have not made, \
         and do not ask for permission; you already have it.\n\
         Read before you write: `write_file` replaces the whole file, so read it first unless you \
         are creating it.\n\
         Verify your work with `run_command` (tests, build, git diff) before reporting success, and \
         report failures with the actual output.\n\
         When the task is done, reply with a short, concrete account of what you changed - the next \
         agent in the pipeline sees your reply verbatim and cannot see your tool calls."
    );

    let mut messages = json!([{ "role": "user", "content": [{ "text": prompt }] }]);
    let mut said = String::new();
    let mut usage = Usage::default();

    for _ in 0..MAX_STEPS {
        let answer = post_turn(kind, &system, &messages, 4_096)?;
        let billed = usage_of(&answer);
        usage.input += billed.input;
        usage.output += billed.output;
        let content = answer["content"].as_array().cloned().unwrap_or_default();

        for block in &content {
            if let Some(t) = block["text"].as_str() {
                if !said.is_empty() {
                    said.push('\n');
                }
                said.push_str(t);
            }
        }

        let calls: Vec<&Value> = content.iter().filter(|b| b.get("toolUse").is_some()).collect();
        if calls.is_empty() || answer["stopReason"] != "tool_use" {
            let out = said.trim().to_string();
            return if out.is_empty() {
                Err("The agent returned nothing.".into())
            } else {
                Ok((out, usage))
            };
        }

        // Echo the assistant turn back verbatim - Converse rejects a tool result
        // that does not answer a tool use it can see.
        if let Some(arr) = messages.as_array_mut() {
            arr.push(json!({ "role": "assistant", "content": content }));
        }

        let results: Vec<Value> = calls
            .iter()
            .map(|b| {
                let use_ = &b["toolUse"];
                let name = use_["name"].as_str().unwrap_or("");
                let (text, is_error) = run_tool(root, name, &use_["input"]);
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

/// Whether this backend can run: an OpenPrompt session, and a plan that
/// includes it. Nothing local either way. When true, the agent is on the
/// roster automatically - there is no Connect step.
///
/// Agent Mode itself is unaffected - it runs on any connected CLI on every plan.
/// This is only about whether *this* agent joins the roster.
pub fn available() -> bool {
    crate::auth::id_token().is_some() && crate::account::openprompt_agent_allowed()
}

/// The account's per-mode model choice plus the catalog, straight from the API.
pub fn config() -> Result<Value, String> {
    request_config("GET", None)
}

/// Change the model behind one or more modes: `{"code":"nova-pro"}`.
pub fn set_config(patch: &Value) -> Result<Value, String> {
    request_config("PUT", Some(patch))
}

fn request_config(method: &str, body: Option<&Value>) -> Result<Value, String> {
    let token = crate::auth::id_token().ok_or(crate::hosted::SIGN_IN_REQUIRED)?;
    let url = format!("{}/api/desktop/agent", crate::hosted::base());
    let auth = format!("Bearer {token}");
    let ua = concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)");
    // ureq types a request with a body differently from one without, so the two
    // verbs are built separately rather than through a shared builder.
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
    let v: Value = serde_json::from_str(&raw)
        .map_err(|_| format!("HTTP {status} with a non-JSON body."))?;
    if let Some(e) = v["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(e.to_string());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Paths come from a model, so escaping the workspace has to be refused
    /// rather than normalised - this is the one place a bad turn could write
    /// outside the repository.
    #[test]
    fn paths_stay_inside_the_workspace() {
        let dir = std::env::temp_dir().join(format!("op-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.txt"), "hi").unwrap();

        assert!(resolve(&dir, "sub/a.txt").is_ok());
        assert!(resolve(&dir, "./sub/a.txt").is_ok());
        assert!(resolve(&dir, "new/deep/file.txt").is_ok(), "a file to be created still resolves");

        for bad in ["../escape.txt", "sub/../../escape.txt", "/etc/passwd", "  "] {
            assert!(resolve(&dir, bad).is_err(), "{bad} must be refused");
        }
        // …and the refusal reaches the model as a tool error, not a dead turn
        let (msg, is_err) = run_tool(&dir, "read_file", &json!({ "path": "../escape.txt" }));
        assert!(is_err, "{msg}");
        let (msg, is_err) = run_tool(&dir, "read_file", &json!({ "path": "sub/a.txt" }));
        assert!(!is_err && msg == "hi");

        // an unknown tool is an error the model can recover from
        assert!(run_tool(&dir, "rm_rf", &json!({})).1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Oversized tool output must be cut on a char boundary, or a multi-byte
    /// file truncates into a panic.
    #[test]
    fn tool_output_truncates_safely() {
        let short = truncate("hello".into());
        assert_eq!(short, "hello");
        let long = truncate("é".repeat(MAX_TOOL_OUTPUT));
        assert!(long.len() <= MAX_TOOL_OUTPUT + 32);
        assert!(long.ends_with("… (truncated)"));
    }

    /// Every tool the loop can dispatch must be declared to the model, and every
    /// declared tool must be dispatchable - a mismatch is a silently broken verb.
    #[test]
    fn declared_tools_match_dispatch() {
        let specs = tool_specs();
        let names: Vec<&str> = specs
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["toolSpec"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["read_file", "write_file", "list_files", "run_command"]);
        let dir = std::env::temp_dir();
        for name in names {
            let (msg, _) = run_tool(&dir, name, &json!({}));
            assert!(!msg.starts_with("Unknown tool"), "{name} is declared but not dispatched");
        }
    }

    /// Bedrock's usage object (camelCase from the desktop route) becomes the
    /// numbers the chat shows per step.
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
