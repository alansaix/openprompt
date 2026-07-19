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

/// App data dir: `~/.aipub-agent` on all platforms.
pub fn app_data_dir() -> PathBuf {
    home_dir().join(".aipub-agent")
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
