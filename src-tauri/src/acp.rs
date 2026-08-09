//! Talk to the user's own Claude CLI over the Agent Client Protocol (ACP).
//!
//! ACP is JSON-RPC 2.0 on stdio: the client spawns the agent, `initialize`s to
//! negotiate a protocol version, opens a session, sends a prompt, and reads the
//! reply out of `session/update` notifications. We speak the small slice of it a
//! one-shot prompt needs — no tools, no MCP servers, no permissions granted.
//!
//! Why this and not the enhance API in [`crate::enhance`]: a commit message is
//! written from the *diff*, and the diff is the user's unpublished source. It
//! never leaves the machine — the local CLI is already signed in, already has a
//! model, and already has the user's trust boundary around it.
//!
//! ponytail: hand-rolled JSON-RPC over `serde_json` rather than the
//! `agent-client-protocol` crate — three methods and one notification, against
//! a crate that pulls in an async runtime for a request/response we make once
//! per button click.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Whole conversation budget. A commit message off a large diff is ~15s; this
/// is the "the agent is wedged" ceiling, not an expected wait.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Budget for an Agent Mode sub-task. Those are real coding jobs — the agent
/// reads files, edits and runs commands — so the enhance/commit ceiling is far
/// too tight: killing Cursor at 120s mid-edit is exactly the "Cursor: error"
/// chip users saw. Fifteen minutes is the wedged ceiling here.
const TASK_TIMEOUT: Duration = Duration::from_secs(900);

/// A running agent process and the framing around its stdio.
struct Conn {
    child: Child,
    stdin: ChildStdin,
    /// `Ok` = a stdout line (one JSON-RPC message), `Err` = a stderr line.
    rx: Receiver<Result<String, String>>,
    /// Last thing the agent said on stderr — the only clue we get when it dies
    /// during startup (missing CLI, not signed in, adapter version mismatch).
    stderr: String,
    id: i64,
    /// Agent text accumulated from message updates since [`Conn::take_text`].
    text: String,
    /// True once the agent reports an idle state (protocol v2 completion).
    idle: bool,
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `PATH` a GUI process doesn't inherit.
///
/// Launched from Finder or the Dock, this app gets `/usr/bin:/bin:/usr/sbin:/sbin`
/// — which contains no `node`, no `npx` and no `claude` for anyone using nvm,
/// Homebrew, volta or mise. Asking the login shell is one subprocess, cached for
/// the process lifetime, and it is right for every one of those version
/// managers instead of guessing directory names.
#[cfg(unix)]
pub(crate) fn login_path() -> Option<&'static str> {
    static PATH: OnceLock<Option<String>> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell = std::env::var("SHELL").ok()?;
        let out = Command::new(shell)
            .args(["-lc", "printf %s \"$PATH\""])
            .output()
            .ok()?;
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!p.is_empty()).then_some(p)
    })
    .as_deref()
}

#[cfg(not(unix))]
pub(crate) fn login_path() -> Option<&'static str> {
    None // Windows GUI processes inherit the real PATH
}

/// A coding agent OpenPrompt can drive — over ACP on stdio, or, when the CLI
/// has no ACP support, through its non-interactive print mode.
///
/// The two routes end at the same place: one prompt in, one text answer out,
/// which is all enhance and commit messages need.
pub struct Agent {
    pub id: &'static str,
    pub label: &'static str,
    /// The CLI the agent fronts — what the user installs and signs in to.
    pub cli: &'static str,
    /// Direct command, when it (or its adapter) is on PATH.
    pub bin: &'static str,
    pub bin_args: &'static [&'static str],
    /// npm package that provides the same thing through `npx`, when there is
    /// one. Unpinned on purpose: the handshake decides whether it works, and a
    /// pinned version rots.
    pub npx: Option<(&'static str, &'static [&'static str])>,
    /// One-shot print-mode args, for CLIs that don't speak ACP: the CLI is run
    /// as `<cli> <args…> <prompt>` and its stdout is the answer.
    pub print: Option<&'static [&'static str]>,
    /// Print-mode args for Agent Mode sub-tasks, where the agent is *expected*
    /// to edit files and run commands. Falls back to [`Agent::print`] when the
    /// answer-only flags already allow that.
    pub print_task: Option<&'static [&'static str]>,
}

/// The tools OpenPrompt captures from are the tools it connects to.
/// Claude's and Codex's launch commands come from the official ACP registry
/// (each has a maintained stdio adapter); Cursor and Antigravity don't speak
/// ACP, so their rows use the print flags their own `--help` documents.
pub const AGENTS: &[Agent] = &[
    Agent {
        id: "claude",
        label: "Claude",
        cli: "claude",
        bin: "claude-agent-acp",
        bin_args: &[],
        npx: Some(("@agentclientprotocol/claude-agent-acp", &[])),
        print: None,
        print_task: None,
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
    },
    Agent {
        id: "cursor",
        label: "Cursor",
        cli: "cursor-agent",
        bin: "cursor-agent",
        bin_args: &[],
        npx: None,
        // --trust: without it, print mode stops at a "Workspace Trust
        // Required" prompt no one can answer. Trust only for answers — an
        // enhance or commit-message ask never needs to run anything.
        print: Some(&["-p", "--output-format", "text", "--trust"]),
        // Sub-tasks are the opposite: the whole point is editing and running
        // commands, and without --force cursor-agent stalls on an approval
        // prompt in headless mode until the budget kills it.
        print_task: Some(&["-p", "--output-format", "text", "--trust", "--force"]),
    },
    Agent {
        id: "antigravity",
        label: "Antigravity",
        cli: "agy",
        bin: "agy",
        bin_args: &[],
        npx: None,
        // --dangerously-skip-permissions: headless print mode otherwise
        // waits on tool-approval prompts nobody can answer. It must come
        // BEFORE --print: agy's --print takes the prompt as its value, so
        // anything between --print and the text becomes the "prompt" (the
        // agent once cheerfully explained what the flag does instead of
        // doing the sub-task).
        print: Some(&["--dangerously-skip-permissions", "--print"]),
        print_task: None, // the answer flags already skip approvals
    },
];

pub fn agent(id: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.id == id)
}

fn argv(cmd: &str) -> Vec<String> {
    cmd.split_whitespace().map(str::to_string).collect()
}

/// How this agent would be started here, and by which route — its own binary if
/// present, else `npx`. `None` when neither is available.
fn command_for(a: &Agent) -> Option<(&'static str, String)> {
    // a print-mode agent is its CLI, full stop — no adapter, no npx
    if a.print.is_some() {
        return locate(a.cli).map(|p| ("cli", p));
    }
    let join = |first: &str, rest: &[&str]| {
        std::iter::once(first.to_string())
            .chain(rest.iter().map(|s| s.to_string()))
            .collect::<Vec<_>>()
            .join(" ")
    };
    if locate(a.bin).is_some() {
        return Some(("path", join(a.bin, a.bin_args)));
    }
    let (pkg, args) = a.npx?;
    locate("npx")?;
    Some(("npx", join("npx", &[&["-y", pkg][..], args].concat())))
}

/// Every connected agent's stored record. Prefer `settings.agents` (the
/// multi-connect list); fall back to the legacy single `settings.agent` /
/// `settings.claude` so an older install keeps working until the next Connect.
fn bindings() -> Vec<Value> {
    let store = crate::store::read_store();
    if let Some(arr) = store["settings"]["agents"].as_array() {
        return arr
            .iter()
            .filter(|b| b["command"].as_str().is_some_and(|c| !c.trim().is_empty()))
            .cloned()
            .collect();
    }
    for key in ["agent", "claude"] {
        let v = &store["settings"][key];
        if v.is_object() && v["command"].as_str().is_some_and(|c| !c.trim().is_empty()) {
            return vec![v.clone()];
        }
    }
    vec![]
}

/// The stored binding for one agent id, if that agent is connected.
fn binding_for(agent_id: &str) -> Option<Value> {
    bindings()
        .into_iter()
        .find(|b| b["agentId"].as_str() == Some(agent_id))
}

/// Whether at least one agent is connected in Settings.
pub fn connected() -> bool {
    !bindings().is_empty()
        || std::env::var("OPENPROMPT_ACP_CMD")
            .ok()
            .is_some_and(|c| !c.trim().is_empty())
}

/// Whether the connected agents should do this job, or OpenPrompt cloud
/// (the hosted API) should. Zero connections always means cloud. Connecting opts you
/// into both jobs until an explicit Settings checkbox says otherwise.
fn agent_does(key: &str) -> bool {
    if !connected() {
        return false;
    }
    match crate::store::read_store()["settings"][key].as_bool() {
        Some(explicit) => explicit,
        None => true,
    }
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
///
/// Discovery lives here and only here: pressing Connect on a row is the user
/// asking us to go looking for that agent. Once it answers, the command is
/// stored, and from then on the connected roster is what Enhance / Commit / Agent Mode read.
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
    command_for(a).map(|(_, cmd)| cmd).ok_or_else(|| {
        match a.npx {
            Some(_) => format!("{} isn't installed, and neither is npx to fetch it.", a.label),
            // no npx route exists for this one, so PATH is the only answer
            None => format!("{} isn't on your PATH — install it, then connect.", a.label),
        }
    })
}

/// Find an executable on the same `PATH` the agent will be spawned with.
///
/// ponytail: a PATH scan rather than a `which`/`where` subprocess — this runs
/// on every Settings render and the rule is four lines of `is_file`.
fn locate(bin: &str) -> Option<String> {
    let path = login_path()
        .map(str::to_string)
        .or_else(|| std::env::var("PATH").ok())?;
    // Windows names the same tool `claude.cmd` / `npx.cmd`; an extensionless
    // hit is still worth reporting, so both spellings are tried.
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

/// Ask a located binary for its version, for the Settings page to show.
fn version_of(path: &str) -> Option<String> {
    let out = Command::new(path).arg("--version").output().ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// What is installed on this machine, and what is connected — with no side
/// effects and no subprocess beyond `--version`. This is the "first run" half:
/// the Settings page can describe the situation before anything is bound.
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
                // the CLI the user signs in to, reported separately from the
                // way we start it: `npx` can fetch an adapter, but it cannot
                // fetch someone's account
                "cli": a.cli,
                "cliFound": cli.is_some(),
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
        // At least one validated binding is stored — Enhance, Commit and
        // Agent Mode share this roster; with none, those jobs use OpenPrompt cloud.
        "bound": connected(),
        // first connected binding, for older UI that still reads singular
        "binding": roster.first().cloned().unwrap_or_else(|| json!({})),
        "bindings": roster,
        "agents": agents,
        // effective values of the two feature toggles, which follow the
        // connection until the user overrides them — one source of truth for
        // the checkboxes
        "enhanceAgent": enhance_on(),
        "commitAgent": commit_on(),
        "npx": locate("npx").is_some(),
    })
}

/// [`detect`] plus a `--version` per installed CLI, which costs a subprocess
/// each and so is only paid when the Settings page actually asks.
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
    // Both pipes get drained by their own thread: a full stderr pipe blocks the
    // agent mid-write, and this adapter is chatty on stderr.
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
    })
}

/// Start one resolved command. Which command to run was decided before this —
/// by [`setup_command`] for Connect, by the stored binding for later prompts.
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

    /// Next JSON-RPC message from the agent, having dealt with anything that
    /// isn't a reply to us: notifications are absorbed, requests are answered.
    fn next(&mut self, deadline: Instant) -> Result<Value, String> {
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            let line = match self.rx.recv_timeout(wait) {
                Ok(Ok(line)) => line,
                Ok(Err(err)) => {
                    self.stderr = err;
                    continue;
                }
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
                // Any request from the agent. We asked a question with the whole
                // diff inlined, so nothing here needs answering "yes": a
                // permission prompt is declined, everything else is unsupported.
                // Both still get a reply — an unanswered request hangs the turn.
                Some(method) => {
                    if let Some(id) = msg.get("id").filter(|v| !v.is_null()) {
                        let reply = if method == "session/request_permission" {
                            json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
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
            Some("state_update") if update["state"] == "idle" => self.idle = true,
            _ => {}
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_within(method, params, TIMEOUT)
    }

    /// Like [`Conn::call`], with an explicit budget — the prompt itself gets a
    /// task-sized one, everything else keeps the handshake ceiling.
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
                return Err(e.to_string());
            }
            return Ok(msg["result"].clone());
        }
    }
}

/// Spawn an agent and complete the ACP handshake: `initialize`, then a session
/// in `cwd`. Returns the connection, the negotiated protocol version, and what
/// the agent said about itself.
///
/// Both halves matter as a check. `initialize` only proves an ACP server
/// answered; it is `session/new` that reaches through to the Claude CLI, so a
/// missing or signed-out CLI fails here rather than at the first commit.
fn connect(command: &str, cwd: &Path) -> Result<(Conn, i64, Value), String> {
    let mut c = spawn(command)?;
    // Both spellings of the handshake in one object. The shipped adapter
    // answers v1 (`clientCapabilities`), the spec that documents `capabilities`
    // + `info` is v2, and each side ignores the fields it doesn't know.
    let info =
        json!({"name":"openprompt","title":"OpenPrompt","version":env!("CARGO_PKG_VERSION")});
    let init = c.call(
        "initialize",
        json!({
            "protocolVersion": 2,
            "capabilities": {},
            "clientCapabilities": {},
            "info": info,
            "clientInfo": info,
        }),
    )?;
    let protocol = init["protocolVersion"].as_i64().unwrap_or(1);
    // ACP requires an absolute cwd, and rejects the request outright otherwise.
    let cwd = std::fs::canonicalize(cwd).map_err(|e| format!("{}: {e}", cwd.display()))?;
    let session = c.call("session/new", json!({ "cwd": cwd, "mcpServers": [] }))?;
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
    });
    Ok((c, protocol, meta))
}

/// Run the handshake for one agent, throw the session away, and report what
/// answered.
///
/// This is what Connect means: the same initialization the commit path
/// performs, done once with the result shown to the user, so a broken setup is
/// found in Settings instead of under a button that quietly falls back. It is
/// also what makes the agent table safe — a wrong command fails here, loudly,
/// instead of being stored.
pub fn check(agent_id: Option<&str>, command: Option<&str>) -> Result<Value, String> {
    // A print-mode CLI has no handshake to run: located + answering --version
    // is as connected as it gets. Sign-in problems surface at first use, in
    // the CLI's own words.
    if let Some(a) = agent_id.and_then(agent).filter(|a| a.print.is_some()) {
        let path = locate(a.cli)
            .ok_or_else(|| format!("{} isn't on your PATH — install it, then connect.", a.label))?;
        let version = version_of(&path);
        return Ok(json!({
            "command": path,
            "agentId": a.id,
            "label": a.label,
            "agent": a.label,
            "agentVersion": version,
            "cliVersion": version,
            "at": crate::store::now_ms(),
        }));
    }
    let cmd = setup_command(agent_id, command)?;
    let home = crate::paths::home_dir();
    let (_, _, mut meta) = connect(&cmd, &home)?;
    let a = agent_id.and_then(agent);
    // `agent` is what the agent called itself in `initialize`; `agentId` is
    // which row of AGENTS it came from. Both are shown, and they differ.
    meta["agentId"] = json!(a.map(|a| a.id).unwrap_or("custom"));
    meta["label"] = json!(a.map(|a| a.label));
    meta["cliVersion"] = json!(a.and_then(|a| locate(a.cli)).as_deref().and_then(version_of));
    meta["at"] = json!(crate::store::now_ms());
    Ok(meta)
}

/// Send one prompt in `cwd` and return everything the agent said.
///
/// Walks the connected roster (same set Enhance, Commit and Agent Mode share),
/// preferring agents that are not cooling, and failing over on errors so a
/// quota hit on one CLI does not fail the whole job. With nobody connected the
/// caller falls through to OpenPrompt cloud.
pub fn prompt(cwd: &str, text: &str) -> Result<String, String> {
    // Dev / pinned override: one command, no roster.
    if let Some(cmd) = std::env::var("OPENPROMPT_ACP_CMD")
        .ok()
        .filter(|c| !c.trim().is_empty())
    {
        return acp_prompt(&cmd, cwd, text, TIMEOUT);
    }
    let ids = available_agent_ids();
    if ids.is_empty() {
        return Err("No agent is connected — connect one in Settings.".into());
    }
    let cooling = crate::gateway::cooling();
    // Quota-over agents are skipped outright, same as the Agent Mode pipeline:
    // an exhausted CLI doesn't fail fast, it hangs until the budget kills it,
    // which turned a 5-second Enhance into a 2-minute error.
    let dead = crate::gateway::exhausted();
    let mut order: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| !cooling.iter().any(|c| c == *id))
        .collect();
    order.extend(ids.iter().copied().filter(|id| cooling.iter().any(|c| c == *id)));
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

/// Agent ids connected in Settings, in table order — the universal roster for
/// Enhance, Commit and Agent Mode. Disconnecting an agent removes it here, so
/// it stops being used everywhere at once.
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

/// Agent ids whose CLI (or adapter) is on PATH — for usage gauges and the
/// Settings install state. Distinct from [`available_agent_ids`]: installed
/// does not mean connected.
pub fn installed_agent_ids() -> Vec<&'static str> {
    AGENTS
        .iter()
        .filter(|a| command_for(a).is_some())
        .map(|a| a.id)
        .collect()
}

/// One prompt to one *specific* connected agent, by id. Answer-sized budget —
/// for enhance, commit messages and planning.
pub fn prompt_agent(agent_id: &str, cwd: &str, text: &str) -> Result<String, String> {
    prompt_agent_within(agent_id, cwd, text, TIMEOUT, false)
}

/// Same, but sized for an Agent Mode sub-task: a long budget and, in print
/// mode, the flag set that lets the CLI edit files and run commands headlessly.
pub fn prompt_agent_task(agent_id: &str, cwd: &str, text: &str) -> Result<String, String> {
    prompt_agent_within(agent_id, cwd, text, TASK_TIMEOUT, true)
}

/// The Agent Mode building block behind both fronts above. The agent must be
/// in the Settings roster; discovery alone is not enough (Disconnect has to
/// mean off).
fn prompt_agent_within(
    agent_id: &str,
    cwd: &str,
    text: &str,
    budget: Duration,
    task: bool,
) -> Result<String, String> {
    let a = agent(agent_id).ok_or_else(|| format!("Unknown agent: {agent_id}"))?;
    let b = binding_for(a.id).ok_or_else(|| {
        format!("{} isn't connected — connect it in Settings.", a.label)
    })?;
    let print_args = if task { a.print_task.or(a.print) } else { a.print };
    if let Some(args) = print_args {
        let bin = b["command"]
            .as_str()
            .map(str::to_string)
            .or_else(|| locate(a.cli))
            .ok_or_else(|| format!("{} isn't connected — connect it in Settings.", a.label))?;
        return print_prompt(&bin, args, cwd, text, a.label, budget);
    }
    let command = b["command"]
        .as_str()
        .map(str::to_string)
        .or_else(|| command_for(a).map(|(_, c)| c))
        .ok_or_else(|| format!("{} isn't connected — connect it in Settings.", a.label))?;
    acp_prompt(&command, cwd, text, budget)
}

/// Whether an agent error means "out of budget" rather than "broken" — the
/// signal Agent Mode fails over on. Every provider words it differently
/// (429s, usage/rate/token limits, exhausted quotas, overloaded capacity),
/// so this is a phrase list, kept deliberately broad: a false positive just
/// hands the sub-task to the next agent, which is cheap.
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

/// The ACP half of [`prompt`] / [`prompt_agent`]: handshake, one
/// `session/prompt`, pump updates until the reply is complete.
fn acp_prompt(command: &str, cwd: &str, text: &str, budget: Duration) -> Result<String, String> {
    let (mut c, protocol, meta) = connect(command, Path::new(cwd))?;
    let sid = meta["sessionId"]
        .as_str()
        .ok_or("The agent opened no session — sign in with `claude` first.")?
        .to_string();

    c.text.clear();
    c.idle = false;
    let done = c.call_within(
        "session/prompt",
        json!({ "sessionId": sid, "prompt": [{ "type": "text", "text": text }] }),
        budget,
    )?;
    // v1 finishes with the response itself (`stopReason`). v2 answers `{}` as
    // soon as the prompt is *accepted* and reports completion later, as an idle
    // state update — so keep pumping until that arrives.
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
    let text = c.text.trim().to_string();
    if text.is_empty() {
        return Err("The agent returned nothing.".into());
    }
    Ok(text)
}

/// One prompt through a CLI's print mode: `<bin> <args…> <text>` in `cwd`,
/// stdout is the answer. The same job the ACP path does, minus the protocol.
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
        .arg(text)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = login_path() {
        cmd.env("PATH", path);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start {label}: {e}"))?;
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
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                return Err(format!("{label} didn't answer within {}s.", budget.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let stdout = String::from_utf8_lossy(&out_h.join().unwrap_or_default()).trim().to_string();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&err_h.join().unwrap_or_default()).trim().to_string();
        let why = if stderr.is_empty() { stdout.clone() } else { stderr };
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

/// Opening line of the commit-message ask. Shared with capture::parse, which
/// drops transcript turns containing it — the CLI logs everything we send as a
/// `user` turn, so without this our own instructions come back as the user's
/// prompts. Keep it in the `format!` below rather than inlining the text.
pub const COMMIT_ASK_HEAD: &str = "Write a git commit message for the changes below.";

/// Ask the agent for a commit message covering `diff`, and split its reply into
/// the summary and description fields the commit form has.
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

/// First line is the summary, the rest is the description — after stripping the
/// wrappers a model reaches for anyway (code fences, a quoted block, a
/// "Here's the commit message:" lead-in).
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

    /// The model's reply reaches the two form fields intact, however it chose
    /// to dress the answer up.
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

    /// Every agent resolves to the command its registry entry documents, and
    /// an unknown id is refused rather than guessed at.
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
                // whatever we would launch has to start with something real —
                // a print-mode CLI resolves to its located path, which carries
                // the binary name rather than starting with it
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

    /// Zero connections means the local path is off — Enhance / Commit use
    /// OpenPrompt cloud, and Agent Mode has an empty roster.
    #[test]
    fn agent_does_is_off_when_nobody_is_connected() {
        // bindings() reads the real store; with no agents connected (or in a
        // clean test env without our keys), agent_does must not invent work.
        // The shape we care about: explicit true still needs a connection.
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

    /// The roster is the intersection of table order and connected ids —
    /// disconnecting one id removes it without touching the others.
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

    /// The real handshake against a real agent. Ignored by default: it spawns
    /// the adapter, spends the user's own Claude quota, and needs them signed
    /// in. `cargo test -- --ignored real_agent --nocapture` when touching the
    /// protocol code.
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

    /// What a Settings "Connect" button does, end to end. Ignored for the same
    /// reason as above: it needs a real, signed-in CLI.
    #[test]
    #[ignore]
    fn real_agent_passes_the_setup_check() {
        println!("detected: {:#}", detect_fresh());
        let binding = check(Some("claude"), None).expect("handshake");
        println!("binding: {binding:#}");
        assert_eq!(binding["agentId"], "claude");
        assert!(binding["agent"].is_string(), "the agent named itself");
        assert!(binding["protocol"].as_i64().unwrap_or(0) >= 1);
        assert!(binding["sessionId"].is_string(), "a session actually opened");
        // and a command that is not an ACP agent must fail rather than connect
        assert!(check(None, Some("echo not-an-agent")).is_err());
    }
}
