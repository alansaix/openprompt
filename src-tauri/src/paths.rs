//! Cross-platform filesystem roots (macOS, Windows, Linux).

use std::path::PathBuf;

/// User home: `HOME` (Unix) or `USERPROFILE` (Windows).
pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    if let Ok(h) = std::env::var("USERPROFILE") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    PathBuf::from(".")
}

/// App data dir: `~/.openprompt` on all platforms.
///
/// The one-time rename below is a data migration, not a name we still use:
/// builds before the rename wrote to `~/.aipub-agent`, and dropping this line
/// would strand those users' projects and prompt history. Safe to delete once
/// no installed client predates the rename.
pub fn app_data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let new = home_dir().join(".openprompt");
        let old = home_dir().join(".aipub-agent");
        if !new.exists() && old.exists() {
            let _ = std::fs::rename(&old, &new);
        }
        new
    })
    .clone()
}

/// Normalize path separators so source matching works on Windows (`\` → `/`).
pub fn path_slash(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Transcript roots shared by Cursor / Claude / Antigravity / Codex on every OS.
pub fn transcript_roots() -> Vec<PathBuf> {
    let h = home_dir();
    let mut roots = vec![
        h.join(".cursor").join("projects"),
        h.join(".claude").join("projects"),
        // Codex CLI, IDE extension and Desktop all write rollout files here
        h.join(".codex").join("sessions"),
    ];
    // Antigravity keeps a separate data dir per surface: the agent manager
    // writes ~/.gemini/antigravity, the CLI antigravity-cli, the IDE
    // antigravity-ide — each with its own brain/ transcripts.
    for v in ["antigravity", "antigravity-cli", "antigravity-ide"] {
        roots.push(h.join(".gemini").join(v).join("brain"));
    }
    roots.push(cowork_sessions_dir());
    roots
}

/// Claude Desktop / Cowork local agent sessions. Each session carries its own
/// sandboxed `.claude/projects/*.jsonl` transcript in here.
fn cowork_sessions_dir() -> PathBuf {
    let h = home_dir();
    let base = if cfg!(target_os = "macos") {
        h.join("Library").join("Application Support").join("Claude")
    } else if cfg!(windows) {
        h.join("AppData").join("Roaming").join("Claude")
    } else {
        h.join(".config").join("Claude")
    };
    base.join("local-agent-mode-sessions")
}
