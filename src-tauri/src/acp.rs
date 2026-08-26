//! Agent Client Protocol (JSON-RPC on stdio) for local CLI agents.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Whole conversation budget; wedged-agent ceiling, not an expected wait.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Budget for an Agent Mode sub-task.
const TASK_TIMEOUT: Duration = Duration::from_secs(900);

/// Budget for one Connect handshake against a resolved binary - long enough for a
/// slow agent, short enough that a wedged one errors instead of looking hung.
const HANDSHAKE: Duration = Duration::from_secs(60);

/// Budget for "list your models" - a catalog fetch, paid once per Connect.
const MODELS_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a blocking wait may sleep before it re-checks [`aborted`].
const ABORT_POLL: Duration = Duration::from_millis(250);

/// Raised by Agent Mode's Stop. Every loop that can block on an agent polls it,
/// so cancelling kills the work instead of waiting out a 15-minute budget.
static ABORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Stop every in-flight agent call as soon as it next looks up.
pub fn abort_now() {
    ABORT.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Clear the signal before starting fresh work.
pub fn clear_abort() {
    ABORT.store(false, std::sync::atomic::Ordering::SeqCst);
}

pub fn aborted() -> bool {
    ABORT.load(std::sync::atomic::Ordering::SeqCst)
}

/// The error every aborted call returns; `is_cancel` recognises it downstream.
pub const CANCELLED: &str = "Cancelled";

pub fn is_cancel(err: &str) -> bool {
    err == CANCELLED
}

/// A running agent process and the framing around its stdio.
struct Conn {
    child: Child,
    stdin: ChildStdin,
    /// `Ok` = a stdout line (one JSON-RPC message), `Err` = a stderr line.
    rx: Receiver<Result<String, String>>,
    /// Last stderr line; useful when the agent dies at startup.
    stderr: String,
    id: i64,
    /// Agent text accumulated from message updates since [`Conn::take_text`].
    text: String,
    /// True once the agent reports an idle state (protocol v2 completion).
    idle: bool,
    /// Approve permission requests (Agent Mode only).
    allow: bool,
    input_tokens: u64,
    output_tokens: u64,
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `PATH` a GUI process doesn't inherit.
#[cfg(unix)]
pub(crate) fn login_path() -> Option<&'static str> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell = std::env::var("SHELL").ok()?;
        // Interactive as well as login: installers (cursor-agent, agy, nvm) append
        // PATH in ~/.zshrc or ~/.bashrc, which a login-only shell never sources -
        // so `-lc` alone reports a PATH the user's terminal doesn't have. Markers
        // fence the answer off from anything an rc file prints on the way.
        let ask = |flags: &str| {
            let out = Command::new(&shell)
                .arg(flags)
                .arg("printf '<op>%s</op>' \"$PATH\"")
                .stdin(Stdio::null())
                .output()
                .ok()?;
            let s = String::from_utf8_lossy(&out.stdout);
            let start = s.find("<op>")? + 4;
            let rest = &s[start..];
            let p = rest[..rest.find("</op>")?].trim().to_string();
            (!p.is_empty()).then_some(p)
        };
        ask("-ilc").or_else(|| ask("-lc"))
    })
    .as_deref()
}

#[cfg(not(unix))]
pub(crate) fn login_path() -> Option<&'static str> {
    None // Windows GUI processes inherit the real PATH
}

/// A coding agent OpenPrompt can drive over ACP or print mode.
pub struct Agent {
    pub id: &'static str,
    pub label: &'static str,
    /// The CLI the agent fronts - what the user installs and signs in to.
    pub cli: &'static str,
    /// Direct command, when it (or its adapter) is on PATH.
    pub bin: &'static str,
    pub bin_args: &'static [&'static str],
    /// npm package that provides the same thing through `npx`.
    pub npx: Option<(&'static str, &'static [&'static str])>,
    /// Print-mode args for CLIs that don't speak ACP.
    pub print: Option<&'static [&'static str]>,
    /// Print-mode args for Agent Mode sub-tasks (edits and commands allowed).
    pub print_task: Option<&'static [&'static str]>,
    /// Args that list models (`id<tab|" - ">Label` per line).
    pub list_models: Option<&'static [&'static str]>,
    /// What to run to install the CLI - shown when it isn't on PATH.
    pub install: &'static str,
}

/// The tools OpenPrompt captures from are the tools it connects to.
pub const AGENTS: &[Agent] = &[
    // Hosted agent: in-process loop, Bedrock via crate::openprompt_agent.
    Agent {
        id: crate::openprompt_agent::AGENT_ID,
        label: "OpenPrompt",
        cli: "",
        bin: "",
        bin_args: &[],
        npx: None,
        print: None,
        print_task: None,
        list_models: None,
        install: "",
    },
    Agent {
        id: "claude",
        label: "Claude",
        cli: "claude",
        bin: "claude-agent-acp",
        bin_args: &[],
        npx: Some(("@agentclientprotocol/claude-agent-acp", &[])),
        print: None,
        print_task: None,
        list_models: None,
        install: "npm install -g @anthropic-ai/claude-code",
    },
    Agent {
        id: "codex",
        label: "Codex",
        cli: "codex",
        bin: "codex-acp",
        bin_args: &[],
        npx: Some(("@agentclientprotocol/codex-acp", &[])),
        print: None,
        print_task: None,
        list_models: None,
        install: "npm install -g @openai/codex",
    },
    Agent {
        id: "cursor",
        label: "Cursor",
        cli: "cursor-agent",
        bin: "cursor-agent",
        bin_args: &[],
        npx: None,
        // --trust: print mode otherwise stops at an unanswerable Workspace Trust prompt.
        print: Some(&["-p", "--output-format", "text", "--trust"]),
        // --force: sub-tasks edit and run commands; without it headless mode stalls.
        print_task: Some(&["-p", "--output-format", "text", "--trust", "--force"]),
        list_models: Some(&["--list-models"]),
        install: "curl https://cursor.com/install -fsS | bash",
    },
    Agent {
        id: "antigravity",
        label: "Antigravity",
        cli: "agy",
        bin: "agy",
        bin_args: &[],
        npx: None,
        // --dangerously-skip-permissions: otherwise headless print mode prompts.
        print: Some(&["--dangerously-skip-permissions", "--print"]),
        print_task: None, // the answer flags already skip approvals
        list_models: Some(&["models"]),
        install: "curl -fsSL https://antigravity.google/cli/install.sh | bash",
    },
];

pub fn agent(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.id == id)
}

/// The command that fixes this row - the CLI it fronts, then the ACP adapter.
fn install_hint(a: &Agent) -> String {
    if a.cli.is_empty() || locate(a.cli).is_none() {
        return a.install.to_string();
    }
    match a.npx {
        Some((pkg, _)) if locate(a.bin).is_none() && npx_cached(a.bin).is_none() => {
            format!("npm install -g {pkg}")
        }
        _ => a.install.to_string(),
    }
}

/// Hosted backend: "installed" means signed in.
pub fn is_hosted(id: &str) -> bool {
    id == crate::openprompt_agent::AGENT_ID
}

fn argv(cmd: &str) -> Vec<String> {
    cmd.split_whitespace().map(str::to_string).collect()
}

/// How this agent would start here (own binary, else `npx`).
fn command_for(a: &Agent) -> Option<(&'static str, String)> {
    // Hosted agent has no command; available when signed in.
    if is_hosted(a.id) {
        return crate::openprompt_agent::available().then(|| ("account", "OpenPrompt".to_string()));
    }
    // a print-mode agent is its CLI, full stop - no adapter, no npx
    if a.print.is_some() {
        return locate(a.cli).map(|p| ("cli", p));
    }
    // The adapter only drives the CLI. npx can fetch the adapter; it cannot fetch
    // the account the CLI signs in to - so without the CLI there is nothing to
    // connect to, and Connect stays off.
    locate(a.cli)?;
    let join = |first: &str, rest: &[&str]| {
        std::iter::once(first.to_string())
            .chain(rest.iter().map(|s| s.to_string()))
            .collect::<Vec<_>>()
            .join(" ")
    };
    if locate(a.bin).is_some() {
        return Some(("path", join(a.bin, a.bin_args)));
    }
    let (_, args) = a.npx?;
    // No `npx -y` fallback: these adapters carry ~300MB of native binaries, so a
    // cold fetch outlasts any sane Connect and two at once corrupt each other's
    // half-written tree. Install it once, deliberately - see `install_hint`.
    npx_cached(a.bin).map(|bin| ("path", join(&bin, args)))
}

/// The adapter `npx` already downloaded, if it did - same program, no wait.
fn npx_cached(bin: &str) -> Option<String> {
    let dirs = std::fs::read_dir(crate::paths::home_dir().join(".npm/_npx")).ok()?;
    for entry in dirs.flatten() {
        let p = entry.path().join("node_modules/.bin").join(bin);
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    None
}

/// CLI bindings from Settings; hosted agent is plan-gated, not stored.
fn stored_bindings() -> Vec<Value> {
    let store = crate::store::read_store();
    let raw = if let Some(arr) = store["settings"]["agents"].as_array() {
        arr.iter()
            .filter(|b| b["command"].as_str().is_some_and(|c| !c.trim().is_empty()))
            .cloned()
            .collect()
    } else {
        let mut found = Vec::new();
        for key in ["agent", "claude"] {
            let v = &store["settings"][key];
            if v.is_object() && v["command"].as_str().is_some_and(|c| !c.trim().is_empty()) {
                found = vec![v.clone()];
                break;
            }
        }
        found
    };
    raw.into_iter()
        .filter(|b| !b["agentId"].as_str().is_some_and(is_hosted))
        .collect()
}

/// Virtual roster row for the hosted agent. No handshake, no command to persist.
fn hosted_binding() -> Value {
    json!({
        "command": "OpenPrompt",
        "agentId": crate::openprompt_agent::AGENT_ID,
        "label": "OpenPrompt",
        "agent": "OpenPrompt",
        "agentVersion": env!("CARGO_PKG_VERSION"),
        "at": crate::store::now_ms(),
    })
}

/// Stored CLIs plus the hosted agent when the plan includes it.
fn bindings() -> Vec<Value> {
    let mut list = stored_bindings();
    if crate::openprompt_agent::available() {
        list.insert(0, hosted_binding());
    }
    list
}

/// The stored binding for one agent id, if that agent is connected.
fn binding_for(agent_id: &str) -> Option<Value> {
    bindings()
        .into_iter()
        .find(|b| b["agentId"].as_str() == Some(agent_id))
}

/// True if at least one local CLI is connected (hosted agent does not count).
pub fn connected() -> bool {
    !stored_bindings().is_empty()
        || std::env::var("OPENPROMPT_ACP_CMD")
            .ok()
            .is_some_and(|c| !c.trim().is_empty())
}

/// True if connected agents should do this job instead of OpenPrompt cloud.
fn agent_does(key: &str) -> bool {
    if !connected() {
        return false;
    }
    crate::store::read_store()["settings"][key]
        .as_bool()
        .unwrap_or(true)
}

/// Rewrite tray drafts with the agent rather than the hosted OpenPrompt API.
pub fn enhance_on() -> bool {
    agent_does("enhanceAgent")
}

/// Write commit messages with the agent rather than the hosted OpenPrompt API.
pub fn commit_on() -> bool {
    agent_does("commitAgent")
}

/// What Connect should launch for `agent_id`.
fn setup_command(agent_id: Option<&str>, overridden: Option<&str>) -> Result<String, String> {
    if let Some(cmd) = overridden.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(cmd.to_string());
    }
    if let Some(cmd) = std::env::var("OPENPROMPT_ACP_CMD")
        .ok()
        .filter(|c| !c.trim().is_empty())
    {
        return Ok(cmd);
    }
    let id = agent_id.unwrap_or("claude");
    let a = agent(id).ok_or_else(|| format!("Unknown agent: {id}"))?;
    command_for(a)
        .map(|(_, cmd)| cmd)
        .ok_or_else(|| not_on_path(a))
}

/// "Not installed" with the command that installs it - the only useful next step.
fn not_on_path(a: &Agent) -> String {
    format!(
        "{} isn't ready yet. Install it, then connect:\n{}",
        a.label,
        install_hint(a)
    )
}

/// Find an executable on the same `PATH` the agent will be spawned with.
fn locate(bin: &str) -> Option<String> {
    let path = login_path()
        .map(str::to_string)
        .or_else(|| std::env::var("PATH").ok())?;
    // Windows: try `.cmd` / `.exe` as well as the extensionless name.
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{bin}.cmd"), format!("{bin}.exe"), bin.to_string()]
    } else {
        vec![bin.to_string()]
    };
    for dir in std::env::split_paths(&path) {
        for name in &names {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Model choices a print-mode CLI reports; empty if it cannot answer.
fn cli_models(bin: &str, args: &[&str]) -> Vec<Value> {
    let out = print_prompt(bin, args, "", "", "models", MODELS_TIMEOUT).unwrap_or_default();
    parse_models(&out)
}

/// Parse `id<TAB>Label` or `id - Label` lines into `{id,label}`.
fn parse_models(out: &str) -> Vec<Value> {
    out.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (id, label) = line.split_once('\t').or_else(|| line.split_once(" - "))?;
            let id = id.trim();
            (!id.is_empty() && !id.contains(char::is_whitespace))
                .then(|| json!({ "id": id, "label": label.trim() }))
        })
        .collect()
}

/// Models an ACP session offers (v2 `models` or v1 config `model`).
fn session_models(session: &Value) -> Vec<Value> {
    if let Some(list) = session["models"]["availableModels"].as_array() {
        return list
            .iter()
            .filter_map(|m| {
                let id = m["modelId"].as_str()?;
                Some(json!({ "id": id, "label": m["name"].as_str().unwrap_or(id) }))
            })
            .collect();
    }
    session["configOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o["id"] == "model")
        .and_then(|o| o["options"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["value"].as_str()?;
            Some(json!({ "id": id, "label": m["name"].as_str().unwrap_or(id) }))
        })
        .collect()
}

/// The model this agent was pointed at in Settings, if any.
fn model_for(agent_id: &str) -> Option<String> {
    let m = binding_for(agent_id)?["model"].as_str()?.trim().to_string();
    (!m.is_empty()).then_some(m)
}

/// Ask a located binary for its version, for the Settings page to show.
fn version_of(path: &str) -> Option<String> {
    let out = Command::new(path).arg("--version").output().ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// Installed CLIs and connected bindings, with no side effects.
pub fn detect() -> Value {
    let roster = bindings();
    let connected_ids: Vec<&str> = roster
        .iter()
        .filter_map(|b| b["agentId"].as_str())
        .collect();
    let agents: Vec<Value> = AGENTS
        .iter()
        .map(|a| {
            let cli = locate(a.cli);
            let run = command_for(a);
            let binding = roster
                .iter()
                .find(|b| b["agentId"].as_str() == Some(a.id))
                .cloned();
            json!({
                "id": a.id,
                "label": a.label,
                // CLI the user signs in to; npx can fetch an adapter, not an account.
                "cli": a.cli,
                "cliFound": cli.is_some(),
                // shown verbatim whenever this row can't connect yet
                "install": install_hint(a),
                "cliPath": cli,
                // "how would this start", or null when it can't
                "command": run.as_ref().map(|(_, c)| c.clone()),
                "via": run.as_ref().map(|(s, _)| *s),
                "connected": connected_ids.contains(&a.id),
                // handshake metadata when this row is connected
                "binding": binding,
            })
        })
        .collect();
    json!({
        // Shared roster; with none, Enhance / Commit / Agent Mode use the hosted API.
        "bound": connected(),
        // first connected binding, for older UI that still reads singular
        "binding": roster.first().cloned().unwrap_or_else(|| json!({})),
        "bindings": roster,
        "agents": agents,
        // Feature toggles follow the connection until explicitly overridden.
        "enhanceAgent": enhance_on(),
        "commitAgent": commit_on(),
        "npx": locate("npx").is_some(),
    })
}

/// [`detect`] plus `--version` per installed CLI (Settings page only).
pub fn detect_fresh() -> Value {
    let mut out = detect();
    for a in out["agents"].as_array_mut().into_iter().flatten() {
        if let Some(path) = a["cliPath"].as_str().map(str::to_string) {
            a["cliVersion"] = json!(version_of(&path));
        }
    }
    out
}

fn try_spawn(argv: &[String]) -> Result<Conn, String> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = login_path() {
        cmd.env("PATH", path);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let (tx, rx) = channel();
    // Drain both pipes; a full stderr pipe blocks the agent mid-write.
    for (pipe, wrap) in [
        (
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            true,
        ),
        (
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
            false,
        ),
    ] {
        let Some(pipe) = pipe else { continue };
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                let msg = if wrap { Ok(line) } else { Err(line) };
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
    }
    Ok(Conn {
        child,
        stdin,
        rx,
        stderr: String::new(),
        id: 0,
        text: String::new(),
        idle: false,
        allow: false,
        input_tokens: 0,
        output_tokens: 0,
    })
}

/// Answer `session/request_permission`; Agent Mode picks allow, others cancel.
fn permission_outcome(params: &Value, allow: bool) -> Value {
    let chosen = if allow {
        params["options"]
            .as_array()
            .into_iter()
            .flatten()
            // allow_always first: one grant covers the rest of the sub-task
            .find(|o| matches!(o["kind"].as_str(), Some("allow_always")))
            .or_else(|| {
                params["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|o| matches!(o["kind"].as_str(), Some("allow_once")))
            })
            .and_then(|o| o["optionId"].as_str())
    } else {
        None
    };
    match chosen {
        Some(id) => json!({ "outcome": "selected", "optionId": id }),
        None => json!({ "outcome": "cancelled" }),
    }
}

/// Start one resolved command.
fn spawn(command: &str) -> Result<Conn, String> {
    let argv = argv(command);
    let first = argv.first().cloned().ok_or("No agent command")?;
    try_spawn(&argv).map_err(|e| format!("Couldn't start {first}: {e}"))
}

impl Conn {
    fn send(&mut self, msg: &Value) -> Result<(), String> {
        writeln!(self.stdin, "{msg}").map_err(|e| format!("Agent stopped listening: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("Agent stopped listening: {e}"))
    }

    /// Next JSON-RPC reply; notifications are absorbed, requests answered.
    fn next(&mut self, deadline: Instant) -> Result<Value, String> {
        loop {
            if aborted() {
                return Err(CANCELLED.into());
            }
            // Sleep in short slices, not to the full budget, so Stop is felt now.
            let left = deadline.saturating_duration_since(Instant::now());
            let line = match self.rx.recv_timeout(left.min(ABORT_POLL)) {
                Ok(Ok(line)) => line,
                Ok(Err(err)) => {
                    self.stderr = err;
                    continue;
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
                Err(RecvTimeoutError::Timeout) => return Err("The agent timed out.".into()),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(match self.stderr.trim() {
                        "" => "The agent exited before answering.".into(),
                        e => format!(
                            "The agent exited: {}",
                            e.chars().take(200).collect::<String>()
                        ),
                    })
                }
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue; // a non-JSON line on stdout isn't ours to interpret
            };
            match msg["method"].as_str() {
                Some("session/update") => self.absorb(&msg["params"]["update"]),
                // Any request from the agent.
                Some(method) => {
                    if let Some(id) = msg.get("id").filter(|v| !v.is_null()) {
                        let reply = if method == "session/request_permission" {
                            let outcome = permission_outcome(&msg["params"], self.allow);
                            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})
                        } else {
                            json!({"jsonrpc":"2.0","id":id,
                                   "error":{"code":-32601,"message":format!("{method} is not supported")}})
                        };
                        self.send(&reply)?;
                    }
                }
                None => return Ok(msg),
            }
        }
    }

    /// Fold one `session/update` into the accumulated reply.
    fn absorb(&mut self, update: &Value) {
        let joined = |blocks: &Value| -> String {
            blocks
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default()
        };
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(t) = update["content"]["text"].as_str() {
                    self.text.push_str(t);
                }
            }
            // Protocol v2 upsert: a `content` array replaces what came before.
            Some("agent_message") => {
                if update["content"].is_array() {
                    self.text = joined(&update["content"]);
                }
            }
            Some("state_update") => {
                if update["state"] == "idle" {
                    self.idle = true;
                }
                self.take_usage(update);
            }
            _ => self.take_usage(update),
        }
    }

    fn take_usage(&mut self, v: &Value) {
        let (input, output) = usage_of(v);
        if input + output > 0 {
            self.input_tokens = input;
            self.output_tokens = output;
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_within(method, params, TIMEOUT)
    }

    /// Like [`Conn::call`], with an explicit timeout.
    fn call_within(
        &mut self,
        method: &str,
        params: Value,
        budget: Duration,
    ) -> Result<Value, String> {
        self.id += 1;
        let id = self.id;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let deadline = Instant::now() + budget;
        loop {
            let msg = self.next(deadline)?;
            if msg["id"].as_i64() != Some(id) {
                continue;
            }
            if let Some(e) = msg["error"]["message"].as_str() {
                // Some agents put the real cause in `data.details` and leave
                // `message` as a bare "Internal error"; keep both.
                return Err(match msg["error"]["data"]["details"].as_str() {
                    Some(d) if !d.is_empty() => format!("{e}: {d}"),
                    _ => e.to_string(),
                });
            }
            return Ok(msg["result"].clone());
        }
    }
}

/// The Claude / Codex adapters carry a ~300MB native binary. A half-written npx
/// cache entry only shows itself here, as an executable the OS refuses to run.
fn explain(err: String) -> String {
    let broken = [
        "system error -88",
        "EBADMACHO",
        "failed to launch",
        "not found. Reinstall",
        "Missing optional dependency",
    ];
    // `npm cache clean` does not touch ~/.npm/_npx, which is where the half-written
    // tree actually lives, so removing that tree is the repair.
    let hint = broken.iter().any(|m| err.contains(m)).then_some(
        "The cached adapter download is incomplete. Clear it, then connect again:\nrm -rf ~/.npm/_npx",
    );
    // Adapters answer with a whole Node stack trace in one JSON-RPC message.
    // The first line is the part anyone can act on; the rest is a wall.
    let head: String = err
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect();
    match hint {
        Some(h) => format!("{head}\n\n{h}"),
        None => head,
    }
}

/// Spawn an agent and complete the ACP handshake.
fn connect(command: &str, cwd: &Path) -> Result<(Conn, i64, Value), String> {
    let mut c = spawn(command)?;
    // Send both v1 and v2 handshake fields; each side ignores the other.
    let info =
        json!({"name":"openprompt","title":"OpenPrompt","version":env!("CARGO_PKG_VERSION")});
    let init = c
        .call_within(
            "initialize",
            json!({
                "protocolVersion": 2,
                "capabilities": {},
                "clientCapabilities": {},
                "info": info,
                "clientInfo": info,
            }),
            HANDSHAKE,
        )
        .map_err(explain)?;
    let protocol = init["protocolVersion"].as_i64().unwrap_or(1);
    // ACP requires an absolute cwd, and rejects the request outright otherwise.
    let cwd = std::fs::canonicalize(cwd).map_err(|e| format!("{}: {e}", cwd.display()))?;
    let session = c
        .call_within(
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [] }),
            HANDSHAKE,
        )
        .map_err(explain)?;
    // v1 reports the agent under `agentInfo`, v2 under `info`.
    let agent = if init["agentInfo"].is_object() {
        init["agentInfo"].clone()
    } else {
        init["info"].clone()
    };
    let meta = json!({
        "command": command,
        "protocol": protocol,
        "agent": agent["title"].as_str().or(agent["name"].as_str()),
        "agentVersion": agent["version"].as_str(),
        "sessionId": session["sessionId"].as_str(),
        "models": session_models(&session),
    });
    Ok((c, protocol, meta))
}

/// Run the handshake for one agent and report what it offered.
pub fn check(agent_id: Option<&str>, command: Option<&str>) -> Result<Value, String> {
    // Hosted agent: signed in is the connection; model is an account setting.
    if agent_id.is_some_and(is_hosted) {
        if !crate::openprompt_agent::available() {
            return Err(
                "Sign in to OpenPrompt first - the OpenPrompt agent runs on your account.".into(),
            );
        }
        let cfg = crate::openprompt_agent::config()?;
        return Ok(json!({
            "command": "OpenPrompt",
            "agentId": crate::openprompt_agent::AGENT_ID,
            "label": "OpenPrompt",
            "agent": "OpenPrompt",
            "agentVersion": env!("CARGO_PKG_VERSION"),
            "cliVersion": Value::Null,
            "agentConfig": cfg["config"].clone(),
            "at": crate::store::now_ms(),
        }));
    }
    // Print-mode CLI: located + `--version` is the handshake.
    if let Some(a) = agent_id.and_then(agent).filter(|a| a.print.is_some()) {
        let path = locate(a.cli).ok_or_else(|| not_on_path(a))?;
        let version = version_of(&path);
        let models = a
            .list_models
            .map(|args| cli_models(&path, args))
            .unwrap_or_default();
        return Ok(json!({
            "command": path,
            "agentId": a.id,
            "label": a.label,
            "agent": a.label,
            "agentVersion": version,
            "cliVersion": version,
            "models": models,
            "at": crate::store::now_ms(),
        }));
    }
    let cmd = setup_command(agent_id, command)?;
    let home = crate::paths::home_dir();
    let (_, _, mut meta) = connect(&cmd, &home)?;
    let a = agent_id.and_then(agent);
    // `agent` is initialize's name; `agentId` is the AGENTS row.
    meta["agentId"] = json!(a.map(|a| a.id).unwrap_or("custom"));
    meta["label"] = json!(a.map(|a| a.label));
    meta["cliVersion"] = json!(a
        .and_then(|a| locate(a.cli))
        .as_deref()
        .and_then(version_of));
    meta["at"] = json!(crate::store::now_ms());
    Ok(meta)
}

/// Send one prompt in `cwd` and return everything the agent said.
pub fn prompt(cwd: &str, text: &str) -> Result<String, String> {
    // Dev / pinned override: one command, no roster.
    if let Some(cmd) = std::env::var("OPENPROMPT_ACP_CMD")
        .ok()
        .filter(|c| !c.trim().is_empty())
    {
        return acp_prompt(&cmd, cwd, text, TIMEOUT, false, None).map(|o| o.text);
    }
    // Enhance / Commit: one-shot answers via a connected CLI, not the hosted loop.
    let ids: Vec<&str> = available_agent_ids()
        .into_iter()
        .filter(|id| !is_hosted(id))
        .collect();
    if ids.is_empty() {
        return Err("No agent is connected - connect one in Settings.".into());
    }
    let cooling = crate::gateway::cooling();
    // Skip quota-over agents; exhausted CLIs hang until the timeout.
    let dead = crate::gateway::exhausted();
    let mut order: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| !cooling.iter().any(|c| c == *id))
        .collect();
    order.extend(
        ids.iter()
            .copied()
            .filter(|id| cooling.iter().any(|c| c == *id)),
    );
    order.retain(|id| !dead.iter().any(|d| d == *id));
    if order.is_empty() {
        return Err("Every connected agent is out of quota.".into());
    }
    let mut last = String::new();
    for id in order {
        match prompt_agent(id, cwd, text) {
            Ok(out) => {
                crate::gateway::record(id, "ok");
                return Ok(out);
            }
            Err(e) => {
                let limit = is_limit_error(&e);
                crate::gateway::record(id, if limit { "limit" } else { "error" });
                last = e;
            }
        }
    }
    Err(last)
}

/// Connected agent ids in table order.
pub fn available_agent_ids() -> Vec<&'static str> {
    let connected = bindings();
    AGENTS
        .iter()
        .filter(|a| {
            connected
                .iter()
                .any(|b| b["agentId"].as_str() == Some(a.id))
        })
        .map(|a| a.id)
        .collect()
}

/// Agent ids whose CLI or adapter is on PATH.
pub fn installed_agent_ids() -> Vec<&'static str> {
    AGENTS
        .iter()
        .filter(|a| command_for(a).is_some())
        .map(|a| a.id)
        .collect()
}

/// One prompt to a specific agent; answer-sized, no file edits.
pub fn prompt_agent(agent_id: &str, cwd: &str, text: &str) -> Result<String, String> {
    prompt_agent_within(agent_id, cwd, text, TIMEOUT, false, false, "plan").map(|o| o.text)
}

/// Reply text plus tokens billed for the turn.
pub struct PromptOut {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

fn estimated_out(prompt: &str, text: String) -> PromptOut {
    PromptOut {
        input_tokens: estimate_tokens(prompt),
        output_tokens: estimate_tokens(&text),
        text,
    }
}

/// ~4 characters per token - used when a local CLI doesn't report usage.
fn estimate_tokens(s: &str) -> u64 {
    let n = s.chars().count() as u64;
    if n == 0 {
        0
    } else {
        n.div_ceil(4)
    }
}

/// `usage.inputTokens` / `outputTokens` on a prompt result or `state_update`.
fn usage_of(v: &Value) -> (u64, u64) {
    let u = if v["usage"].is_object() {
        &v["usage"]
    } else {
        v
    };
    (
        u["inputTokens"]
            .as_u64()
            .or_else(|| u["input_tokens"].as_u64())
            .unwrap_or(0),
        u["outputTokens"]
            .as_u64()
            .or_else(|| u["output_tokens"].as_u64())
            .unwrap_or(0),
    )
}

/// Answer-sized prompt that may read the repo (Agent Mode planner).
pub fn prompt_agent_plan(agent_id: &str, cwd: &str, text: &str) -> Result<PromptOut, String> {
    prompt_agent_within(agent_id, cwd, text, TIMEOUT, false, true, "plan")
}

/// Agent Mode sub-task: long budget, and print-mode flags that allow edits.
pub fn prompt_agent_task(
    agent_id: &str,
    cwd: &str,
    text: &str,
    kind: &str,
) -> Result<PromptOut, String> {
    prompt_agent_within(agent_id, cwd, text, TASK_TIMEOUT, true, true, kind)
}

/// The Agent Mode building block behind both fronts above.
fn prompt_agent_within(
    agent_id: &str,
    cwd: &str,
    text: &str,
    budget: Duration,
    task: bool,
    allow: bool,
    kind: &str,
) -> Result<PromptOut, String> {
    let a = agent(agent_id).ok_or_else(|| format!("Unknown agent: {agent_id}"))?;
    // Require the CLI grant here so Enhance / Agent Mode cannot bypass Connect.
    if !is_hosted(a.id) {
        crate::permissions::require(
            &format!("cli:{}", a.id),
            "start this coding agent on your machine and give it your project folders",
        )?;
    }
    let b = binding_for(a.id)
        .ok_or_else(|| format!("{} isn't connected - connect it in Settings.", a.label))?;
    // Hosted agent: in-process loop, no subprocess or ACP.
    if is_hosted(a.id) {
        let _ = (&budget, task, allow);
        let (text, u) = crate::openprompt_agent::run(cwd, kind, text)?;
        return Ok(PromptOut {
            text,
            input_tokens: u.input,
            output_tokens: u.output,
        });
    }
    let model = model_for(a.id);
    let print_args = if task {
        a.print_task.or(a.print)
    } else {
        a.print
    };
    if let Some(args) = print_args {
        let bin = b["command"]
            .as_str()
            .map(str::to_string)
            .or_else(|| locate(a.cli))
            .ok_or_else(|| format!("{} isn't connected - connect it in Settings.", a.label))?;
        // Print-mode CLIs take `--model`; omit it to keep the CLI default.
        let mut args = args.to_vec();
        if let Some(m) = model.as_deref() {
            args.extend_from_slice(&["--model", m]);
        }
        return print_prompt(&bin, &args, cwd, text, a.label, budget)
            .map(|t| estimated_out(text, t));
    }
    let command = b["command"]
        .as_str()
        // A binding stored before the cache lookup existed holds an `npx` line;
        // re-resolve it rather than pay the registry round-trip on every prompt.
        .filter(|c| !c.starts_with("npx "))
        .map(str::to_string)
        .or_else(|| command_for(a).map(|(_, c)| c))
        .ok_or_else(|| format!("{} isn't connected - connect it in Settings.", a.label))?;
    acp_prompt(&command, cwd, text, budget, allow, model.as_deref())
}

/// True if the error means out of quota rather than a broken CLI.
pub fn is_limit_error(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    [
        "rate limit",
        "rate-limit",
        "ratelimit",
        "usage limit",
        "quota",
        "token limit",
        "context length",
        "context window",
        "too many requests",
        "429",
        "overloaded",
        "capacity",
        "exhausted",
        "out of credits",
        "insufficient credits",
        "limit reached",
        "limit exceeded",
        "5-hour",
        "weekly limit",
        "daily limit",
    ]
    .iter()
    .any(|needle| e.contains(needle))
}

/// ACP path: handshake, one `session/prompt`, then pump until complete.
fn acp_prompt(
    command: &str,
    cwd: &str,
    text: &str,
    budget: Duration,
    allow: bool,
    model: Option<&str>,
) -> Result<PromptOut, String> {
    let (mut c, protocol, meta) = connect(command, Path::new(cwd))?;
    let sid = meta["sessionId"]
        .as_str()
        .ok_or("The agent opened no session - sign in with `claude` first.")?
        .to_string();

    // Set the model via adapter (`set_config_option`) or v2 (`session/set_model`).
    if let Some(m) = model {
        let set = json!({ "sessionId": &sid, "configId": "model", "value": m });
        if c.call("session/set_config_option", set).is_err() {
            let _ = c.call(
                "session/set_model",
                json!({ "sessionId": &sid, "modelId": m }),
            );
        }
    }

    c.text.clear();
    c.idle = false;
    c.allow = allow;
    let done = c.call_within(
        "session/prompt",
        json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] }),
        budget,
    )?;
    // v2 returns `{}` on accept; pump until idle. v1 finishes with `stopReason`.
    if protocol >= 2 && done["stopReason"].is_null() {
        let deadline = Instant::now() + budget;
        while !c.idle {
            c.next(deadline)?;
        }
    }
    if let Some(reason) = done["stopReason"].as_str() {
        if reason == "refusal" {
            return Err("The agent declined to answer.".into());
        }
    }
    let reply = c.text.trim().to_string();
    if reply.is_empty() {
        return Err("The agent returned nothing.".into());
    }
    let (mut input, mut output) = usage_of(&done);
    if input + output == 0 {
        input = c.input_tokens;
        output = c.output_tokens;
    }
    if input + output == 0 {
        return Ok(estimated_out(text, reply));
    }
    Ok(PromptOut {
        text: reply,
        input_tokens: input,
        output_tokens: output,
    })
}

/// Print-mode prompt: `<bin> <args…> <text>` in `cwd`; stdout is the answer.
fn print_prompt(
    bin: &str,
    args: &[&str],
    cwd: &str,
    text: &str,
    label: &str,
    budget: Duration,
) -> Result<String, String> {
    use std::io::Read;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        // `--list-models` takes no prompt; a real prompt is never empty.
        .args((!text.is_empty()).then_some(text))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !cwd.is_empty() {
        cmd.current_dir(cwd);
    }
    if let Some(path) = login_path() {
        cmd.env("PATH", path);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Couldn't start {label}: {e}"))?;
    // drain the pipes off-thread so a chatty CLI can't deadlock on a full pipe
    let drain = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    };
    let out_h = drain(Box::new(child.stdout.take().ok_or("no stdout")?));
    let err_h = drain(Box::new(child.stderr.take().ok_or("no stderr")?));
    let deadline = Instant::now() + budget;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if aborted() => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANCELLED.into());
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                return Err(format!(
                    "{label} didn't answer within {}s.",
                    budget.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let stdout = String::from_utf8_lossy(&out_h.join().unwrap_or_default())
        .trim()
        .to_string();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default())
            .trim()
            .to_string();
        let why = if stderr.is_empty() {
            stdout.clone()
        } else {
            stderr
        };
        return Err(format!(
            "{label} failed: {}",
            why.chars().take(300).collect::<String>()
        ));
    }
    if stdout.is_empty() {
        return Err(format!("{label} returned nothing."));
    }
    Ok(stdout)
}

/// Opening line of the commit-message ask.
pub const COMMIT_ASK_HEAD: &str = "Write a git commit message for the changes below.";

/// Ask the agent for a commit message covering `diff`.
pub fn commit_message(cwd: &str, diff: &str) -> Result<(String, String), String> {
    let ask = format!(
        "{COMMIT_ASK_HEAD}\n\n\
         Rules:\n\
         - First line: imperative summary, under 72 characters, no trailing period.\n\
         - Then a blank line, then 1-4 bullet points starting with \"- \", each one \
           a concrete change. Omit the bullets entirely if the change is trivial.\n\
         - Describe only what the diff shows. Do not invent motivation.\n\
         - Output the commit message itself and nothing else: no preamble, no code fences.\n\n\
         {diff}"
    );
    Ok(split_message(&prompt(cwd, &ask)?))
}

/// First line is the summary; the rest is the description.
fn split_message(reply: &str) -> (String, String) {
    let mut lines: Vec<&str> = reply.lines().collect();
    // drop a leading sentence that introduces rather than *is* the message
    if lines
        .first()
        .is_some_and(|l| l.trim_end().ends_with(':') && l.len() < 80)
    {
        lines.remove(0);
    }
    let body: Vec<&str> = lines
        .iter()
        .skip_while(|l| l.trim().is_empty() || l.trim_start().starts_with("```"))
        .take_while(|l| !l.trim_start().starts_with("```"))
        .copied()
        .collect();
    let mut it = body.iter();
    let summary = it
        .next()
        .map(|l| l.trim().trim_matches(['"', '`']).trim())
        .unwrap_or("")
        .to_string();
    let description = it
        .copied()
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    (summary, description)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model's reply reaches the two form fields intact, however it chose to dress the answer up.
    #[test]
    fn model_lists_from_both_cli_shapes() {
        // Cursor: `id - Label`, with a header line and a blank one to ignore.
        let cursor = parse_models("Available models\n\nauto - Auto (current, default)\nclaude-opus-5-thinking-high - Opus 5 1M Thinking\n");
        assert_eq!(cursor.len(), 2);
        assert_eq!(cursor[1]["id"], "claude-opus-5-thinking-high");
        assert_eq!(cursor[1]["label"], "Opus 5 1M Thinking");
        // Antigravity: tab-separated, after a status line.
        let agy = parse_models(
            "Fetching available models...\ngemini-3.6-flash-high\tGemini 3.6 Flash (High)\n",
        );
        assert_eq!(agy.len(), 1);
        assert_eq!(agy[0]["id"], "gemini-3.6-flash-high");
    }

    #[test]
    fn model_choices_from_both_acp_shapes() {
        // v1 adapters (Claude) report a `model` config option…
        let v1 = json!({"configOptions":[
            {"id":"mode","options":[{"value":"plan","name":"Plan"}]},
            {"id":"model","options":[{"value":"opus","name":"Opus"},{"value":"sonnet","name":"Sonnet"}]}]});
        let got = session_models(&v1);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0]["id"], "opus");
        // …v2 reports session model state.
        let v2 =
            json!({"models":{"currentModelId":"a","availableModels":[{"modelId":"a","name":"A"}]}});
        assert_eq!(session_models(&v2)[0]["label"], "A");
        // Neither: no choice to offer, and no panic.
        assert!(session_models(&json!({"sessionId":"x"})).is_empty());
    }

    #[test]
    fn splitting_a_reply() {
        let plain = "Add retry to login\n\n- Validate credentials\n- Retry three times";
        let (s, d) = split_message(plain);
        assert_eq!(s, "Add retry to login");
        assert_eq!(d, "- Validate credentials\n- Retry three times");

        // fenced, and introduced
        let fenced = "Here is the commit message:\n\n```\nAdd retry to login\n\n- Validate credentials\n```\n";
        assert_eq!(
            split_message(fenced),
            (s.clone(), "- Validate credentials".into())
        );

        // quoted one-liner, no body
        assert_eq!(
            split_message("\"Fix the typo in the README\""),
            ("Fix the typo in the README".to_string(), String::new())
        );
        assert_eq!(split_message(""), (String::new(), String::new()));
    }

    #[test]
    fn usage_from_prompt_result_and_estimate() {
        assert_eq!(
            usage_of(&json!({"usage": {"inputTokens": 10, "outputTokens": 20}})),
            (10, 20)
        );
        assert_eq!(usage_of(&json!({"stopReason": "end_turn"})), (0, 0));
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        let o = estimated_out("abcd", "abcdefgh".into());
        assert_eq!((o.input_tokens, o.output_tokens), (1, 2));
    }

    /// Agent Mode grants edit permission; Enhance and commit still refuse.
    #[test]
    fn permission_is_granted_only_for_agent_mode() {
        let params = json!({
            "options": [
                { "optionId": "no", "kind": "reject_once" },
                { "optionId": "yes", "kind": "allow_once" },
                { "optionId": "always", "kind": "allow_always" },
            ]
        });
        assert_eq!(
            permission_outcome(&params, true),
            json!({ "outcome": "selected", "optionId": "always" })
        );
        assert_eq!(
            permission_outcome(&params, false),
            json!({ "outcome": "cancelled" })
        );
        // only a one-shot grant on offer → take it
        let once = json!({ "options": [{ "optionId": "yes", "kind": "allow_once" }] });
        assert_eq!(
            permission_outcome(&once, true),
            json!({ "outcome": "selected", "optionId": "yes" })
        );
        // nothing to say yes to is still an answer, never a hang
        assert_eq!(
            permission_outcome(&json!({ "options": [] }), true),
            json!({ "outcome": "cancelled" })
        );
        assert_eq!(
            permission_outcome(&Value::Null, true),
            json!({ "outcome": "cancelled" })
        );
    }

    /// Every agent resolves to the command its registry entry documents, and an unknown id is refused rather than guessed at.
    #[test]
    fn setup_resolves_each_agent() {
        assert_eq!(
            setup_command(None, Some(" my-agent --acp ")).unwrap(),
            "my-agent --acp"
        );
        assert!(setup_command(Some("kiro"), None)
            .unwrap_err()
            .contains("Unknown agent"));
        for a in AGENTS {
            match setup_command(Some(a.id), None) {
                // Launch command starts with npx or contains the binary name.
                Ok(cmd) => {
                    assert!(
                        cmd.starts_with("npx ") || cmd.contains(a.bin),
                        "{}: {cmd}",
                        a.id
                    );
                    if cmd.starts_with("npx ") {
                        let (pkg, _) = a.npx.expect("npx route implies an npx package");
                        assert!(cmd.contains(pkg), "{}: {cmd}", a.id);
                    }
                }
                // not installed and no npx route is a message, never a panic
                Err(e) => assert!(e.contains(a.label), "{}: {e}", a.id),
            }
        }
    }

    /// Zero connections: Enhance / Commit use the hosted API.
    #[test]
    fn agent_does_is_off_when_nobody_is_connected() {
        // With nobody connected, agent_does stays off.
        if bindings().is_empty()
            && std::env::var("OPENPROMPT_ACP_CMD")
                .ok()
                .filter(|c| !c.trim().is_empty())
                .is_none()
        {
            assert!(!connected());
            assert!(!enhance_on());
            assert!(!commit_on());
            assert!(available_agent_ids().is_empty());
        }
    }

    /// Roster = table order ∩ connected ids.
    #[test]
    fn available_roster_follows_connected_ids_only() {
        // Pure filter over a hand-built list (same rule as available_agent_ids).
        let connected = ["claude", "cursor"];
        let roster: Vec<&str> = AGENTS
            .iter()
            .filter(|a| connected.contains(&a.id))
            .map(|a| a.id)
            .collect();
        assert_eq!(roster, vec!["claude", "cursor"]);
        assert!(!roster.contains(&"codex"));
        assert!(!roster.contains(&"antigravity"));
    }

    /// The real handshake against a real agent.
    #[test]
    #[ignore]
    fn real_agent_writes_a_commit_message() {
        let diff = "diff --git a/src/auth.ts b/src/auth.ts\n\
                    --- a/src/auth.ts\n+++ b/src/auth.ts\n@@ -10,6 +10,9 @@\n\
                    -  return api.post('/login', {u, p});\n\
                    +  if (!u || !p) throw new Error('missing credentials');\n\
                    +  return api.post('/login', { u, p, retry: 3 });\n";
        let (summary, description) = commit_message(".", diff).expect("agent");
        println!("summary: {summary}\ndescription:\n{description}");
        assert!(!summary.is_empty() && summary.chars().count() < 100);
        assert!(!summary.contains('\n'));
    }

    /// Settings Connect, end to end. Needs a signed-in CLI.
    #[test]
    #[ignore]
    #[ignore = "needs the real CLIs installed and signed in"]
    fn real_print_clis_list_their_models() {
        for id in ["cursor", "antigravity"] {
            let binding = check(Some(id), None).expect("connect");
            let models = binding["models"].as_array().cloned().unwrap_or_default();
            println!("{id}: {} models, first {:?}", models.len(), models.first());
            assert!(!models.is_empty(), "{id} listed no models");
        }
    }

    #[test]
    fn real_agent_passes_the_setup_check() {
        println!("detected: {:#}", detect_fresh());
        let binding = check(Some("claude"), None).expect("handshake");
        println!("binding: {binding:#}");
        assert_eq!(binding["agentId"], "claude");
        assert!(binding["agent"].is_string(), "the agent named itself");
        assert!(binding["protocol"].as_i64().unwrap_or(0) >= 1);
        assert!(
            binding["sessionId"].is_string(),
            "a session actually opened"
        );
        // and a command that is not an ACP agent must fail rather than connect
        assert!(check(None, Some("echo not-an-agent")).is_err());
    }
}
