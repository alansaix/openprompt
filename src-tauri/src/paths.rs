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
    #[cfg(test)]
    if let Some(rule) = CASE_RULE.with(|c| c.get()) {
        return rule;
    }
    cfg!(any(windows, target_os = "macos"))
}

#[cfg(test)]
thread_local! {
    /// A test's own case rule, so the Windows and macOS behaviour can be run
    /// on a Linux runner and Linux's on a Mac.
    static CASE_RULE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Run `f` as if the volume ignored case (`true`) or honoured it (`false`).
#[cfg(test)]
pub fn with_case_rule<T>(case_insensitive: bool, f: impl FnOnce() -> T) -> T {
    let before = CASE_RULE.with(|c| c.replace(Some(case_insensitive)));
    let out = f();
    CASE_RULE.with(|c| c.set(before));
    out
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
        assert_eq!(
            relative_to("/Users/a/p", "./src/a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(relative_to("/Users/a/p", "/tmp/other.ts"), None);
        assert_eq!(relative_to("/Users/a/p", "../p/src/a.ts"), None);
        assert_eq!(relative_to("/Users/a/p", "/Users/a/p"), None);
        // the folder's own name as a prefix of a sibling is not "inside"
        assert_eq!(relative_to("/code/site", "/code/site-other/x.ts"), None);
        assert_eq!(relative_to("/code/site", "/code/sitemap.xml"), None);
        // Windows spellings, decided by the text so this runs on every host
        assert_eq!(
            relative_to(r"C:\Users\a\p", r"C:/Users/a/p/src/a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(
            relative_to(r"C:\Users\a\p", r"c:\Users\a\p\src\a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(
            relative_to(r"\\?\C:\Users\a\p", r"C:\Users\a\p\src\a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(
            relative_to(r"C:\Users\a\p", r"src\sub\a.ts").as_deref(),
            Some("src/sub/a.ts")
        );
        assert_eq!(relative_to(r"C:\Users\a\p", r"D:\Users\a\p\src\a.ts"), None);
        assert_eq!(folder_key(r"\\?\C:\Users\a\p\"), "c:/Users/a/p");
        assert_eq!(folder_key(r"C:\Users\a\p"), folder_key(r"C:/Users/a/p/"));
        assert_eq!(folder_key(r"\\?\UNC\srv\share\p"), "//srv/share/p");
    }

    /// A path is absolute by how it is written, not by which OS reads it.
    #[test]
    fn absolute_is_decided_by_the_spelling() {
        for p in [
            "/Users/a",
            r"C:\Users\a",
            "c:/Users/a",
            "C:",
            r"\\srv\share",
            r"\\?\C:\x",
        ] {
            assert!(is_absolute(p), "{p}");
        }
        for p in ["src/a.ts", r"src\a.ts", "./a", "../a", "a.ts", "", "Cx/y"] {
            assert!(!is_absolute(p), "{p}");
        }
    }

    /// Where the volume ignores case, differently-cased spellings are one
    /// folder; where it does not, they are two. Both rules run on every host.
    #[test]
    fn containment_follows_the_case_rule_of_the_volume() {
        with_case_rule(true, || {
            assert!(is_within(
                "/Users/me/Desktop/App",
                "/users/ME/desktop/app/src/a.ts"
            ));
            assert!(is_within(r"C:\Users\me\App", r"c:\users\me\app\src\a.ts"));
            assert!(is_within(r"C:\Users\me\App", "c:/Users/me/App"));
            assert_eq!(
                relative_to("/Users/me/App", "/users/me/app/Src/A.ts").as_deref(),
                Some("Src/A.ts"),
                "the file keeps its own case"
            );
        });
        with_case_rule(false, || {
            assert!(!is_within("/home/me/App", "/home/me/app/src/a.ts"));
            assert!(is_within("/home/me/App", "/home/me/App/src/a.ts"));
            assert_eq!(relative_to("/home/me/App", "/home/me/app/src/a.ts"), None);
            // the drive letter is never case: Windows itself ignores it
            assert!(is_within(r"C:\p", r"c:\p\a.ts"));
        });
        // a folder is inside itself, a sibling or a parent is not
        assert!(is_within("/w/p", "/w/p"));
        assert!(is_within("/w/p", "/w/p/"));
        assert!(!is_within("/w/p", "/w"));
        assert!(!is_within("/w/p", "/w/p2"));
        assert!(!is_within("", "/w/p"));
        assert!(!is_within("/", "/w/p"));
    }

    /// Both homes are searched when a shell set `HOME` to something other
    /// than the profile the IDEs write to.
    #[test]
    fn transcript_roots_cover_every_home() {
        let roots = transcript_roots();
        let h = home_dir();
        for tail in [
            ".cursor/projects",
            ".claude/projects",
            ".codex/sessions",
            ".copilot/session-state",
        ] {
            let want = path_key(&h.join(tail).to_string_lossy());
            assert!(
                roots.iter().any(|r| path_key(&r.to_string_lossy()) == want),
                "{tail} missing from {roots:?}"
            );
        }
        let mut keys: Vec<String> = roots
            .iter()
            .map(|r| path_key(&r.to_string_lossy()))
            .collect();
        let n = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), n, "a root is listed twice");
        // one home, every surface it holds
        let under = roots_under(Path::new("/h"));
        assert_eq!(under.len(), 7);
        assert!(under.iter().all(|r| r.starts_with("/h")));
    }

    /// VS Code's and Claude Desktop's data is where the running OS keeps app
    /// data. Host-specific by nature, so each CI runner checks its own.
    #[test]
    fn app_data_dirs_follow_the_host_os() {
        let code = path_slash(&code_user_dir("Code"));
        let claude = path_slash(&cowork_sessions_dir());
        if cfg!(target_os = "macos") {
            assert!(
                code.ends_with("/Library/Application Support/Code"),
                "{code}"
            );
            assert!(
                claude.ends_with("/Library/Application Support/Claude/local-agent-mode-sessions"),
                "{claude}"
            );
        } else if cfg!(windows) {
            let roaming = std::env::var("APPDATA")
                .map(|a| path_slash(Path::new(&a)))
                .unwrap_or_else(|_| path_slash(&home_dir().join("AppData").join("Roaming")));
            assert_eq!(code, format!("{roaming}/Code"));
            assert_eq!(
                claude,
                format!("{roaming}/Claude/local-agent-mode-sessions")
            );
        } else {
            assert!(code.ends_with("/.config/Code"), "{code}");
            assert!(
                claude.ends_with("/.config/Claude/local-agent-mode-sessions"),
                "{claude}"
            );
        }
    }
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
