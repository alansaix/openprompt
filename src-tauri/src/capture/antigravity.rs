//! Antigravity transcript format. Every surface writes the same
//! `brain/<uuid>/.system_generated/logs/transcript.jsonl`, but each surface
//! keeps its own data dir: `~/.gemini/antigravity` (agent manager),
//! `~/.gemini/antigravity-cli`, `~/.gemini/antigravity-ide`.
//!
//! The transcript never names a workspace — the brain dir is a UUID — so
//! folder attribution happens in watch.rs: the first edit in a session proves
//! the workspace and later prompts inherit it.

use serde_json::Value;

use super::parse::{strip_tag, Change, Edit};

pub fn matches(path: &str) -> bool {
    // "antigravity" without the trailing '/' so -cli and -ide match too
    path.contains("/.gemini/antigravity")
        && path.contains("/brain/")
        && path.ends_with("/logs/transcript.jsonl")
}

pub fn prompt(line: &Value) -> Option<String> {
    if line["type"].as_str() != Some("USER_INPUT") {
        return None;
    }
    if line["source"].as_str() != Some("USER_EXPLICIT") {
        return None;
    }
    let t = line["content"].as_str()?;
    strip_tag(t, "<USER_REQUEST>", "</USER_REQUEST>")
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// Antigravity writes a prose CODE_ACTION step naming the file.
pub fn edits(line: &Value) -> Vec<Edit> {
    if line["type"].as_str() != Some("CODE_ACTION") {
        return vec![];
    }
    let Some(c) = line["content"].as_str() else {
        return vec![];
    };
    // the diff block is only there once the write completed, and it is
    // truncated to the changed hunks — enough to know *which* file
    // changed, not enough to rebuild it
    if !c.contains("[diff_block_start]") {
        return vec![];
    }
    // "The following changes were made by the <tool> tool to: <path>.
    //  If relevant, proactively run…"
    let Some(rest) = c.split(" tool to: ").nth(1) else {
        return vec![];
    };
    let path = rest
        .split(". If relevant")
        .next()
        .unwrap_or(rest)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.');
    if path.is_empty() {
        return vec![];
    }
    vec![Edit {
        path: path.to_string(),
        before: None,
        change: hunk_to_change(c).unwrap_or(Change::Touch),
    }]
}

/// Rebuild both sides of Antigravity's `[diff_block_start] … [diff_block_end]`
/// hunk — ' ' context, '-' removed, '+' added, '\' no-newline marker — so the
/// truncated diff becomes a plain substitution, which the recorder can reverse
/// off the file on disk to recover its pre-edit content.
// ponytail: one hunk only. Reversing several independently would rebuild a
// state the file never had, and a wrong `before` is a wrong revert — so a
// multi-hunk step falls back to Touch (no diff on that one step, exact after).
fn hunk_to_change(content: &str) -> Option<Change> {
    let block = strip_tag(content, "[diff_block_start]", "[diff_block_end]")?;
    let (mut old, mut new) = (Vec::new(), Vec::new());
    let mut hunks = 0;
    for l in block.lines() {
        // the header is "@@ -a,b +c,d @@", so only a line start delimits hunks
        if l.starts_with("@@") {
            hunks += 1;
            if hunks > 1 {
                return None;
            }
            continue;
        }
        if hunks == 0 {
            continue; // preamble before the first hunk
        }
        match l.chars().next() {
            Some('-') => old.push(&l[1..]),
            Some('+') => new.push(&l[1..]),
            Some(' ') => {
                old.push(&l[1..]);
                new.push(&l[1..]);
            }
            _ => {} // "\ No newline at end of file", blank separators
        }
    }
    if old == new || old.is_empty() || new.is_empty() {
        return None;
    }
    Some(Change::Replace {
        old: old.join("\n"),
        new: new.join("\n"),
        all: false,
    })
}
