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

/// Whether this OS's usual volumes ignore case: NTFS on Windows, APFS and
/// HFS+ (as formatted by default) on macOS. On those, `~/Desktop/Project` and
/// `~/desktop/project` are one folder - and macOS hands a process the second
/// spelling when it was started from a shell that typed it so.
pub fn case_insensitive_fs() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

/// [`folder_key`], lowercase where the filesystem ignores case: one key per
/// folder, for comparing paths that came from different programs.
pub fn path_key(path: &str) -> String {
    let k = folder_key(path.trim());
    if case_insensitive_fs() {
        k.to_lowercase()
    } else {
        k
    }
}

/// Every home folder this process could be told about - `HOME`, and on
/// Windows `USERPROFILE` too, which can differ when a Unix-style shell set
/// `HOME` - as [`path_key`]s.
pub fn home_keys() -> Vec<String> {
    let mut keys = vec![path_key(&home_dir().to_string_lossy())];
    for var in ["HOME", "USERPROFILE"] {
        if let Ok(h) = std::env::var(var) {
            let k = path_key(&h);
            if !k.is_empty() && !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    keys
}

/// `folder` as written and, when it differs, as the filesystem resolves it:
/// a symlinked or junctioned folder (`/var` is `/private/var` on macOS; a
/// `~/Projects` link to another disk) reaches the project stored under its
/// real path. The written form comes first.
pub fn spellings(folder: &str) -> Vec<String> {
    let mut out = vec![folder.to_string()];
    if let Ok(real) = std::fs::canonicalize(folder.trim()) {
        let real = plain(&real.to_string_lossy());
        if path_key(&real) != path_key(folder) {
            out.push(real);
        }
    }
    out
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

    /// Windows and macOS volumes ignore case, so their keys do; Linux's do not.
    #[test]
    fn path_keys_follow_the_filesystem_case_rule() {
        let (a, b) = ("/Users/me/Desktop/Project/", "/users/ME/desktop/project");
        assert_eq!(
            path_key(a) == path_key(b),
            cfg!(any(windows, target_os = "macos"))
        );
        // separators, trailing slashes and the drive letter never matter
        assert_eq!(path_key(r"C:\code\app\"), path_key("c:/code/app"));
    }

    /// A folder reached through `..` - or a symlink, like macOS's `/var` -
    /// also comes back as the filesystem resolves it; a plain one once.
    #[test]
    fn spellings_add_the_resolved_path() {
        let root = std::env::temp_dir().join(format!("op-spell-{}", std::process::id()));
        std::fs::create_dir_all(root.join("app").join("sub")).unwrap();
        let roundabout = root.join("app").join("sub").join("..");
        let found = spellings(&roundabout.to_string_lossy());
        assert_eq!(found[0], roundabout.to_string_lossy());
        let real = plain(&root.join("app").canonicalize().unwrap().to_string_lossy());
        assert_eq!(found.last().map(|s| path_key(s)), Some(path_key(&real)));
        let direct = spellings(&real);
        assert_eq!(direct, vec![real.clone()], "already real: one spelling");
        assert_eq!(spellings("/no/such/folder"), vec!["/no/such/folder"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn home_keys_hold_the_home_folder() {
        assert!(home_keys().contains(&path_key(&home_dir().to_string_lossy())));
    }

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
