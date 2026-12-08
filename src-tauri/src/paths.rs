//! Cross-platform filesystem roots (macOS, Windows, Linux).

use std::path::{Path, PathBuf};

/// Load KEY=VALUE pairs from a project `.env`. Existing process env always wins.
///
/// Development builds only. A released app is started from anywhere - a
/// terminal inside a cloned repository, `$HOME` - and a `.env` found there
/// must not be able to point it at another backend (`PIT_URL`) or put
/// variables into the `git` it runs.
#[cfg(not(debug_assertions))]
pub fn load_dotenv() {}

#[cfg(debug_assertions)]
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

#[cfg(debug_assertions)]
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

/// User home: `HOME` (Unix) or `USERPROFILE` (Windows) when either names an
/// absolute folder, else the account's own home as the system records it.
///
/// Never the current directory. A program can start us with a bare
/// environment - GitHub Desktop runs the MCP server for its commit messages
/// with no `HOME`, inside the repository - and the old `"."` fallback made
/// `~/.openprompt` there: an empty prompt index and the MCP client records in
/// every repository it touched, while the server, reading that empty store,
/// found no project at all.
pub fn home_dir() -> PathBuf {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|p| p.is_absolute())
        .or_else(account_home)
        // No home anywhere: a folder of our own, not wherever we were started.
        .unwrap_or_else(|| std::env::temp_dir().join("openprompt-home"))
}

/// The account's home from the system rather than the environment: the
/// password database on Unix.
#[cfg(unix)]
fn account_home() -> Option<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: an all-zero `passwd` is a valid value for getpwuid_r to fill.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is to a live local of the stated size; on success
    // `found` points at `entry`, whose strings live in `buf`.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        )
    };
    if rc != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: getpwuid_r succeeded, so `pw_dir` is a NUL-terminated string in `buf`.
    let dir = unsafe { CStr::from_ptr(entry.pw_dir) };
    let path = PathBuf::from(OsStr::from_bytes(dir.to_bytes()));
    path.is_absolute().then_some(path)
}

/// The account's profile folder from the system (std asks Windows for it once
/// `USERPROFILE` is unset).
#[cfg(windows)]
fn account_home() -> Option<PathBuf> {
    #[allow(deprecated)]
    std::env::home_dir().filter(|p| p.is_absolute())
}

#[cfg(not(any(unix, windows)))]
fn account_home() -> Option<PathBuf> {
    None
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
/// dropped as "folder not watched".
///
/// Decided by the text, not the host: only Windows ever writes `\\?\`, so the
/// rule is safe everywhere and a Mac can run the Windows test.
pub fn plain(path: &str) -> String {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
}

/// Whether `path` is absolute as written on any OS: `/…`, `C:\…`, `C:/…`, or
/// a UNC `\\server\share`. `Path::is_absolute` answers for the host only, so
/// on a Mac it calls a Windows path relative - and a test of the Windows rule
/// would pass on Windows and fail everywhere else.
pub fn is_absolute(path: &str) -> bool {
    let s = plain(path);
    let b = s.as_bytes();
    if b.first().is_some_and(|c| *c == b'/' || *c == b'\\') {
        return true;
    }
    b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && b.get(2).is_none_or(|c| *c == b'/' || *c == b'\\')
}

/// Whether `a` and `b` name the same file in one folder, under the volume's
/// case rule.
fn same_name(a: &str, b: &str) -> bool {
    a == b
        || (case_insensitive_fs()
            && (a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()))
}

/// The folder components of a [`folder_key`].
fn parts(key: &str) -> Vec<&str> {
    key.split('/').filter(|s| !s.is_empty()).collect()
}

/// What is left of `path` below `folder` - `/`-joined, in the path's own
/// spelling, empty when they are the same folder - or `None` when `path` is
/// not inside `folder`. Compared component by component under [`folder_key`]
/// and the volume's case rule, so `C:\proj`, `c:/proj/` and `\\?\C:\proj` are
/// one folder, and `/code/site-other` is not in `/code/site`.
fn below(folder: &str, path: &str) -> Option<String> {
    let (folder, path) = (folder_key(folder), folder_key(path));
    let (f, p) = (parts(&folder), parts(&path));
    if f.is_empty() || p.len() < f.len() || !f.iter().zip(&p).all(|(a, b)| same_name(a, b)) {
        return None;
    }
    Some(p[f.len()..].join("/"))
}

/// `path` is `folder` itself or a file or folder inside it, however either is
/// spelt. Every "is this inside a watched folder" decision goes through here
/// so that one rule holds for the watcher, the store and the change tracker.
pub fn is_within(folder: &str, path: &str) -> bool {
    below(folder, path).is_some()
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
/// Absolute paths must sit under `folder`, by [`is_within`]'s rule. Relative
/// paths are returned as-is (Windows IDEs often report `src/a.ts` instead of
/// `C:\proj\src\a.ts`).
pub fn relative_to(folder: &str, path: &str) -> Option<String> {
    let rel = if is_absolute(path) {
        below(folder, path)?
    } else {
        plain(path).replace('\\', "/")
    };
    let parts: Vec<&str> = rel
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.join("/"))
}

/// Transcript roots shared by Cursor / Claude / Antigravity / Codex / VS Code on every OS.
///
/// Under every home this process could be told about ([`home_candidates`]):
/// the IDEs are Node programs, which on Windows read `USERPROFILE` and ignore
/// a `HOME` a Git Bash or MSYS shell exported, so an OpenPrompt started from
/// such a shell looked for transcripts in a home nobody writes to.
pub fn transcript_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for h in home_candidates() {
        roots.extend(roots_under(&h));
    }
    roots.push(cowork_sessions_dir());
    // VS Code: chat sessions live in the per-workspace storage of each install.
    for code in ["Code", "Code - Insiders"] {
        roots.push(code_user_dir(code).join("User").join("workspaceStorage"));
    }
    let mut seen = std::collections::HashSet::new();
    roots.retain(|r| seen.insert(path_key(&r.to_string_lossy())));
    roots
}

/// The transcript roots a home folder holds, on every OS.
fn roots_under(h: &Path) -> Vec<PathBuf> {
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
    // Copilot agent host (VS Code's chat) and CLI: Copilot SDK sessions.
    roots.push(h.join(".copilot").join("session-state"));
    roots
}

/// Every home folder this process could be told about: [`home_dir`], then
/// `HOME` and `USERPROFILE` where they name something else.
pub fn home_candidates() -> Vec<PathBuf> {
    let mut out = vec![home_dir()];
    for var in ["HOME", "USERPROFILE"] {
        let Some(h) = std::env::var_os(var).map(PathBuf::from) else {
            continue;
        };
        if h.as_os_str().is_empty()
            || out
                .iter()
                .any(|k| path_key(&k.to_string_lossy()) == path_key(&h.to_string_lossy()))
        {
            continue;
        }
        out.push(h);
    }
    out
}

/// An Electron app's user-data dir (`Code`, `Code - Insiders`, `Claude`):
/// `~/Library/Application Support/<name>` on macOS, `%APPDATA%\<name>` on
/// Windows, `~/.config/<name>` on Linux.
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
    code_user_dir("Claude").join("local-agent-mode-sessions")
}
