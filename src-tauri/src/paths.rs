//! Cross-platform filesystem roots (macOS, Windows, Linux).

use std::path::{Path, PathBuf};

/// Load KEY=VALUE pairs from a project `.env`. Existing process env always wins.
pub fn load_dotenv() {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(".env"));
        candidates.push(cwd.join("..").join(".env"));
    }
    // `cargo run` / tauri from `src-tauri/`
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(".env"),
    );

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

/// This program as something else should launch it later - an IDE starting
/// the MCP server, Claude Code running a hook. Inside an AppImage,
/// `current_exe` is the image's mount (`/tmp/.mount_XXXX/usr/bin/…`), gone
/// once the app quits and different every launch; `$APPIMAGE` is the file
/// the user actually runs.
pub fn stable_exe() -> std::io::Result<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(image) = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Ok(image);
    }
    std::env::current_exe()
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
        // Owner-only: the dir holds the sealed credentials, the prompt index
        // and the settings. Windows profile dirs are already per-user ACL'd.
        let _ = std::fs::create_dir_all(&new);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o700));
        }
        new
    })
    .clone()
}

/// Append one stamped line to `~/.openprompt/openprompt.log`.
///
/// The only writer: the same dozen lines used to be pasted into every module
/// that had something to report, each with its own name.
pub fn log_line(msg: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(app_data_dir().join("openprompt.log"))
    {
        let _ = writeln!(f, "{} {msg}", crate::store::now_ms());
    }
}

/// Normalize path separators so source matching works on Windows (`\` → `/`).
pub fn path_slash(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// A path `File::open` can use past the classic 260-character limit.
///
/// Short paths are returned unchanged. Only a long absolute Windows path is
/// rewritten with the `\\?\` prefix, which is the difference between a deep
/// file being captured and `read_dir` silently skipping its folder.
pub fn readable(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if s.starts_with(r"\\?\") || !path.is_absolute() || s.len() < 240 {
            return path.to_path_buf();
        }
        if let Some(rest) = s.strip_prefix(r"\\") {
            return PathBuf::from(format!(r"\\?\UNC\{rest}"));
        }
        return PathBuf::from(format!(r"\\?\{s}"));
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Drop the `\\?\` prefix so a path can be compared with one an IDE wrote.
pub fn logical_path(path: &Path) -> PathBuf {
    PathBuf::from(plain(&path.to_string_lossy()))
}

/// A Windows extended-length path written the ordinary way.
///
/// `canonicalize` returns the verbatim form - `\\?\C:\…`, or `\\?\UNC\srv\share`
/// for a network path. Nothing else on the machine speaks it: an IDE transcript
/// reports `C:\…`, and `Path::starts_with` compares prefix *components*, so
/// `VerbatimDisk('C')` never matches `Disk('C')`. A folder stored verbatim
/// therefore matches nothing that is ever captured, and every prompt in it is
/// dropped as "folder not watched". No-op off Windows.
pub fn plain(path: &str) -> String {
    if !cfg!(windows) {
        return path.to_string();
    }
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
}

/// Same folder, one spelling: no `\\?\`, `/` separators, no trailing slash,
/// lowercase drive letter. Mini-git and transcript edits use this so
/// `C:\proj`, `C:/proj`, and `\\?\C:\proj\` are one tree.
pub fn folder_key(path: &str) -> String {
    let s = plain(path).replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if let Some((d, rest)) = s.split_once(':') {
        if d.len() == 1 && d.chars().all(|c| c.is_ascii_alphabetic()) {
            return format!("{}:{rest}", d.to_ascii_lowercase());
        }
    }
    s
}

/// Relative path of `path` inside `folder` (`/` separators).
/// Absolute paths must sit under `folder`. Relative paths are returned as-is
/// (Windows IDEs often report `src/a.ts` instead of `C:\proj\src\a.ts`).
pub fn relative_to(folder: &str, path: &str) -> Option<String> {
    let folder = folder_key(folder);
    let raw = plain(path).replace('\\', "/");
    let absolute = Path::new(&raw).is_absolute() || raw.starts_with('/');
    if absolute {
        let path = folder_key(&raw);
        let rel = path.strip_prefix(&folder)?;
        let rel = rel.trim_start_matches('/');
        if rel.is_empty() || rel.split('/').any(|s| s == "..") {
            return None;
        }
        return Some(rel.to_string());
    }
    let rel = raw.trim_start_matches('/');
    if rel.is_empty() || Path::new(rel).is_absolute() || rel.split('/').any(|s| s == "..") {
        return None;
    }
    Some(rel.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_to_accepts_relative_and_slash_variants() {
        assert_eq!(
            relative_to("/Users/a/p", "/Users/a/p/src/a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(
            relative_to("/Users/a/p", "src/a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(relative_to("/Users/a/p", "/tmp/other.ts"), None);
        if cfg!(windows) {
            assert_eq!(
                relative_to(r"C:\Users\a\p", r"C:/Users/a/p/src/a.ts").as_deref(),
                Some("src/a.ts")
            );
            assert_eq!(folder_key(r"\\?\C:\Users\a\p\"), "c:/Users/a/p");
            assert_eq!(folder_key(r"C:\Users\a\p"), folder_key(r"C:/Users/a/p/"));
        }
    }
}

/// Transcript roots shared by Cursor / Claude / Antigravity / Codex / VS Code on every OS.
pub fn transcript_roots() -> Vec<PathBuf> {
    let h = home_dir();
    let mut roots = vec![
        h.join(".cursor").join("projects"),
        h.join(".claude").join("projects"),
        // Codex CLI, IDE extension and Desktop all write rollout files here
        h.join(".codex").join("sessions"),
    ];
    // Antigravity: one data dir per surface (agent manager, CLI, IDE).
    for v in ["antigravity", "antigravity-cli", "antigravity-ide"] {
        roots.push(h.join(".gemini").join(v).join("brain"));
    }
    roots.push(cowork_sessions_dir());
    // VS Code: chat sessions live in the per-workspace storage of each install.
    for code in ["Code", "Code - Insiders"] {
        roots.push(code_user_dir(code).join("User").join("workspaceStorage"));
    }
    // ...and, on the Copilot agent host, as Copilot SDK sessions.
    roots.push(h.join(".copilot").join("session-state"));
    roots
}

/// VS Code's user-data dir for one install (`Code`, `Code - Insiders`).
pub(crate) fn code_user_dir(name: &str) -> PathBuf {
    let h = home_dir();
    if cfg!(target_os = "macos") {
        h.join("Library").join("Application Support").join(name)
    } else if cfg!(windows) {
        std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| h.join("AppData").join("Roaming"))
            .join(name)
    } else {
        h.join(".config").join(name)
    }
}

/// Claude Desktop / Cowork local agent session transcripts.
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
