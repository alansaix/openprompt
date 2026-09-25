//! OpenPrompt's MCP server: the project index, for any agent.
//!
//! `<exe> --openprompt-mcp [--folder <path>]` speaks the Model Context Protocol
//! over stdio. Agent Mode attaches it to every ACP session it opens, and the
//! IDEs get it from their own MCP config (see [`install`]), so an agent in
//! Cursor, Claude Code, Codex, VS Code or Antigravity can search the whole
//! project - every folder of it, plus past prompts, notes and agent transcripts
//! - not just the folder it was opened in.
//!
//! Which project a call reads comes from, in order: the tool's `folder`
//! argument, `--folder`, the workspace roots the client reports, and the
//! directory the client started us in. A workspace that is not in a monitored
//! project gets a one-line answer saying so, which is what makes it safe to
//! register once per IDE rather than per project.
//!
//! Only JSON-RPC goes to stdout; anything worth logging goes to the app log.

pub mod install;

use std::io::{BufRead, Write};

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
     folder of it (a frontend and a backend can be separate folders), plus past prompts, notes \
     and agent transcripts. Call `project_context` once at the start of a task for the \
     project's folders, goal and where the work left off - and whenever the user mentions their \
     notes: the notes they wrote in OpenPrompt are there, not in any memory of your own. Call \
     `search_project` to find code or earlier work anywhere in the project, including folders \
     outside this workspace.";

struct Server {
    /// `--folder`: the workspace Agent Mode started this session in.
    folder: Option<String>,
    /// The client can tell us its workspace roots.
    roots_capable: bool,
    /// Folder paths from the last `roots/list` answer.
    roots: Vec<String>,
}

/// Serve MCP on stdin/stdout until the client closes stdin.
pub fn run(args: impl Iterator<Item = String>) {
    let mut folder = None;
    let mut args = args;
    while let Some(a) = args.next() {
        if a == "--folder" {
            folder = args.next().filter(|f| !f.trim().is_empty());
        }
    }
    let mut server = Server {
        folder,
        roots_capable: false,
        roots: vec![],
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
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
            if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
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
            }
            return vec![];
        };
        let notification = msg.get("id").is_none_or(Value::is_null);
        match method {
            "initialize" => {
                self.roots_capable = msg["params"]["capabilities"]["roots"].is_object();
                let asked = msg["params"]["protocolVersion"].as_str().unwrap_or("");
                let protocol = PROTOCOLS
                    .iter()
                    .find(|p| **p == asked)
                    .unwrap_or(&PROTOCOLS[0]);
                vec![result(
                    &id,
                    json!({
                        "protocolVersion": protocol,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": NAME,
                            "title": "OpenPrompt project index",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                        "instructions": INSTRUCTIONS,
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
            "tools/list" => vec![result(&id, json!({ "tools": tools() }))],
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
    fn call(&self, name: &str, args: &Value) -> Option<(String, bool)> {
        if name != "project_context" && name != "search_project" {
            return None;
        }
        let arg_folder = args["folder"]
            .as_str()
            .map(str::trim)
            .filter(|f| !f.is_empty());
        let (project, here) = match self.project(arg_folder) {
            Ok(found) => found,
            Err(why) => return Some((why, true)),
        };
        Some(match name {
            "project_context" => (crate::context::project_brief(&project, Some(&here)), false),
            _ => {
                let query = args["query"].as_str().map(str::trim).unwrap_or("");
                if query.is_empty() {
                    return Some(("Say what to search for in `query`.".into(), true));
                }
                let limit = args["limit"].as_u64().unwrap_or(5) as usize;
                (crate::context::search_index(&project, query, limit), false)
            }
        })
    }

    /// The project a call reads and the folder it was resolved from, trying
    /// every way the client can have told us where it is working.
    fn project(&self, arg_folder: Option<&str>) -> Result<(String, String), String> {
        // The folder the agent names comes first. A model guesses it, though -
        // VS Code's passed the parent of a multi-folder workspace - so when it
        // leads nowhere, the workspace the client itself reports still counts.
        let cwd = std::env::current_dir()
            .ok()
            .map(|d| crate::paths::plain(&d.to_string_lossy()));
        let candidates = arg_folder
            .map(str::to_string)
            .into_iter()
            .chain(self.folder.iter().cloned())
            .chain(self.roots.iter().cloned())
            .chain(cwd);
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
        Err(first_err
            .unwrap_or_else(|| "Pass the absolute path of your workspace as `folder`.".to_string()))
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

fn tools() -> Value {
    let folder = json!({
        "type": "string",
        "description": "Absolute path of the workspace folder you are working in.",
    });
    json!([
        {
            "name": "project_context",
            "title": "OpenPrompt project context",
            "description": "The saved context of the OpenPrompt project this workspace belongs \
                to: the notes the user wrote in OpenPrompt, the project's goal and instructions, \
                every folder of the project, its tech stack, and where the work left off. Read it \
                at the start of a task, and whenever the user mentions their notes.",
            "inputSchema": { "type": "object", "properties": { "folder": folder } },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "search_project",
            "title": "Search the OpenPrompt project index",
            "description": "Search the OpenPrompt index of this project - source files from \
                every folder of the project, past prompts, notes and agent transcripts - and \
                get the best-matching excerpts with their paths. Use it to find code outside \
                your working folder, or how something was done before. Search with \
                identifiers, file names and distinctive words.",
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
                },
                "required": ["query"],
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
    ])
}

/// The server entry for an ACP `session/new` in `cwd`: the index of the
/// project that folder belongs to, or nothing when it belongs to none.
pub fn acp_servers(cwd: &str) -> Value {
    let folder = crate::paths::plain(cwd);
    if crate::context::shared_project(&folder).is_err() {
        return json!([]);
    }
    // The same copy the IDEs run, so a session never holds the app's own exe.
    let exe = install::server_exe();
    if exe.is_empty() {
        return json!([]);
    }
    json!([{
        "name": NAME,
        "command": exe,
        "args": [FLAG, "--folder", folder],
        "env": [],
    }])
}

/// True for a permission request about one of this server's tools. They only
/// read the index, so a read-only session may still run them.
pub fn is_own_tool(permission: &Value) -> bool {
    let call = permission["toolCall"].to_string().to_ascii_lowercase();
    call.contains(NAME) && (call.contains("search_project") || call.contains("project_context"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server {
            folder: None,
            roots_capable: false,
            roots: vec![],
        }
    }

    fn call(s: &mut Server, id: i64, method: &str, params: Value) -> Vec<Value> {
        s.handle(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
    }

    /// The handshake a client does before anything else.
    #[test]
    fn initialize_negotiates_and_lists_the_tools() {
        let mut s = server();
        let r = call(
            &mut s,
            1,
            "initialize",
            json!({ "protocolVersion": "2025-03-26", "capabilities": {} }),
        );
        assert_eq!(r[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r[0]["result"]["serverInfo"]["name"], NAME);
        assert!(r[0]["result"]["capabilities"]["tools"].is_object());
        // an unknown version gets the newest we speak
        let r = call(
            &mut s,
            2,
            "initialize",
            json!({ "protocolVersion": "1999-01-01" }),
        );
        assert_eq!(r[0]["result"]["protocolVersion"], PROTOCOLS[0]);

        let r = call(&mut s, 3, "tools/list", json!({}));
        let names: Vec<&str> = r[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["project_context", "search_project"]);
        assert_eq!(call(&mut s, 4, "ping", json!({}))[0]["result"], json!({}));
        assert_eq!(
            call(&mut s, 5, "resources/list", json!({}))[0]["error"]["code"],
            -32601
        );
        assert_eq!(
            call(&mut s, 6, "tools/call", json!({ "name": "rm_rf" }))[0]["error"]["code"],
            -32602
        );
    }

    /// Notifications get no reply, except that a roots-capable client is asked
    /// for its roots - and the answer is kept.
    #[test]
    fn roots_are_asked_for_and_kept() {
        let mut s = server();
        let init = json!({ "capabilities": { "roots": { "listChanged": true } } });
        call(&mut s, 1, "initialize", init);
        let asked = s.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        assert_eq!(asked, vec![roots_request()]);
        assert!(s
            .handle(&json!({ "jsonrpc": "2.0", "method": "notifications/cancelled" }))
            .is_empty());
        s.handle(
            &json!({ "jsonrpc": "2.0", "id": ROOTS_ID, "result": { "roots": [
                { "uri": "file:///c%3A/code/shop", "name": "shop" },
                { "uri": "file:///home/me/app" },
                { "uri": "https://not-a-folder" },
            ]}}),
        );
        assert_eq!(s.roots, ["c:/code/shop", "/home/me/app"]);

        // a client without roots is never asked
        let mut plain = server();
        call(&mut plain, 1, "initialize", json!({ "capabilities": {} }));
        assert!(plain
            .handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .is_empty());
    }

    /// A workspace in no project is told so as a tool error, not a crash.
    #[test]
    fn an_unknown_workspace_is_a_tool_error() {
        let mut s = server();
        let missing = "/definitely/not/an/openprompt/project";
        let r = call(
            &mut s,
            1,
            "tools/call",
            json!({ "name": "search_project", "arguments": { "query": "login", "folder": missing } }),
        );
        assert_eq!(r[0]["result"]["isError"], true);
        let text = r[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(missing), "{text}");
    }

    #[test]
    fn file_uris_become_folders() {
        assert_eq!(
            folder_from_uri("file:///C:/a%20b/c").as_deref(),
            Some("C:/a b/c")
        );
        assert_eq!(
            folder_from_uri("file://localhost/srv/x").as_deref(),
            Some("/srv/x")
        );
        assert_eq!(folder_from_uri("vscode-remote://x"), None);
    }

    /// Our tools are recognised in a permission request; others are not.
    #[test]
    fn own_tools_are_recognised() {
        let ours = json!({ "toolCall": { "title": "mcp__openprompt__search_project" } });
        assert!(is_own_tool(&ours));
        let theirs = json!({ "toolCall": { "title": "mcp__github__search_code" } });
        assert!(!is_own_tool(&theirs));
        assert!(!is_own_tool(
            &json!({ "toolCall": { "title": "Edit src/openprompt.rs" } })
        ));
    }
}
