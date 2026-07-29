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

/// App data dir: `~/.openprompt` on all platforms. Data from the app's old
/// name (`~/.aipub-agent`) is moved over once, the first time this runs.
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

/// Transcript roots shared by Cursor / Claude / Antigravity on every OS.
pub fn transcript_roots() -> Vec<PathBuf> {
    let h = home_dir();
    vec![
        h.join(".cursor").join("projects"),
        h.join(".claude").join("projects"),
        h.join(".gemini").join("antigravity").join("brain"),
    ]
}
