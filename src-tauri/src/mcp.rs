//! OpenPrompt's MCP server: the project index, for any agent.
//!
//! Three tools, cheapest first: `project_context` (the saved context, trimmed
//! to a `focus`), `search_project` (where something is, and the lines around
//! it) and `read_project` (exact lines of one indexed file or prompt). A
//! fourth, `project_skill`, hands over one of the project's skills - the
//! instructions the user wrote for how work is done in it (see `skills.rs`).
//! Those also open `project_context` and the instructions, and each is an MCP
//! prompt, so one definition reaches every agent tool.
//!
//! `<exe> --openprompt-mcp` speaks the Model Context Protocol over stdio. The
//! IDEs get it from their own MCP config (see [`install`]), so an agent in
//! Cursor, Claude Code, Codex, VS Code or Antigravity can search the whole
//! project - every folder of it, plus past prompts - not just the
//! folder it was opened in.
//!
//! Which project a call reads comes from, in order: the tool's `folder`
//! argument, the workspace roots the client reports, and the
//! directory the client started us in. A workspace that is not in a monitored
//! project gets a one-line answer saying so, which is what makes it safe to
//! register once per IDE rather than per project.
//!
//! The instructions and tool descriptions say where the workspace stands: the
//! project, and each of its other folders with what is in it. A model is only
//! told about the index by these, and a generic "an index exists" did not make
//! it look before writing a frontend's fetch - it made up the backend's routes.
//! When that changes mid-session (the project is created after the client
//! started us, a folder is added) the server sends `tools/list_changed`, and
//! the client re-reads the descriptions.
//!
//! Clients differ in what they tell us. Claude Code and Codex start one server
//! per session in the workspace; VS Code reports its roots; Cursor runs one
//! server for every window, so nothing but the tool's `folder` says which
//! workspace asks. A session whose workspace is unknown is described every
//! project that spans several folders, and `folder` is required on every tool.
//! Each client's last connection and call go to `~/.openprompt/mcp-clients/`,
//! which Settings shows beside the IDE.
//!
//! Only JSON-RPC goes to stdout; anything worth logging goes to the app log.

pub mod install;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

pub const FLAG: &str = "--openprompt-mcp";

/// What this server is called in every client's config.
pub const NAME: &str = "openprompt";

/// Newest first; a client asking for something else gets the newest.
const PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Our one request to the client.
const ROOTS_ID: &str = "openprompt-roots";

/// Shown to the model by clients that pass server instructions along.
const INSTRUCTIONS: &str = "OpenPrompt indexes the project this workspace belongs to - every \
     folder of it (a frontend and a backend can be separate folders), plus past prompts. \
     At the start of a task, call `project_context` with `focus` set to \
     the task in a few words: you get the project's folders and only the earlier work that \
     task is about - not everything saved. To find code or earlier work anywhere in the \
     project, including folders outside this workspace, call `search_project` \
     (`detail: \"paths\"` for just where things are), then `read_project` for the exact lines \
     you need. `project_context` opens with the project's skills - instructions the user wrote \
     in OpenPrompt for how work is done in it, the same in every agent tool: follow them, and \
     before a task a skill covers, read it with `project_skill`.";

/// How often the server checks whether its tools should say something new.
const SCOPE_POLL: Duration = Duration::from_secs(4);

struct Server {
    /// The client can tell us its workspace roots.
    roots_capable: bool,
    /// Folder paths from the last `roots/list` answer.
    roots: Vec<String>,
    /// What the client's copy of the tool list describes, shared with the
    /// thread that announces a change.
    watch: Arc<Mutex<Watch>>,
    /// Who connected and what they last did, for Settings (see [`record`]).
    seen: Option<(String, Value)>,
}

#[derive(Default)]
struct Watch {
    /// Where the session works, most specific first.
    candidates: Vec<String>,
    /// The [`scope_key`] the last `tools/list` answer was written for; `None`
    /// until the client has asked.
    listed: Option<String>,
}

impl Server {
    fn new() -> Self {
        let server = Self {
            roots_capable: false,
            roots: vec![],
            watch: Arc::default(),
            seen: None,
        };
        server.watch_lock().candidates = server.candidates();
        server
    }

    fn watch_lock(&self) -> std::sync::MutexGuard<'_, Watch> {
        self.watch.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Where the client works: its roots, then the directory it started us
    /// in - the folders a call with no `folder` of its own is resolved from.
    fn candidates(&self) -> Vec<String> {
        let cwd = std::env::current_dir()
            .ok()
            .map(|d| crate::paths::plain(&d.to_string_lossy()));
        self.roots.iter().cloned().chain(cwd).collect()
    }
}

/// Home, a folder above it, or a drive root: never a workspace. A client that
/// starts us in one - Cursor's single server for every window - would
/// otherwise count as whichever project has folders somewhere below it, in
/// every window.
fn too_broad(folder: &str) -> bool {
    let f = crate::paths::path_key(folder);
    f.is_empty()
        || std::path::Path::new(folder.trim()).parent().is_none()
        || crate::paths::home_keys()
            .iter()
            .any(|home| *home == f || home.starts_with(&format!("{f}/")))
}

/// Each candidate as written, then as the filesystem resolves it (a symlinked
/// folder reaches the project stored under its real path), never too broad.
fn places(candidates: impl IntoIterator<Item = String>) -> Vec<String> {
    candidates
        .into_iter()
        .flat_map(|f| crate::paths::spellings(&f))
        .filter(|f| !too_broad(f))
        .collect()
}

/// The project the session's workspace belongs to and the folder that says so.
fn resolve(candidates: &[String]) -> Option<(String, String)> {
    places(candidates.iter().cloned())
        .into_iter()
        .find_map(|f| crate::context::shared_project(&f).ok().map(|p| (p, f)))
}

/// What the tool descriptions and prompts depend on: the workspace's project,
/// its folders and its skills - or, workspace unknown, every multi-folder
/// project's folders. Read from the store only, so polling it costs a file read.
fn scope_key(candidates: &[String]) -> String {
    let store = crate::store::read_store();
    match resolve(candidates) {
        Some((project, here)) => {
            let folders = crate::store::project_folders(&store, &project);
            format!(
                "{project}\u{0}{here}\u{0}{}\u{3}{}",
                folders.join("\u{0}"),
                crate::skills::signature(&store, &project)
            )
        }
        None => crate::context::multi_folder_projects(&store)
            .into_iter()
            .map(|(id, _, folders)| format!("{id}\u{1}{}", folders.join("\u{0}")))
            .collect::<Vec<_>>()
            .join("\u{2}"),
    }
}

/// The scope text for the session: its workspace's place in its project, or
/// - workspace unknown - every project that spans several folders.
fn scope_text(candidates: &[String]) -> String {
    match resolve(candidates) {
        Some((project, here)) => crate::context::workspace_scope(&project, &here),
        None => crate::context::projects_scope(),
    }
}

/// The skills the `project_skill` description lists: the workspace's
/// project's, or none while the workspace is unknown - the agent then lists
/// them itself by calling the tool with its `folder`.
fn skills_text(candidates: &[String]) -> String {
    resolve(candidates)
        .map(|(project, _)| crate::skills::catalog(&crate::store::read_store(), &project))
        .unwrap_or_default()
}

/// One file per client: who connected, and its last tool call.
fn activity_dir() -> PathBuf {
    crate::paths::app_data_dir().join("mcp-clients")
}

/// The IDE id Settings shows a client under, from the name it gives in
/// `initialize`. Cursor calls itself `cursor-vscode`, so it is matched before
/// VS Code. Grok Build is Cursor renamed, under the same id.
fn client_id(name: &str) -> String {
    let n = name.to_lowercase();
    let id = if n.contains("claude") {
        "claude"
    } else if n.contains("cursor") || n.contains("grok build") || n.contains("grok-build") {
        "cursor"
    } else if n.contains("codex") {
        "codex"
    } else if n.contains("antigravity") {
        "antigravity"
    } else if n.contains("gemini") || n.contains("agy") {
        "antigravity-cli"
    } else if n.contains("visual studio code") || n.contains("vscode") {
        "vscode"
    } else if n.contains("copilot") {
        // Copilot in the terminal; Copilot Chat names VS Code, above.
        "copilot"
    } else {
        return n
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
    };
    id.to_string()
}

/// Keep `seen` where Settings reads it. Tests never write there.
fn record(seen: &Option<(String, Value)>) {
    let Some((id, entry)) = seen else { return };
    if cfg!(test) || id.is_empty() {
        return;
    }
    let dir = activity_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("{id}.json"));
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, entry.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Each client's last connection and call, by IDE id.
pub fn activity() -> std::collections::HashMap<String, Value> {
    std::fs::read_dir(activity_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".json")?.to_string();
            let entry = serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()?;
            Some((id, entry))
        })
        .collect()
}

fn project_name(project: &str) -> String {
    crate::store::read_store()["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(project)))
        .and_then(|p| p["name"].as_str())
        .unwrap_or(project)
        .to_string()
}

/// Serve MCP on stdin/stdout until the client closes stdin.
pub fn run() {
    let mut server = Server::new();
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let send = |out: &Mutex<std::io::Stdout>, msg: &Value| -> bool {
        let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
        writeln!(out, "{msg}").and_then(|_| out.flush()).is_ok()
    };
    {
        // A project created, a folder added or a skill edited after the client
        // started us: tell it to read the tool descriptions and prompts again.
        let (out, watch) = (Arc::clone(&out), Arc::clone(&server.watch));
        std::thread::spawn(move || loop {
            std::thread::sleep(SCOPE_POLL);
            let (candidates, listed) = {
                let w = watch.lock().unwrap_or_else(|e| e.into_inner());
                (w.candidates.clone(), w.listed.clone())
            };
            let Some(listed) = listed else { continue };
            let now = scope_key(&candidates);
            if now == listed {
                continue;
            }
            watch.lock().unwrap_or_else(|e| e.into_inner()).listed = Some(now);
            for method in [
                "notifications/tools/list_changed",
                "notifications/prompts/list_changed",
            ] {
                if !send(&out, &json!({ "jsonrpc": "2.0", "method": method })) {
                    return;
                }
            }
        });
    }
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let replies = match serde_json::from_str::<Value>(&line) {
            // 2025-03-26 allowed batches; answer each member.
            Ok(Value::Array(batch)) => batch.iter().flat_map(|m| server.handle(m)).collect(),
            Ok(msg) => server.handle(&msg),
            Err(_) => vec![error(&Value::Null, -32700, "Parse error")],
        };
        for reply in replies {
            if !send(&out, &reply) {
                return; // the client is gone
            }
        }
    }
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn roots_request() -> Value {
    json!({ "jsonrpc": "2.0", "id": ROOTS_ID, "method": "roots/list" })
}

impl Server {
    /// Everything to send back for one incoming message.
    fn handle(&mut self, msg: &Value) -> Vec<Value> {
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let Some(method) = msg["method"].as_str() else {
            // A response: the only request we make is `roots/list`.
            if id == json!(ROOTS_ID) {
                self.roots = msg["result"]["roots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["uri"].as_str().and_then(folder_from_uri))
                    .collect();
                // the roots can place us in a project the start directory did not
                self.watch_lock().candidates = self.candidates();
            }
            return vec![];
        };
        let notification = msg.get("id").is_none_or(Value::is_null);
        match method {
            "initialize" => {
                self.roots_capable = msg["params"]["capabilities"]["roots"].is_object();
                let info = &msg["params"]["clientInfo"];
                let name = info["name"].as_str().unwrap_or("").to_string();
                let workspace = resolve(&self.candidates());
                // The project's skills, for the clients that show a model these
                // instructions; the rest find them in `project_context` and the
                // `project_skill` description.
                let skills = workspace
                    .as_ref()
                    .map(|(p, _)| crate::skills::brief(&crate::store::read_store(), p))
                    .unwrap_or_default();
                self.seen = Some((
                    client_id(&name),
                    json!({
                        "client": name,
                        "version": info["version"],
                        "connectedAt": crate::store::now_ms(),
                        "roots": self.roots_capable,
                        "project": workspace.as_ref().map(|(p, _)| project_name(p)),
                        "folder": workspace.map(|(_, f)| f),
                    }),
                ));
                record(&self.seen);
                let asked = msg["params"]["protocolVersion"].as_str().unwrap_or("");
                let protocol = PROTOCOLS
                    .iter()
                    .find(|p| **p == asked)
                    .unwrap_or(&PROTOCOLS[0]);
                // Fixed for the session once sent; the tool descriptions follow
                // later changes.
                let scope = scope_text(&self.candidates());
                let instructions = [INSTRUCTIONS, scope.trim_end(), skills.trim_end()]
                    .iter()
                    .filter(|part| !part.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join("\n\n");
                vec![result(
                    &id,
                    json!({
                        "protocolVersion": protocol,
                        "capabilities": {
                            "tools": { "listChanged": true },
                            "prompts": { "listChanged": true },
                        },
                        "serverInfo": {
                            "name": NAME,
                            "title": "OpenPrompt project index",
                            "version": env!("APP_VERSION"),
                        },
                        "instructions": instructions,
                    }),
                )]
            }
            "notifications/initialized" | "notifications/roots/list_changed" => {
                if self.roots_capable {
                    vec![roots_request()]
                } else {
                    vec![]
                }
            }
            _ if notification => vec![],
            "ping" => vec![result(&id, json!({}))],
            "tools/list" => {
                let candidates = self.candidates();
                let scope = scope_text(&candidates);
                self.watch_lock().listed = Some(scope_key(&candidates));
                let skills = skills_text(&candidates);
                vec![result(&id, json!({ "tools": tools(&scope, &skills) }))]
            }
            // The workspace's project's skills, which Claude Code and VS Code
            // offer as slash commands. A prompt takes no `folder`, so a client
            // that never says where it works (Cursor's one server) gets none.
            "prompts/list" => {
                let prompts = resolve(&self.candidates())
                    .map(|(p, _)| crate::skills::prompts(&crate::store::read_store(), &p))
                    .unwrap_or_default();
                vec![result(&id, json!({ "prompts": prompts }))]
            }
            "prompts/get" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let task = msg["params"]["arguments"]["task"].as_str().unwrap_or("");
                let found = resolve(&self.candidates()).and_then(|(p, _)| {
                    crate::skills::prompt(&crate::store::read_store(), &p, name, task)
                });
                match found {
                    Some(prompt) => vec![result(&id, prompt)],
                    None => vec![error(
                        &id,
                        -32602,
                        &format!("This project has no skill named \"{name}\""),
                    )],
                }
            }
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let args = &msg["params"]["arguments"];
                match self.call(name, args) {
                    Some((text, is_error)) => vec![result(
                        &id,
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "isError": is_error,
                        }),
                    )],
                    None => vec![error(&id, -32602, &format!("Unknown tool: {name}"))],
                }
            }
            _ => vec![error(&id, -32601, &format!("{method} is not supported"))],
        }
    }

    /// Run one tool: `(text, is_error)`, or `None` for a tool we don't have.
    fn call(&mut self, name: &str, args: &Value) -> Option<(String, bool)> {
        if !TOOLS.contains(&name) {
            return None;
        }
        let arg_folder = args["folder"]
            .as_str()
            .map(str::trim)
            .filter(|f| !f.is_empty());
        let found = self.project(arg_folder);
        if let Some((_, entry)) = self.seen.as_mut() {
            entry["callAt"] = json!(crate::store::now_ms());
            entry["tool"] = json!(name);
            entry["callFolder"] = json!(arg_folder);
            match &found {
                Ok((project, here)) => {
                    entry["project"] = json!(project_name(project));
                    entry["folder"] = json!(here);
                    entry["error"] = Value::Null;
                }
                Err(why) => entry["error"] = json!(why),
            }
            record(&self.seen);
        }
        let (project, here) = match found {
            Ok(found) => found,
            Err(why) => return Some((why, true)),
        };
        let text = |key: &str| args[key].as_str().map(str::trim).unwrap_or("");
        let line = |key: &str| args[key].as_u64().map(|n| n as usize);
        Some(match name {
            "project_skill" => {
                match crate::skills::tool_answer(
                    &crate::store::read_store(),
                    &project,
                    text("name"),
                ) {
                    Ok(skill) => (skill, false),
                    Err(why) => (why, true),
                }
            }
            "project_context" => {
                let full = args["full"].as_bool().unwrap_or(false);
                let brief =
                    crate::context::project_brief(&project, Some(&here), text("focus"), full);
                (brief, false)
            }
            "read_project" => {
                if text("path").is_empty() {
                    return Some(("Say which file to open in `path`.".into(), true));
                }
                match crate::context::read_project(
                    &project,
                    text("path"),
                    line("start_line"),
                    line("end_line"),
                ) {
                    Ok(lines) => (lines, false),
                    Err(why) => (why, true),
                }
            }
            "search_project" => {
                let query = text("query");
                if query.is_empty() {
                    return Some(("Say what to search for in `query`.".into(), true));
                }
                let limit = args["limit"].as_u64().unwrap_or(5) as usize;
                let detail = crate::context::Detail::parse(text("detail"));
                (
                    crate::context::search_index(&project, query, limit, detail),
                    false,
                )
            }
            // a name added to `TOOLS` with no arm here: unknown, not a search
            _ => return None,
        })
    }

    /// The project a call reads and the folder it was resolved from, trying
    /// every way the client can have told us where it is working.
    fn project(&self, arg_folder: Option<&str>) -> Result<(String, String), String> {
        // The folder the agent names comes first. A model guesses it, though -
        // VS Code's passed the parent of a multi-folder workspace - so when it
        // leads nowhere, the workspace the client itself reports still counts.
        // A home or drive folder from the agent is its mistake to hear about,
        // not a reason to report on our own start directory instead.
        if let Some(off) = sharing_off(&crate::store::read_store()) {
            return Err(off.into());
        }
        let broad = arg_folder
            .filter(|f| too_broad(f))
            .map(|f| format!("{f} is a home or drive folder, not a workspace. {NEED_FOLDER}"));
        let candidates = places(
            arg_folder
                .map(str::to_string)
                .into_iter()
                .chain(self.candidates()),
        );
        let mut first_err = None;
        for folder in candidates {
            match crate::context::shared_project(&folder) {
                Ok(project) => return Ok((project, folder)),
                // The most specific source's answer is the one worth reporting.
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        // Without a `folder` the only guesses were our own: the directory the
        // client started us in says nothing when one server serves every window.
        Err(match arg_folder {
            None => NEED_FOLDER.to_string(),
            Some(_) => broad
                .or(first_err)
                .unwrap_or_else(|| NEED_FOLDER.to_string()),
        })
    }
}

/// `file:///c%3A/code/app` → `c:/code/app`; `file:///home/me/app` → `/home/me/app`.
fn folder_from_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    // `file://localhost/...` is the same as `file:///...`
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_decode(rest);
    // `/c:/code` is a Windows drive path under a leading slash.
    let drive = decoded.as_bytes();
    let path = if drive.len() >= 3 && drive[0] == b'/' && drive[2] == b':' {
        decoded[1..].to_string()
    } else {
        decoded
    };
    (!path.is_empty()).then_some(path)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a call is told when the switch in Settings is off. Turning it off
/// takes this server out of each tool's config, but one a tool already
/// started runs until that tool restarts it: it answers nothing meanwhile.
fn sharing_off(store: &Value) -> Option<&'static str> {
    (!install::enabled_in(store)).then_some(
        "Sharing with agents is turned off in OpenPrompt. Turn on \"Share context with every \
         agent\" in its Settings to use this tool.",
    )
}

/// What a call that could not be placed is told.
const NEED_FOLDER: &str = "Pass the absolute path of the workspace you are working in as \
     `folder` - this server can be shared by every window of your IDE, so it cannot tell which \
     one is asking.";

/// Every tool this server has, in the order `tools/list` gives them.
const TOOLS: [&str; 4] = [
    "project_context",
    "search_project",
    "read_project",
    "project_skill",
];

/// The tools, their descriptions led by `scope` - where this workspace stands
/// in its project - when there is one. `skills` lists the project's skills in
/// `project_skill`'s.
fn tools(scope: &str, skills: &str) -> Value {
    let folder = json!({
        "type": "string",
        "description": "Absolute path of the workspace folder you are working in (your \
            current working directory). Required: one server can serve several windows.",
    });
    let lead = |base: &str| {
        if scope.is_empty() {
            base.to_string()
        } else {
            format!("{scope}\n\n{base}")
        }
    };
    json!([
        {
            "name": "project_context",
            "title": "OpenPrompt project context",
            "description": lead("The saved context of the OpenPrompt project this workspace \
                belongs to: the skills to follow in it, every folder of it, its tech stack, and \
                where the work left off. Pass `focus` - the task in a few words - to get only \
                the earlier work that task is about; without it you get an overview. Read it at \
                the start of a task."),
            "inputSchema": {
                "type": "object",
                "required": ["folder"],
                "properties": {
                    "focus": {
                        "type": "string",
                        "description": "The task in a few words, with the names it involves \
                            (\"fix the github oauth login\"). Leave it out for an overview.",
                    },
                    "full": {
                        "type": "boolean",
                        "description": "Everything saved, not trimmed to a focus. Costs \
                            several times as much; rarely needed.",
                    },
                    "folder": folder,
                },
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "search_project",
            "title": "Search the OpenPrompt project index",
            "description": lead("Search the OpenPrompt index of this project - source files \
                from every folder of the project, and past prompts. \
                Returns the lines around each match with their paths and line numbers. Use it \
                to find code outside your working folder - an API's routes, a model, a shared \
                type - or how something was done before. Search with identifiers, file names \
                and distinctive words."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "What to look for." },
                    "folder": folder,
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": crate::context::MAX_SEARCH_FILES,
                        "description": "How many files to return (default 5).",
                    },
                    "detail": {
                        "type": "string",
                        "enum": ["paths", "snippets", "chunks"],
                        "description": "`paths`: one line per file, where the best match is - \
                            the cheapest look. `snippets` (default): the lines around each \
                            match. `chunks`: the matching ~50-line blocks whole.",
                    },
                },
                "required": ["query", "folder"],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "read_project",
            "title": "Read from the OpenPrompt project index",
            "description": "Open lines of one file in the OpenPrompt project index - from any \
                folder of the project - or one of its past prompts \
                (`openprompt://prompt/12` and the like, as `search_project` and \
                `project_context` name them). Use it after a search, for the lines you need.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "The path as a search returned it, or relative to a \
                            project folder (`src/db.rs`).",
                    },
                    "start_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "First line (default 1).",
                    },
                    "end_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Last line (default 200 lines on; at most 400).",
                    },
                    "folder": folder,
                },
                "required": ["path", "folder"],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "project_skill",
            "title": "OpenPrompt project skill",
            "description": skill_description(skills),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "The skill's name, as the list gives it. Leave it out \
                            to list the project's skills.",
                    },
                    "folder": folder,
                },
                "required": ["folder"],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
    ])
}

/// `project_skill`'s description, with the project's skills when the
/// workspace is known and has any.
fn skill_description(skills: &str) -> String {
    let base = "Skills are instructions the user wrote in OpenPrompt for how work is done in \
        this project - the same ones in every agent tool. Call this with a skill's `name` to \
        get its instructions before a task it covers, and follow them; leave `name` out to \
        list the project's skills.";
    if skills.is_empty() {
        base.to_string()
    } else {
        format!("{base}\n\n{}", skills.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::{client_id, sharing_off};
    use serde_json::json;

    /// The switch in Settings stops a server that is already running, not
    /// only the ones started after it.
    #[test]
    fn a_running_server_answers_nothing_once_sharing_is_off() {
        assert!(sharing_off(&json!({})).is_none(), "missing means on");
        assert!(sharing_off(&json!({ "settings": { "ideIndex": true } })).is_none());
        assert!(sharing_off(&json!({ "settings": { "ideIndex": false } })).is_some());
    }

    #[test]
    fn each_client_counts_for_its_own_tool() {
        assert_eq!(client_id("claude-code"), "claude");
        assert_eq!(client_id("cursor-vscode"), "cursor");
        assert_eq!(client_id("Visual Studio Code"), "vscode");
        assert_eq!(client_id("github-copilot-cli"), "copilot");
        assert_eq!(client_id("agy"), "antigravity-cli");
    }
}
