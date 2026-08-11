//! Cross-platform filesystem roots (macOS, Windows, Linux).

use std::path::{Path, PathBuf};

/// Load KEY=VALUE pairs from a project `.env` into the process env.
///
/// Vite only injects `VITE_*` into the webview; Rust reads `std::env` directly.
/// Without this, `OPENPROMPT_API_BASE` in `.env` is ignored and the app keeps
/// calling https://openprompt.tech. Existing process env always wins.
pub fn load_dotenv() {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(".env"));
        candidates.push(cwd.join("..").join(".env"));
    }
    // `cargo run` / tauri from `src-tauri/`
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join(".env"));

    for path in candidates {
        if apply_dotenv(&path) {
            break;
        }
    }
}

fn apply_dotenv(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || std::env::var_os(key).is_some() {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'');
        // SAFETY: called once at process start, before other threads.
        unsafe { std::env::set_var(key, value) };
    }
    true
}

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
    // antigravity-ide - each with its own brain/ transcripts.
    for v in ["antigravity", "antigravity-cli", "antigravity-ide"] {
        roots.push(h.join(".gemini").join(v).join("brain"));
    }
    roots.push(cowork_sessions_dir());
    roots
}

/// Claude Desktop / Cowork local agent sessions. Each session carries its own sandboxed `.claude/projects/*.jsonl` transcript in here.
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
