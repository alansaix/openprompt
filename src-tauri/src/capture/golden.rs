//! Golden tests for the capture pipeline, one fixture per IDE per OS.
//!
//! Every file in `src-tauri/fixtures/capture/` is a transcript as the IDE
//! writes it on that OS - its path, the folder the sidecar names, the raw
//! JSONL lines - together with what OpenPrompt must make of it: the prompts,
//! the project each lands in, the files each turn edited and where each is
//! tracked. The harness runs the same decisions live capture runs
//! (`source_for` → `extract_prompt` / `extract_edits` → workspace → project →
//! `relative_to`), with the volume's case rule set by the fixture, so the
//! Windows and Linux rules are checked on a Mac and the Mac rule on Linux.
//!
//! A change anywhere that alters what one tool's transcript yields on one OS
//! fails here, on every host, before it ships. Changing a fixture's
//! expectation is a deliberate act; a new IDE shape is a new fixture, not a
//! new test.
//!
//! Fixture fields:
//! - `transcript`: the transcript path as spelt on that OS
//! - `source`: the capture source the path must dispatch to
//! - `case_insensitive`: the volume's case rule (Windows and macOS: true)
//! - `watched`: `{ folder: project id }` - the projects' connected folders
//! - `session_folder`: what the sidecar names (`workspace.json`, `workspace.yaml`,
//!   `session_meta`, the Cursor project dir), read live from disk; `null` when
//!   the tool has none. Lines that name their own folder (Claude's `cwd`) win.
//! - `lines`: the JSONL objects, in order
//! - `expect.prompts`: `{ text, folder, project }` per captured prompt;
//!   `folder` and `project` null when it is saved unassigned or dropped
//! - `expect.edits`: `{ path, folder, rel, change }` per reported edit;
//!   `folder`/`rel` null when it is outside every watched folder
//! - `expect.turn_ends`: how many lines end a turn

use std::path::Path;

use serde_json::{json, Value};

use super::parse::{extract_edits, extract_folder, extract_prompt, source_for, turn_ended, Change};
use super::watch::{edit_folder, folder_mentioned, holds_watched};
use crate::paths::{path_slash, relative_to, with_case_rule};
use crate::store::{project_for_folder, watched_spelling};

fn fixtures_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("capture")
}

fn change_kind(c: &Change) -> &'static str {
    match c {
        Change::Write(_) => "write",
        Change::Replace { .. } => "replace",
        Change::Delete => "delete",
        Change::Touch => "touch",
    }
}

/// Run one fixture through the pipeline and return what it yields.
fn run(fx: &Value) -> Value {
    let transcript = Path::new(fx["transcript"].as_str().expect("transcript"));
    let slash = path_slash(transcript);
    // Copilot's dispatch reads `workspace.yaml` to tell VS Code's chats from
    // the CLI's; the path rule alone is what a fixture can check.
    let source = source_for(transcript)
        .or_else(|| super::copilot::matches(&slash).then_some("vscode"))
        .unwrap_or("none");
    let watched: Vec<(String, String)> = fx["watched"]
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(f, p)| (f.clone(), p.as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut projects: Vec<Value> = Vec::new();
    for (folder, id) in &watched {
        match projects.iter_mut().find(|p| p["id"] == *id) {
            Some(p) => p["folders"].as_array_mut().unwrap().push(json!(folder)),
            None => projects.push(json!({ "id": id, "folders": [folder] })),
        }
    }
    let store = json!({ "projects": projects });
    let session_folder = fx["session_folder"].as_str().map(str::to_string);

    let mut prompts = Vec::new();
    let mut edits = Vec::new();
    let mut turn_ends = 0;
    // The workspace this transcript proved so far (`TRANSCRIPT_FOLDER` live).
    let mut remembered: Option<String> = None;
    for line in fx["lines"].as_array().expect("lines") {
        let raw = serde_json::to_string(line).unwrap();
        // `watch::workspace`: the line's folder unless it only holds watched
        // folders, else the proof; `folder_hint`: else a mention in the line.
        let named = extract_folder(source, transcript, line).or_else(|| session_folder.clone());
        let own = match &named {
            Some(f) if !holds_watched(&watched, f) => Some(watched_spelling(&store, f)),
            _ => None,
        };
        let mentioned = || folder_mentioned(&raw, &watched).map(|(f, _)| f);
        let folder = own
            .clone()
            .or_else(|| remembered.clone())
            .or_else(mentioned);
        if own.is_none() {
            if let Some(f) = &folder {
                remembered = Some(f.clone());
            }
        }
        if let Some(text) = extract_prompt(source, line) {
            let project = folder
                .as_deref()
                .and_then(|f| project_for_folder(&store, f));
            prompts.push(json!({ "text": text, "folder": folder, "project": project }));
        }
        for e in extract_edits(source, line) {
            let folder = edit_folder(&store, named.as_deref(), &e.path);
            let rel = folder.as_deref().and_then(|f| relative_to(f, &e.path));
            if let Some(f) = &folder {
                remembered = Some(f.clone());
            }
            edits.push(json!({
                "path": e.path, "folder": folder, "rel": rel, "change": change_kind(&e.change),
            }));
        }
        if turn_ended(source, line) {
            turn_ends += 1;
        }
    }
    json!({
        "source": source,
        "prompts": prompts,
        "edits": edits,
        "turn_ends": turn_ends,
    })
}

#[test]
fn every_fixture_yields_what_it_expects() {
    let dir = fixtures_dir();
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    assert!(files.len() >= 12, "fixtures missing from {}", dir.display());
    let mut failures = Vec::new();
    for file in &files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let fx: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let fold = fx["case_insensitive"].as_bool().expect("case_insensitive");
        let got = with_case_rule(fold, || run(&fx));
        let mut want = fx["expect"].clone();
        want["source"] = fx["source"].clone();
        if got != want {
            failures.push(format!(
                "--- {name}\nwant: {}\ngot:  {}",
                serde_json::to_string_pretty(&want).unwrap(),
                serde_json::to_string_pretty(&got).unwrap()
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The transcript paths of every IDE on every OS dispatch to their source,
/// and nothing else does.
#[test]
fn transcript_paths_dispatch_on_every_os() {
    let s = |p: &str| source_for(Path::new(p));
    // macOS
    assert_eq!(
        s("/Users/dev/.cursor/projects/Users-dev-Desktop-App/agent-transcripts/a/a.jsonl"),
        Some("cursor")
    );
    assert_eq!(
        s("/Users/dev/.claude/projects/-Users-dev-Desktop-App/a.jsonl"),
        Some("claude")
    );
    assert_eq!(
        s("/Users/dev/.codex/sessions/2026/10/04/rollout-2026-10-04T14-11-45-x.jsonl"),
        Some("codex")
    );
    assert_eq!(
        s("/Users/dev/.gemini/antigravity-ide/brain/u/.system_generated/logs/transcript.jsonl"),
        Some("antigravity")
    );
    assert_eq!(
        s("/Users/dev/Library/Application Support/Code/User/workspaceStorage/h/chatSessions/s.jsonl"),
        Some("vscode")
    );
    assert_eq!(
        s("/Users/dev/Library/Application Support/Claude/local-agent-mode-sessions/x/.claude/projects/p/a.jsonl"),
        Some("claude")
    );
    // Windows: backslashes, a drive letter, and the `\\?\` form a deep path takes
    assert_eq!(
        s(r"C:\Users\dev\.cursor\projects\c--Users-dev-Desktop-App\agent-transcripts\a\a.jsonl"),
        Some("cursor")
    );
    assert_eq!(
        s(r"C:\Users\dev\.claude\projects\C--Users-dev-Desktop-App\a.jsonl"),
        Some("claude")
    );
    assert_eq!(
        s(r"\\?\C:\Users\dev\.claude\projects\C--Users-dev-Desktop-App\a.jsonl"),
        Some("claude")
    );
    assert_eq!(
        s(r"C:\Users\dev\.codex\sessions\2026\10\04\rollout-2026-10-04T14-11-45-x.jsonl"),
        Some("codex")
    );
    assert_eq!(
        s(r"C:\Users\dev\.gemini\antigravity\brain\u\.system_generated\logs\transcript.jsonl"),
        Some("antigravity")
    );
    assert_eq!(
        s(r"C:\Users\dev\AppData\Roaming\Code\User\workspaceStorage\h\chatSessions\s.jsonl"),
        Some("vscode")
    );
    assert!(super::copilot::matches(&path_slash(Path::new(
        r"C:\Users\dev\.copilot\session-state\abc\events.jsonl"
    ))));
    // Linux
    assert_eq!(
        s("/home/dev/.cursor/projects/home-dev-app/agent-transcripts/a.jsonl"),
        Some("cursor")
    );
    assert_eq!(
        s("/home/dev/.config/Code/User/workspaceStorage/h/chatSessions/s.jsonl"),
        Some("vscode")
    );
    assert!(super::copilot::matches(
        "/home/dev/.copilot/session-state/abc/events.jsonl"
    ));
    // not transcripts
    assert_eq!(
        s("/Users/dev/.cursor/projects/Users-dev-App/agent-transcripts/a/subagents/b.jsonl"),
        None
    );
    assert_eq!(s("/Users/dev/.claude/projects/-Users-dev-App/a.json"), None);
    assert_eq!(s("/Users/dev/.codex/sessions/2026/10/04/notes.jsonl"), None);
    assert_eq!(
        s("/Users/dev/.gemini/antigravity/brain/u/other.jsonl"),
        None
    );
    assert_eq!(
        s(r"C:\Users\dev\.copilot\session-state\abc\other.jsonl"),
        None
    );
}
