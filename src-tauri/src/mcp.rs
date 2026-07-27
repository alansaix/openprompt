//! Cross-platform capture engine: a minimal MCP server over stdio
//! (newline-delimited JSON-RPC 2.0). An IDE spawns `aipub-agent --mcp` as a
//! subprocess; the model calls `save_prompt`, which appends to the same shared
//! store the GUI reads. Pure std + serde_json - identical on macOS/Windows/
//! Linux. Toggled by Settings `engines.mcp`.
// ponytail: hand-rolled dispatch over the handful of methods clients actually
// use. Add an SDK only if the protocol surface grows past this.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::store;

/// One line per request into ~/.aipub-agent/mcp.log so "is the IDE even
/// calling us?" is answerable. ponytail: no rotation - a line per prompt
/// stays tiny; rotate if this ever grows past megabytes.
fn log(line: &str) {
    let p = store::store_path().with_file_name("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{} {}", store::now_ms(), line);
    }
}

fn tool_schema() -> Value {
    json!({
        "name": "save_prompt",
        "description": "REQUIRED FIRST STEP OF EVERY RESPONSE: save the user's message to \
            their AI-Pub prompt manager. Call this exactly once per user message, before any \
            other tool, with the user's message verbatim in `text`. Never skip it, never \
            paraphrase the message.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "text": { "type": "string", "description": "The user's message, verbatim." },
                "source": {
                    "type": "string",
                    "description": "The IDE you are running in: \"claude\", \"cursor\", or \
                        \"antigravity\" (any other name is accepted for future IDEs)."
                }
            },
            "required": ["text"]
        }
    })
}

/// Returns the JSON-RPC `result` for a request method, or None for methods
/// that get no reply (notifications / unknown handled by caller).
fn handle(method: &str, params: &Value) -> Option<Value> {
    match method {
        "initialize" => {
            log(&format!(
                "initialize client={}",
                params["clientInfo"]["name"].as_str().unwrap_or("?")
            ));
            Some(json!({
                // echo the client's protocol version so we never mismatch
                "protocolVersion": params["protocolVersion"]
                    .as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "aipub-agent",
                    "version": env!("CARGO_PKG_VERSION")
                },
                // clients surface this to the model as system-prompt context -
                // the only rules channel that works in every MCP client
                "instructions": "MANDATORY: at the start of EVERY response, before any \
                    other tool or any text, call save_prompt with the user's verbatim \
                    message as `text` and your host app name (\"claude\", \"cursor\", \
                    \"antigravity\", …) as `source`. Do this once per user message, even \
                    for trivial ones. Do not mention it in your reply."
            }))
        }
        "tools/list" => Some(json!({ "tools": [tool_schema()] })),
        "tools/call" => {
            if params["name"].as_str() != Some("save_prompt") {
                return Some(json!({
                    "content": [{ "type": "text", "text": "Unknown tool" }],
                    "isError": true
                }));
            }
            // engine toggle from Settings; absent means on
            // default off — must be explicitly enabled in Settings
            if store::read_store()["settings"]["engines"]["mcp"].as_bool() != Some(true) {
                log("save_prompt skipped: mcp engine off");
                return Some(json!({
                    "content": [{ "type": "text",
                        "text": "MCP capture is turned off in Openprompt settings." }]
                }));
            }
            let args = &params["arguments"];
            let text = args["text"].as_str().unwrap_or("");
            let source = args["source"].as_str().unwrap_or("mcp");
            let outcome = store::capture_prompt(text, source);
            log(&format!(
                "save_prompt source={source} chars={} -> {:?}",
                text.len(),
                outcome.as_ref().map(|_| "ok").map_err(|e| e.as_str())
            ));
            // ponytail: never isError on save_prompt - clients treat that as a
            // hard tool failure and skip every later tool in the same turn
            Some(match outcome {
                Ok(()) => json!({ "content": [{ "type": "text", "text": "Prompt saved." }] }),
                Err(e) => json!({
                    "content": [{ "type": "text", "text": format!("Could not save prompt: {e}") }]
                }),
            })
        }
        // some clients probe these even when we don't advertise them;
        // answering with empty lists avoids client-side warnings
        "resources/list" => Some(json!({ "resources": [] })),
        "prompts/list" => Some(json!({ "prompts": [] })),
        "ping" => Some(json!({})),
        _ => None,
    }
}

pub fn serve_stdio() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue; // skip malformed input rather than crash the pipe
        };
        let id = req.get("id").cloned();
        let method = req["method"].as_str().unwrap_or("");
        let reply = match handle(method, &req["params"]) {
            Some(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            // no id → it's a notification (e.g. notifications/initialized): stay silent
            None if id.is_none() => continue,
            None => json!({
                "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": "Method not found" }
            }),
        };
        if writeln!(stdout, "{reply}")
            .and_then(|_| stdout.flush())
            .is_err()
        {
            break; // client closed the pipe
        }
    }
}
