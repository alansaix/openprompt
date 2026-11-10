//! Git state and ops for project folders (branch, status, history, commit/pull/push).

use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

/// Run one git command in `folder`; non-zero exit becomes `Err(stderr)`.
fn git_output(folder: &str, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = crate::proc::command("git");
    cmd.arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    if let Some(token) = crate::github::token() {
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.https://github.com/.extraheader")
            .env(
                "GIT_CONFIG_VALUE_0",
                crate::github::basic_auth_header(&token),
            );
    }
    let out = cmd
        .output()
        .map_err(|e| format!("git could not be run: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if msg.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            msg
        };
        let msg = if msg.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or(""))
        } else {
            msg
        };
        return Err(friendly_error(&msg));
    }
    Ok(out)
}

/// Run one git command in `folder`; non-zero exit becomes `Err(stderr)`.
fn git(folder: &str, args: &[&str]) -> Result<String, String> {
    // ponytail: no timeout — stalled git runs on Tauri's async pool, not the window.
    Ok(String::from_utf8_lossy(&git_output(folder, args)?.stdout).into_owned())
}

fn git_bytes(folder: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    Ok(git_output(folder, args)?.stdout)
}

const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "svg"];

fn is_image_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

fn mime_for(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        _ => "image/png",
    }
}

fn is_binary_bytes(bytes: Option<&[u8]>) -> bool {
    bytes.is_some_and(|b| b.contains(&0))
}

fn b64(bytes: Option<Vec<u8>>) -> Option<String> {
    bytes.map(|b| STANDARD.encode(b))
}

fn blob_diff_json(path: &str, before: Option<Vec<u8>>, after: Option<Vec<u8>>) -> Value {
    if is_image_path(path) {
        return json!({
            "path": path,
            "binary": "image",
            "mime": mime_for(path),
            "beforeB64": b64(before),
            "afterB64": b64(after),
        });
    }
    if is_binary_bytes(before.as_deref()) || is_binary_bytes(after.as_deref()) {
        return json!({
            "path": path,
            "binary": true,
            "beforeSize": before.as_ref().map(|b| b.len()),
            "afterSize": after.as_ref().map(|b| b.len()),
        });
    }
    json!({
        "path": path,
        "before": before.as_ref().and_then(|b| std::str::from_utf8(b).ok()),
        "after": after.as_ref().and_then(|b| std::str::from_utf8(b).ok()),
    })
}

fn is_auth_error(lower: &str) -> bool {
    lower.contains("authentication failed")
        || lower.contains("invalid username or token")
        || lower.contains("could not read username")
        || lower.contains("terminal prompts disabled")
        || lower.contains("missing or invalid credentials")
        || lower.contains("repository not found")
        || lower.contains("bad credentials")
        || lower.contains("support for password authentication was removed")
        || (lower.contains("permission") && lower.contains("denied"))
        || (lower.contains("econnrefused") && lower.contains("vscode-git"))
}

/// Turn git / credential-helper noise into a short message for the UI.
fn friendly_error(msg: &str) -> String {
    let lower = msg.to_ascii_lowercase();
    if is_auth_error(&lower) {
        if crate::github::token().is_none() {
            return "Connect GitHub in Settings to fetch and push.".into();
        }
        return "GitHub sign-in failed - reconnect in Settings.".into();
    }
    simplify_git_stderr(msg)
}

/// Prefer git's own one-line summary over credential-helper stack traces.
fn simplify_git_stderr(msg: &str) -> String {
    for line in msg.lines().rev() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("fatal: ") {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
        if let Some(rest) = t.strip_prefix("remote: ") {
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    for line in msg.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with("Error:")
            || t.starts_with("error:")
            || t.contains(" at ")
            || t.starts_with('{')
            || t.contains("ECONNREFUSED")
            || t.contains("errno:")
        {
            continue;
        }
        if t.len() <= 160 {
            return t.to_string();
        }
    }
    msg.lines()
        .find_map(|l| {
            let t = l.trim();
            (!t.is_empty()).then(|| t.to_string())
        })
        .unwrap_or_else(|| "Git command failed".into())
}

fn line(folder: &str, args: &[&str]) -> Option<String> {
    git(folder, args)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn is_sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// The git directory of the repository `folder` is in, found from the files:
/// the nearest `.git` above it - a directory, or a worktree's `gitdir:` file.
fn git_dir(folder: &Path) -> Option<PathBuf> {
    for dir in folder.ancestors() {
        let dot = dir.join(".git");
        if dot.is_dir() {
            return Some(dot);
        }
        if let Ok(link) = std::fs::read_to_string(&dot) {
            let target = link.trim().strip_prefix("gitdir:")?.trim().to_string();
            return Some(dir.join(target)); // an absolute target replaces `dir`
        }
    }
    None
}

/// The main checkout of the linked worktree `folder` is in; `None` outside one.
/// Codex and Cursor make their worktrees outside the repository
/// (`~/.codex/worktrees/…`), where no watched folder holds them.
pub(crate) fn main_worktree(folder: &Path) -> Option<PathBuf> {
    let dir = git_dir(folder)?;
    let common = std::fs::read_to_string(dir.join("commondir")).ok()?;
    // `<main>/.git/worktrees/<name>/../..`, collapsed without the filesystem so
    // the main folder keeps the spelling the project was added with.
    let mut git = PathBuf::new();
    for c in dir.join(common.trim()).components() {
        match c {
            std::path::Component::ParentDir => {
                git.pop();
            }
            std::path::Component::CurDir => {}
            other => git.push(other),
        }
    }
    git.parent().map(Path::to_path_buf)
}

/// HEAD from the files git keeps it in, inside git directory `dir`, so an
/// unchanged tree costs no process. `Some(None)` is a branch with no commit
/// yet; `None` a layout this can't read (ask git instead).
pub(crate) fn read_head_in(dir: &Path) -> Option<Option<String>> {
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(name) = head.strip_prefix("ref: ") else {
        return is_sha(head).then(|| Some(head.to_string()));
    };
    // A worktree keeps its own HEAD, and its branches in the main repository.
    let common = std::fs::read_to_string(dir.join("commondir"))
        .map(|c| dir.join(c.trim()))
        .unwrap_or_else(|_| dir.to_path_buf());
    for d in [dir, common.as_path()] {
        if let Ok(sha) = std::fs::read_to_string(d.join(name)) {
            let sha = sha.trim();
            return is_sha(sha).then(|| Some(sha.to_string()));
        }
    }
    // gc packs loose refs; a ref in neither place is a branch not born yet.
    let packed = std::fs::read_to_string(common.join("packed-refs")).unwrap_or_default();
    Some(packed.lines().find_map(|l| {
        let (sha, r) = l.split_once(' ')?;
        (r == name && is_sha(sha)).then(|| sha.to_string())
    }))
}

/// The branch `folder`'s repository is on and the commit at its tip, as one
/// string that moves with every commit, checkout, merge and reset. Read from
/// git's files, so checking it costs no process. None outside a repository.
pub fn tip(folder: &str) -> Option<String> {
    let dir = git_dir(Path::new(folder))?;
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    let sha = read_head_in(&dir).flatten().unwrap_or_default();
    Some(format!("{}@{sha}", head.trim()))
}

/// Every remote URL of the repository `folder` is in; empty outside one.
pub fn remote_urls(folder: &str) -> Vec<String> {
    let mut urls: Vec<String> = git(folder, &["remote", "-v"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(str::to_string)
        .collect();
    urls.dedup();
    urls
}

/// What identifies `folder`'s repository in every clone of it, on any machine:
/// the first root commit of the history HEAD is on, and where `folder` sits in
/// the repository (`apps/web`, empty at the top). None outside git, before the
/// first commit, and without spawning git at all outside a repository.
pub fn origin(folder: &str) -> Option<(String, String)> {
    git_dir(Path::new(folder))?;
    let root = git(folder, &["rev-list", "--max-parents=0", "HEAD"])
        .ok()?
        .lines()
        .map(str::trim)
        .filter(|s| is_sha(s))
        .min()?
        .to_string();
    let prefix = line(folder, &["rev-parse", "--show-prefix"]).unwrap_or_default();
    Some((root, prefix.trim_end_matches('/').to_string()))
}

/// The repository root containing `folder`, if any.
pub fn root(folder: &str) -> Option<String> {
    line(folder, &["rev-parse", "--show-toplevel"])
}

/// The branch checked out in `folder`; None outside git or on a detached HEAD.
pub fn current_branch(folder: &str) -> Option<String> {
    line(folder, &["symbolic-ref", "--short", "HEAD"])
}

/// Branch and short commit at this instant - stamped onto each captured prompt
pub fn head(folder: &str) -> (Option<String>, Option<String>) {
    if root(folder).is_none() {
        return (None, None);
    }
    let branch = line(folder, &["symbolic-ref", "--short", "HEAD"]);
    let commit = line(folder, &["rev-parse", "--short", "HEAD"]);
    (branch, commit)
}

/// `## main...origin/main [ahead 1, behind 2]` → the pieces the UI shows.
fn parse_branch_header(header: &str) -> (Option<String>, Option<String>, i64, i64) {
    let h = header.trim_start_matches("## ").trim();
    // a repo with no commits yet: "No commits yet on main"
    if let Some(rest) = h.strip_prefix("No commits yet on ") {
        return (Some(rest.trim().to_string()), None, 0, 0);
    }
    if h.starts_with("HEAD (no branch)") {
        return (None, None, 0, 0); // detached
    }
    let (names, counts) = match h.split_once(" [") {
        Some((n, c)) => (n, c.trim_end_matches(']')),
        None => (h, ""),
    };
    let (branch, upstream) = match names.split_once("...") {
        Some((b, u)) => (b.to_string(), Some(u.to_string())),
        None => (names.to_string(), None),
    };
    let count = |key: &str| -> i64 {
        counts
            .split(", ")
            .find_map(|p| p.strip_prefix(key))
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(0)
    };
    (
        Some(branch).filter(|b| !b.is_empty()),
        upstream,
        count("ahead "),
        count("behind "),
    )
}

/// One changed file. `x`/`y` are porcelain status letters, kept raw for the UI.
fn status_entry(entry: &str, from: Option<String>) -> Value {
    let x = &entry[0..1];
    let y = &entry[1..2];
    let path = &entry[3..];
    let status = match (x, y) {
        ("?", _) => "added",
        ("A", _) => "added",
        (_, "D") | ("D", _) => "deleted",
        ("R", _) | ("C", _) => "renamed",
        _ => "modified",
    };
    json!({
        "path": path,
        "from": from,
        "x": x,
        "y": y,
        "status": status,
        "staged": x != " " && x != "?",
        "untracked": x == "?",
        // both sides dirty in a merge, or a real conflict marker
        "conflicted": matches!((x, y), ("U", _) | (_, "U") | ("A", "A") | ("D", "D")),
    })
}

/// Everything the repository header and the changes list need, from one
pub fn info(folder: &str) -> Value {
    // A folder deleted or moved since it was added looks exactly like a folder
    // that simply isn't a repository - both just fail `rev-parse`. Say which,
    // or the workspace offers to `git init` somewhere that no longer exists.
    if !Path::new(folder).is_dir() {
        return json!({
            "folder": folder, "isRepo": false, "missing": true,
            "files": [], "changed": 0,
        });
    }
    let Some(root) = root(folder) else {
        return json!({
            "folder": folder, "isRepo": false, "missing": false,
            "files": [], "changed": 0,
        });
    };
    let out = match git(folder, &["status", "--porcelain=v1", "-b", "-z", "-uall"]) {
        Ok(o) => o,
        Err(e) => {
            return json!({ "folder": folder, "isRepo": true, "root": root,
                           "files": [], "changed": 0, "error": e })
        }
    };
    let mut parts = out.split('\0');
    let (branch, upstream, ahead, behind) = parse_branch_header(parts.next().unwrap_or(""));
    let mut files = vec![];
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue; // trailing empty field
        }
        // a rename/copy carries its source path in the *next* NUL field
        let from = match &entry[0..1] {
            "R" | "C" => parts.next().map(str::to_string),
            _ => None,
        };
        files.push(status_entry(entry, from));
    }
    let count = |f: fn(&Value) -> bool| files.iter().filter(|v| f(v)).count();
    json!({
        "folder": folder,
        "isRepo": true,
        "root": root,
        // Prefix of the watched folder inside the repo ("" at the root).
        "prefix": line(folder, &["rev-parse", "--show-prefix"]).unwrap_or_default(),
        "branch": branch,
        "upstream": upstream,
        "remote": line(folder, &["remote", "get-url", "origin"]),
        "ahead": ahead,
        "behind": behind,
        "changed": files.len(),
        "staged": count(|v| v["staged"] == true),
        "untracked": count(|v| v["untracked"] == true),
        "conflicted": count(|v| v["conflicted"] == true),
        "files": files,
        "stashes": git(folder, &["stash", "list", "--format=%H"])
            .map(|s| s.lines().count())
            .unwrap_or(0),
    })
}

/// `git log --numstat` lines look like `add\tdel\tpath` (or `-\t-\t` for binary).
fn is_numstat_line(line: &str) -> bool {
    let mut c = line.split('\t');
    let (a, d, _p) = match (c.next(), c.next(), c.next()) {
        (Some(a), Some(d), Some(p)) if !p.is_empty() => (a, d, p),
        _ => return false,
    };
    (a.parse::<i64>().is_ok() || a == "-") && (d.parse::<i64>().is_ok() || d == "-")
}

/// Commit history, newest first, with files each commit touched.
pub fn log(folder: &str, limit: usize) -> Result<Vec<Value>, String> {
    if root(folder).is_none() {
        return Err(format!("Not a git repository: {folder}"));
    }
    let n = limit.clamp(1, 500).to_string();
    let out = git(
        folder,
        &[
            "log",
            "--numstat",
            "--no-color",
            "--topo-order",
            "-n",
            &n,
            "--pretty=format:%x1e%H%x1f%h%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%P%x1f%s%x1f%b",
        ],
    )
    // an unborn branch has no log at all, and that is not an error worth showing
    .unwrap_or_default();
    let mut commits = vec![];
    for rec in out.split('\x1e').skip(1) {
        let lines: Vec<&str> = rec.lines().collect();
        if lines.is_empty() {
            continue;
        }
        let f: Vec<&str> = lines[0].split('\x1f').collect();
        if f.len() < 8 {
            continue;
        }
        // %b can span multiple lines before the numstat block
        let mut commit_body = String::new();
        if let Some(start) = f.get(8).filter(|s| !s.is_empty()) {
            commit_body.push_str(start);
        }
        let mut numstat_start = 1usize;
        for (i, line) in lines.iter().enumerate().skip(1) {
            if is_numstat_line(line) {
                numstat_start = i;
                break;
            }
            if !commit_body.is_empty() {
                commit_body.push('\n');
            }
            commit_body.push_str(line);
            numstat_start = i + 1;
        }
        let commit_body = commit_body.trim();
        // "add\tdel\tpath" per file; "-" counts mean a binary file
        let files: Vec<Value> = lines[numstat_start..]
            .iter()
            .filter_map(|l| {
                if !is_numstat_line(l) {
                    return None;
                }
                let mut c = l.split('\t');
                let (a, d, p) = (c.next()?, c.next()?, c.next()?);
                Some(json!({
                    "path": p,
                    "added": a.parse::<i64>().ok(),
                    "removed": d.parse::<i64>().ok(),
                }))
            })
            .collect();
        let sum = |k: &str| -> i64 { files.iter().filter_map(|f| f[k].as_i64()).sum::<i64>() };
        commits.push(json!({
            "hash": f[0],
            "short": f[1],
            "author": f[2],
            "email": f[3],
            "at": f[4].parse::<i64>().unwrap_or(0) * 1000,
            "refs": f[5],
            // Parent hashes, oldest-first as git lists them.
            "parents": f[6].split_whitespace().collect::<Vec<_>>(),
            "subject": f[7],
            "body": commit_body,
            "files": files.len(),
            "added": sum("added"),
            "removed": sum("removed"),
            "changes": files,
        }));
    }
    Ok(commits)
}

/// Local and remote branches via `for-each-ref` (aliases cannot create refs).
pub fn branches(folder: &str) -> Result<Value, String> {
    if root(folder).is_none() {
        return Err(format!("Not a git repository: {folder}"));
    }
    // lstrip=2, not :short — :short becomes `heads/origin/...` on colliding leftover refs.
    const FMT: &str =
        "%(refname:lstrip=2)%1f%(upstream:short)%1f%(committerdate:relative)%1f%(contents:subject)";
    let parse = |out: String, remotes: bool| -> Vec<Value> {
        out.lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\x1f').collect();
                let name = f.first()?.trim().trim_start_matches('*').trim();
                if name.is_empty() || name.starts_with('/') {
                    return None;
                }
                // symbolic remote HEAD is not a branch you can check out
                if remotes && (name == "HEAD" || name.ends_with("/HEAD")) {
                    return None;
                }
                Some(json!({
                    "name": name,
                    "upstream": f.get(1).copied().map(str::trim).filter(|s| !s.is_empty()),
                    "at": f.get(2).copied().unwrap_or("").trim(),
                    "subject": f.get(3).copied().unwrap_or("").trim(),
                }))
            })
            .collect()
    };
    let remote = parse(
        git(folder, &["for-each-ref", "--format", FMT, "refs/remotes"]).unwrap_or_default(),
        true,
    );
    // Drop leftover local refs named like remotes (created by a `git branch` listing).
    let remote_names: Vec<String> = remote
        .iter()
        .filter_map(|v| v["name"].as_str().map(str::to_string))
        .collect();
    let local: Vec<Value> = parse(
        git(folder, &["for-each-ref", "--format", FMT, "refs/heads"])?,
        false,
    )
    .into_iter()
    .filter(|v| {
        v["name"]
            .as_str()
            .is_some_and(|n| !remote_names.iter().any(|r| r == n))
    })
    .collect();
    Ok(json!({
        "current": line(folder, &["symbolic-ref", "--short", "HEAD"]),
        // GitHub Flow branches off the default branch, so the UI needs to know it
        "default": default_branch(folder),
        "local": local,
        "remote": remote,
    }))
}

/// A branch tip, for the Usage tab's per-branch view.
pub struct Tip {
    /// `main` for a local branch, `origin/main` for a remote-tracking one.
    pub name: String,
    pub hash: String,
    pub at_ms: i64,
    pub remote: bool,
}

/// Where a repository's branches stand: what the Usage tab groups prompts under.
pub struct Refs {
    pub current: Option<String>,
    pub default: Option<String>,
    pub tips: Vec<Tip>,
    /// Local branches whose tip the default branch already contains.
    pub merged: Vec<String>,
}

/// Branch tips (local and remote-tracking) and which are merged. `None` off a repo.
pub fn refs(folder: &str) -> Option<Refs> {
    root(folder)?;
    let tips = git(
        folder,
        &[
            "for-each-ref",
            "--format=%(refname)%1f%(objectname)%1f%(committerdate:unix)",
            "refs/heads",
            "refs/remotes",
        ],
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| {
        let mut f = l.split('\x1f');
        let (full, hash, at) = (f.next()?, f.next()?, f.next()?);
        let (name, remote) = match full.strip_prefix("refs/heads/") {
            Some(n) => (n, false),
            None => (full.strip_prefix("refs/remotes/")?, true),
        };
        // origin/HEAD is an alias of another tip, not a branch
        if name.is_empty() || name == "HEAD" || name.ends_with("/HEAD") {
            return None;
        }
        Some(Tip {
            name: name.to_string(),
            hash: hash.to_string(),
            at_ms: at.trim().parse::<i64>().unwrap_or(0) * 1000,
            remote,
        })
    })
    .collect();
    let default = default_branch(folder);
    let merged = match default.as_deref() {
        Some(d) if !d.starts_with('-') => git(
            folder,
            &[
                "for-each-ref",
                &format!("--merged={d}"),
                "--format=%(refname:lstrip=2)",
                "refs/heads",
            ],
        )
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect(),
        _ => vec![],
    };
    Some(Refs {
        current: line(folder, &["symbolic-ref", "--short", "HEAD"]),
        default,
        tips,
        merged,
    })
}

/// One commit as the Usage tab links prompts to it.
pub struct LinkCommit {
    pub hash: String,
    pub short: String,
    /// Commit time: when the work was committed, whenever it was written.
    pub at_ms: i64,
    pub parents: Vec<String>,
    pub subject: String,
    /// Files it changed inside `folder`, relative to it with `/` separators.
    pub files: Vec<String>,
}

/// Commits on every local and remote branch since `since_ms`, newest first,
/// each with the files it touched inside `folder`. Merges come with no files
/// but keep the graph whole, so a branch's history can be walked through them.
pub fn commits_since(folder: &str, since_ms: i64, limit: usize) -> Vec<LinkCommit> {
    let Some(since) = chrono::DateTime::from_timestamp(since_ms / 1000, 0) else {
        return vec![];
    };
    let n = limit.clamp(1, 5000).to_string();
    let since = format!("--since={}", since.to_rfc3339());
    let out = git(
        folder,
        &[
            // non-ASCII names as they are, not "\303\251" escapes
            "-c",
            "core.quotepath=off",
            "log",
            "--branches",
            "--remotes",
            "--relative",
            "--name-only",
            "--no-color",
            "-n",
            &n,
            &since,
            "--pretty=format:%x1e%H%x1f%h%x1f%ct%x1f%P%x1f%s",
        ],
    )
    .unwrap_or_default();
    out.split('\x1e')
        .filter_map(|rec| {
            let mut lines = rec.lines();
            let mut f = lines.next()?.split('\x1f');
            let hash = f.next()?.to_string();
            let short = f.next()?.to_string();
            let at_ms = f.next()?.parse::<i64>().ok()? * 1000;
            let parents = f.next()?.split_whitespace().map(str::to_string).collect();
            let subject = f.next().unwrap_or("").to_string();
            let files = lines
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            Some(LinkCommit {
                hash,
                short,
                at_ms,
                parents,
                subject,
                files,
            })
        })
        .collect()
}

/// Default branch: `origin/HEAD`, else main/master/develop, else current.
fn default_branch(folder: &str) -> Option<String> {
    if let Some(r) = line(
        folder,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) {
        return Some(r.trim_start_matches("origin/").to_string());
    }
    for name in ["main", "master", "develop"] {
        if git(folder, &["rev-parse", "--verify", "--quiet", name])
            .is_ok_and(|s| !s.trim().is_empty())
        {
            return Some(name.to_string());
        }
    }
    line(folder, &["symbolic-ref", "--short", "HEAD"])
}

/// Before/after content of one working-tree file.
pub fn file_diff(folder: &str, path: &str) -> Result<Value, String> {
    let root = root(folder).ok_or_else(|| format!("Not a git repository: {folder}"))?;
    let rel = safe_rel(path)?;
    let before = git_bytes(folder, &["show", &format!("HEAD:{rel}")]).ok();
    let after = std::fs::read(Path::new(&root).join(&rel)).ok();
    Ok(blob_diff_json(&rel, before, after))
}

/// Parent vs commit content of one file, for the history diff view.
pub fn commit_file_diff(folder: &str, commit: &str, path: &str) -> Result<Value, String> {
    root(folder).ok_or_else(|| format!("Not a git repository: {folder}"))?;
    let rel = safe_rel(path)?;
    let before = git_bytes(folder, &["show", &format!("{commit}^:{rel}")]).ok();
    let after = git_bytes(folder, &["show", &format!("{commit}:{rel}")]).ok();
    if before.is_none() && after.is_none() {
        return Err(format!("No content for {rel} in this commit"));
    }
    Ok(blob_diff_json(&rel, before, after))
}

/// Max patch chars sent to a model.
const MAX_DIFF: usize = 48_000;
/// Per untracked file, so one generated lockfile can't eat the whole budget.
const MAX_NEW_FILE: usize = 4_000;

/// Diff of `paths` (all changed files when empty).
pub fn diff(folder: &str, paths: &[String]) -> Result<String, String> {
    let info = info(folder);
    if info["isRepo"] != true {
        return Err(format!("Not a git repository: {folder}"));
    }
    let wanted = |p: &str| paths.is_empty() || paths.iter().any(|w| w == p);
    let files: Vec<&Value> = info["files"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|f| wanted(f["path"].as_str().unwrap_or("")))
                .collect()
        })
        .unwrap_or_default();
    if files.is_empty() {
        return Err("No changes to describe".into());
    }

    let (untracked, tracked): (Vec<&Value>, Vec<&Value>) =
        files.iter().partition(|f| f["untracked"] == true);
    let root = info["root"].as_str().unwrap_or(folder).to_string();

    let mut out = String::new();
    if !tracked.is_empty() {
        let rels: Vec<String> = tracked
            .iter()
            .map(|f| safe_rel(f["path"].as_str().unwrap_or("")).map(|r| pathspec(&r)))
            .collect::<Result<_, _>>()?;
        // an unborn branch has no HEAD to diff against - only the index exists
        let born = git(folder, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
        let base = if born { "HEAD" } else { "--cached" };
        let mut args = vec!["diff", "--no-color", base, "--"];
        args.extend(rels.iter().map(String::as_str));
        out.push_str(&git(folder, &args)?);
    }
    for f in untracked {
        let path = f["path"].as_str().unwrap_or("");
        let rel = safe_rel(path)?;
        let body = std::fs::read_to_string(Path::new(&root).join(&rel)).unwrap_or_default();
        let (body, cut) = truncate(&body, MAX_NEW_FILE);
        out.push_str(&format!(
            "diff --git a/{rel} b/{rel}\nnew file\n--- /dev/null\n+++ b/{rel}\n"
        ));
        for line in body.lines() {
            out.push('+');
            out.push_str(line);
            out.push('\n');
        }
        if cut {
            out.push_str("+… (new file truncated)\n");
        }
    }
    let (out, cut) = truncate(&out, MAX_DIFF);
    let mut out = out.to_string();
    if cut {
        out.push_str("\n… (diff truncated)\n");
    }
    Ok(out)
}

/// Cut to `max` chars on a char boundary; true when anything was dropped.
fn truncate(s: &str, max: usize) -> (&str, bool) {
    match s.char_indices().nth(max) {
        Some((i, _)) => (&s[..i], true),
        None => (s, false),
    }
}

/// Reject absolute paths and `..` from IPC-supplied git paths.
fn safe_rel(path: &str) -> Result<String, String> {
    let p = PathBuf::from(path);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("Refusing path outside the repository: {path}"));
    }
    Ok(path.replace('\\', "/"))
}

/// Pathspec for a repo-relative path (`:/rel`).
fn pathspec(rel: &str) -> String {
    format!(":/{rel}")
}

/// `.gitignore` templates the New Repository form offers.
/// ponytail: a handful of short lists rather than the full github/gitignore collection.
// The templates themselves live in `crate::gitignore`, which carries the whole
// collection GitHub Desktop offers rather than the five hand-written ones this
// used to hold. See `gitignore/README.md` for where they come from.

// The licence texts live in `crate::licenses`, which carries the whole
// collection GitHub Desktop offers rather than MIT alone.

/// Keys the New Repository form and writer share.
pub fn repository_options() -> Value {
    json!({
        "gitignore": crate::gitignore::names(),
        "licenses": crate::licenses::names(),
        // Folder picker starts in a sensible parent, like GitHub Desktop.
        "defaultPath": crate::paths::home_dir().join("Documents").to_string_lossy(),
    })
}

/// The year a licence is granted in, without pulling in a date crate.
fn current_year() -> i64 {
    // ponytail: epoch seconds / 365.2425; exact enough for a copyright year.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as f64)
        .unwrap_or(0.0);
    1970 + (secs / (365.2425 * 86_400.0)) as i64
}

/// What a new repository is set up with, mirroring the fields the form shows.
pub struct NewRepository<'a> {
    pub name: &'a str,
    pub parent: &'a str,
    /// Goes into the README under the title. Empty for none.
    pub description: &'a str,
    pub readme: bool,
    /// A template name from [`crate::gitignore`], or empty for no file.
    pub gitignore: &'a str,
    /// A licence name from [`crate::licenses`], or empty for no file.
    pub license: &'a str,
}

/// `git init` in `parent/name`, optional README/.gitignore/LICENSE, then one commit.
pub fn init_repository(spec: &NewRepository) -> Result<Value, String> {
    let name = spec.name.trim();
    if name.is_empty() {
        return Err("Give the repository a name.".into());
    }
    // A path separator here would silently create the repo somewhere else.
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err("A repository name can't contain a path - just the folder name.".into());
    }
    let parent_dir = Path::new(spec.parent);
    if !parent_dir.is_dir() {
        return Err(format!("Folder not found: {}", spec.parent));
    }

    let target = parent_dir.join(name);
    if target.exists() {
        let empty = std::fs::read_dir(&target)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Err(format!(
                "\"{name}\" already exists in that folder and isn't empty - pick another name."
            ));
        }
    } else {
        std::fs::create_dir(&target).map_err(|e| format!("Couldn't create {name}: {e}"))?;
    }
    let dir = target.to_string_lossy().into_owned();

    // `-b main` so a new project's first branch matches what the rest of the app assumes.
    git(&dir, &["init", "-b", "main"])?;

    let mut wrote = false;
    if spec.readme {
        let body = match spec.description.trim() {
            "" => format!("# {name}\n"),
            d => format!("# {name}\n\n{d}\n"),
        };
        std::fs::write(target.join("README.md"), body)
            .map_err(|e| format!("Couldn't write README.md: {e}"))?;
        wrote = true;
    }
    if let Some(body) = crate::gitignore::content(spec.gitignore) {
        std::fs::write(target.join(".gitignore"), body)
            .map_err(|e| format!("Couldn't write .gitignore: {e}"))?;
        wrote = true;
    }
    if let Some(text) = crate::licenses::body(spec.license) {
        // The copyright line wants a person. Git's committer is the right
        // answer when it has one - but this runs before the first commit, so
        // git often has nothing configured yet and the account we are signed in
        // to is a better name than a placeholder.
        let account = account_identity();
        let author = line(&dir, &["config", "user.name"])
            .or_else(|| account.as_ref().map(|(name, _)| name.clone()))
            .unwrap_or_else(|| "the authors".into());
        let email = line(&dir, &["config", "user.email"])
            .or_else(|| account.as_ref().map(|(_, email)| email.clone()))
            .unwrap_or_default();
        let body = crate::licenses::fill(
            text,
            &crate::licenses::Fields {
                fullname: &author,
                email: &email,
                project: name,
                description: spec.description,
                year: &current_year().to_string(),
            },
        );
        std::fs::write(target.join("LICENSE"), body)
            .map_err(|e| format!("Couldn't write LICENSE: {e}"))?;
        wrote = true;
    }

    let mut identity = None;
    if wrote {
        git(&dir, &["add", "-A"])?;
        identity = commit_with_identity(&dir, "Initial commit")?;
    }

    let path = target
        .canonicalize()
        .map(|p| crate::paths::plain(&p.to_string_lossy()))
        .unwrap_or(dir);
    // `identity` is set only when we had to supply one, so the UI can say which
    // address the first commit went out under rather than leave it a surprise.
    Ok(json!({ "path": path, "name": name, "committed": wrote, "identity": identity }))
}

/// Turn an existing folder into a git repository.
///
/// The counterpart to [`init_repository`] for a folder a project already
/// watches. Nothing is written and nothing is committed - the Changes tab
/// simply fills with what is already there, and the user decides what goes in
/// the first commit. Same command on every platform; git does the work.
pub fn init_existing(folder: &str) -> Result<Value, String> {
    let dir = Path::new(folder);
    if !dir.is_dir() {
        return Err(format!("Folder not found: {folder}"));
    }
    // Nesting a repository inside another one silently shadows the outer one
    // for everything underneath, and there is no obvious way back out of it.
    if let Some(existing) = root(folder) {
        return Err(format!(
            "This folder is already tracked by the git repository at {existing}."
        ));
    }
    // `-b main` so the first branch matches what the rest of the app assumes.
    git(folder, &["init", "-b", "main"])?;
    Ok(json!({
        "path": crate::paths::plain(&dir.to_string_lossy()),
        "branch": "main",
    }))
}

/// Commit, supplying an author from the signed-in account when git has none.
///
/// Returns the identity that had to be supplied, or `None` when git already had
/// one. This only runs *after* git has refused, so an identity the user
/// configured is never overridden, and what it writes is local to this repo.
fn commit_with_identity(folder: &str, message: &str) -> Result<Option<String>, String> {
    let Err(e) = git(folder, &["commit", "-m", message]) else {
        return Ok(None);
    };
    if !is_identity_error(&e) {
        return Err(e);
    }
    let (name, email) = account_identity().ok_or_else(no_identity_message)?;
    git(folder, &["config", "user.name", &name])?;
    git(folder, &["config", "user.email", &email])?;
    git(folder, &["commit", "-m", message]).map_err(|e| {
        if is_identity_error(&e) {
            no_identity_message()
        } else {
            e
        }
    })?;
    Ok(Some(format!("{name} <{email}>")))
}

/// Git's two ways of saying "I have no author".
fn is_identity_error(e: &str) -> bool {
    e.contains("Please tell me who you are") || e.contains("unable to auto-detect")
}

/// Name and email for the first commit, from the account already signed in.
fn account_identity() -> Option<(String, String)> {
    let who = crate::auth::status();
    let email = who["email"].as_str().unwrap_or_default().trim().to_string();
    if email.is_empty() {
        return None;
    }
    let name = who["name"].as_str().unwrap_or_default().trim().to_string();
    // GitHub is a separate connection and carries no usable email, but its
    // display name is a better byline than an address when we have one.
    let github = crate::github::status();
    let name = if name.is_empty() {
        github["name"]
            .as_str()
            .or_else(|| github["login"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&email)
            .to_string()
    } else {
        name
    };
    Some((name, email))
}

/// Nobody is signed in and git has no identity either - the one case that still
/// needs the user. Name the app's own fix first; `git config` is the fallback.
fn no_identity_message() -> String {
    "The first commit needs a name and email. Sign in to OpenPrompt and it will \
     use your account, or set git's own:\n\
     git config --global user.name \"Your Name\"\n\
     git config --global user.email \"you@example.com\""
        .to_string()
}

/// Normalize `owner/repo`, HTTPS, or SSH into a clone URL.
fn parse_github_repo(input: &str) -> Result<(String, String), String> {
    let s = input.trim().trim_end_matches('/');
    let rest = s
        .strip_prefix("git@github.com:")
        .or_else(|| s.strip_prefix("https://github.com/"))
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("github.com/"))
        .unwrap_or(s);
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let seg_ok = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let mut parts = rest.split('/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(owner), Some(repo), None) if seg_ok(owner) && seg_ok(repo) => Ok((
            format!("https://github.com/{owner}/{repo}.git"),
            repo.to_string(),
        )),
        _ => Err("Enter a GitHub repository as owner/repo or paste its URL".into()),
    }
}

/// Clone a GitHub repository into `dest_dir/<repo>`.
pub fn clone_github(repo: &str, dest_dir: &str) -> Result<Value, String> {
    let (url, name) = parse_github_repo(repo)?;
    let dest = Path::new(dest_dir);
    if !dest.is_dir() {
        return Err(format!("Folder not found: {dest_dir}"));
    }
    let target = dest.join(&name);
    if target.exists() {
        return Err(format!(
            "\"{name}\" already exists in that folder - pick another destination"
        ));
    }
    // `-C dest` only sets the working directory; clone itself doesn't need a repo
    git(dest_dir, &["clone", "--", &url, &name]).map_err(|e| {
        // Clone "not found" usually means a private repo without working credentials.
        if e.contains("Connect GitHub in Settings") || e.contains("reconnect in Settings") {
            "Repository not found - if it's private, connect GitHub in Settings first.".into()
        } else {
            e
        }
    })?;
    let path = target
        .canonicalize()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| target.to_string_lossy().into_owned());
    Ok(json!({ "path": path, "name": name }))
}

/// Repo panel writes: branch, checkout, commit, pull, push, fetch, discard.
pub fn action(
    folder: &str,
    action: &str,
    name: Option<&str>,
    from: Option<&str>,
    message: Option<&str>,
    paths: &[String],
) -> Result<Value, String> {
    if root(folder).is_none() {
        return Err(format!("Not a git repository: {folder}"));
    }
    let rels: Vec<String> = paths
        .iter()
        .map(|p| safe_rel(p).map(|r| pathspec(&r)))
        .collect::<Result<_, _>>()?;
    let named = || {
        name.map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("Branch name is empty")
    };

    match action {
        "branch" => {
            let name = named()?;
            git(folder, &["check-ref-format", "--branch", name])
                .map_err(|_| format!("\"{name}\" is not a valid branch name"))?;
            let mut args = vec!["checkout", "-b", name];
            if let Some(base) = from.map(str::trim).filter(|s| !s.is_empty()) {
                args.push(base);
            }
            git(folder, &args)?;
            Ok(json!({ "branch": name }))
        }
        "checkout" => {
            let name = named()?;
            git(folder, &["checkout", name])?;
            Ok(json!({ "branch": name }))
        }
        "commit" => {
            let msg = message
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("A commit needs a summary")?;
            // no selection = everything, exactly like `git commit -a` plus new files
            if rels.is_empty() {
                git(folder, &["add", "-A"])?;
            } else {
                let mut args = vec!["add", "-A", "--"];
                args.extend(rels.iter().map(String::as_str));
                git(folder, &args)?;
            }
            if git(folder, &["diff", "--cached", "--quiet"]).is_ok() {
                return Err("Nothing staged to commit".into());
            }
            // Same fallback as a brand-new repository: a repo initialised from
            // here often has no identity yet, and git's own error is a dead end.
            let identity = commit_with_identity(folder, msg)?;
            Ok(json!({
                "commit": line(folder, &["rev-parse", "--short", "HEAD"]),
                "identity": identity,
            }))
        }
        "fetch" => {
            git(folder, &["fetch", "--all", "--prune"])?;
            Ok(json!({ "fetched": true }))
        }
        "pull" => Ok(json!({ "output": git(folder, &["pull"])?.trim() })),
        "push" => {
            let branch = line(folder, &["symbolic-ref", "--short", "HEAD"])
                .ok_or("Detached HEAD - check out a branch before pushing")?;
            // no upstream yet (a fresh feature branch) → publish it
            let out = if line(folder, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_some() {
                git(folder, &["push"])?
            } else {
                git(folder, &["push", "-u", "origin", &branch])?
            };
            Ok(json!({ "output": out.trim(), "branch": branch }))
        }
        // Merge into current; leave a conflicted merge in place for the Changes tab.
        "merge" => {
            let name = named()?;
            match git(folder, &["merge", "--no-edit", name]) {
                Ok(out) => Ok(json!({ "output": out.trim() })),
                // MERGE_HEAD after a failed merge is a conflict to resolve.
                Err(e) => {
                    if line(folder, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_some() {
                        Err(format!(
                            "Merge conflicts with {name} - resolve them in the Changes tab, then commit"
                        ))
                    } else {
                        Err(e)
                    }
                }
            }
        }
        // Park everything (untracked included) so the working tree is clean.
        "stash" => {
            let out = git(folder, &["stash", "push", "--include-untracked"])?;
            if out.contains("No local changes") {
                return Err("No local changes to stash".into());
            }
            Ok(json!({ "stashed": true }))
        }
        "stash-pop" => {
            git(folder, &["stash", "pop"])?;
            Ok(json!({ "restored": true }))
        }
        "rename-branch" => {
            let name = named()?;
            git(folder, &["check-ref-format", "--branch", name])
                .map_err(|_| format!("\"{name}\" is not a valid branch name"))?;
            // `from` is the branch to rename; omit it to rename HEAD.
            if let Some(old) = from.map(str::trim).filter(|s| !s.is_empty()) {
                git(folder, &["check-ref-format", "--branch", old])
                    .map_err(|_| format!("\"{old}\" is not a valid branch name"))?;
                if old != name {
                    git(folder, &["branch", "-m", old, name])?;
                }
            } else {
                git(folder, &["branch", "-m", name])?;
            }
            Ok(json!({ "branch": name }))
        }
        // Deleting the current branch hops to default first; `-D` after UI confirm.
        "delete-branch" => {
            let name = named()?;
            if line(folder, &["symbolic-ref", "--short", "HEAD"]).as_deref() == Some(name) {
                let def = default_branch(folder)
                    .filter(|d| d != name)
                    .ok_or_else(|| format!("Check out another branch before deleting {name}"))?;
                git(folder, &["checkout", &def])?;
            }
            git(folder, &["branch", "-D", name])?;
            Ok(json!({ "deleted": name }))
        }
        // Discard never runs on implicit "all"; the UI must name every file.
        "discard" => {
            if rels.is_empty() {
                return Err("Select the files to discard".into());
            }
            let mut restore = vec!["restore", "--staged", "--worktree", "--"];
            restore.extend(rels.iter().map(String::as_str));
            // a file that only ever existed untracked has nothing to restore *to*
            let _ = git(folder, &restore);
            let mut clean = vec!["clean", "-fd", "--"];
            clean.extend(rels.iter().map(String::as_str));
            git(folder, &clean)?;
            Ok(json!({ "discarded": rels.len() }))
        }
        // -- GitHub Desktop-style item actions: files --
        "stage" => {
            if rels.is_empty() {
                return Err("Select the files to stage".into());
            }
            let mut args = vec!["add", "-A", "--"];
            args.extend(rels.iter().map(String::as_str));
            git(folder, &args)?;
            Ok(json!({ "staged": rels.len() }))
        }
        "unstage" => {
            if rels.is_empty() {
                return Err("Select the files to unstage".into());
            }
            let mut args = vec!["restore", "--staged", "--"];
            args.extend(rels.iter().map(String::as_str));
            git(folder, &args)?;
            Ok(json!({ "unstaged": rels.len() }))
        }
        // `paths` are .gitignore patterns here: a file path, a folder, or `*.ext`.
        // Only the root .gitignore is edited, like GitHub Desktop does.
        "ignore" => {
            if paths.is_empty() {
                return Err("Nothing to ignore".into());
            }
            let root = root(folder).ok_or("Not a git repository")?;
            let file = Path::new(&root).join(".gitignore");
            let existing = std::fs::read_to_string(&file).unwrap_or_default();
            let have: std::collections::HashSet<&str> = existing.lines().map(str::trim).collect();
            let mut add: Vec<String> = vec![];
            for p in paths {
                let pat = ignore_pattern(p)?;
                if !have.contains(pat.as_str()) && !add.contains(&pat) {
                    add.push(pat);
                }
            }
            if add.is_empty() {
                return Ok(json!({ "ignored": 0 }));
            }
            let mut out = existing;
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            for pat in &add {
                out.push_str(pat);
                out.push('\n');
            }
            std::fs::write(&file, out).map_err(|e| format!("Couldn't write .gitignore: {e}"))?;
            // A pattern only hides what git isn't tracking yet; drop tracked matches
            // from the index so the rule takes effect (the files stay on disk).
            let mut rm = vec!["rm", "-r", "-q", "--cached", "--ignore-unmatch", "--"];
            let specs: Vec<String> = add
                .iter()
                .map(|p| pathspec(p.trim_start_matches('/')))
                .collect();
            rm.extend(specs.iter().map(String::as_str));
            let _ = git(folder, &rm);
            Ok(json!({ "ignored": add.len() }))
        }
        // -- branches --
        // Rebase the current branch onto `name`; a conflicted rebase is aborted
        // rather than left half-done, since the Changes tab can't drive one.
        "rebase" => {
            let name = named()?;
            match git(folder, &["rebase", name]) {
                Ok(out) => Ok(json!({ "output": out.trim() })),
                Err(e) => {
                    if rebase_in_progress(folder) {
                        let _ = git(folder, &["rebase", "--abort"]);
                        Err(format!(
                            "Rebasing onto {name} hit conflicts and was aborted - merge {name} instead to resolve them in the Changes tab"
                        ))
                    } else {
                        Err(e)
                    }
                }
            }
        }
        // -- commits --
        "revert" => {
            let sha = named()?;
            match git(folder, &["revert", "--no-edit", sha]) {
                Ok(_) => Ok(json!({ "reverted": sha })),
                Err(e) => {
                    if sequencer_in_progress(folder, "REVERT_HEAD") {
                        let _ = git(folder, &["revert", "--abort"]);
                        Err(format!(
                            "Reverting {} conflicts with later changes - it was aborted",
                            &sha[..sha.len().min(7)]
                        ))
                    } else {
                        Err(e)
                    }
                }
            }
        }
        // `from` is the branch to apply onto; omitted = the current branch.
        "cherry-pick" => {
            let sha = named()?;
            if let Some(branch) = from.map(str::trim).filter(|s| !s.is_empty()) {
                if line(folder, &["symbolic-ref", "--short", "HEAD"]).as_deref() != Some(branch) {
                    git(folder, &["checkout", branch])?;
                }
            }
            match git(folder, &["cherry-pick", sha]) {
                Ok(_) => Ok(json!({ "picked": sha })),
                Err(e) => {
                    if sequencer_in_progress(folder, "CHERRY_PICK_HEAD") {
                        let _ = git(folder, &["cherry-pick", "--abort"]);
                        Err(format!(
                            "Cherry-picking {} hit conflicts - it was aborted",
                            &sha[..sha.len().min(7)]
                        ))
                    } else {
                        Err(e)
                    }
                }
            }
        }
        // `from` is the mode. Hard is destructive; the UI confirms it first.
        "reset" => {
            let sha = named()?;
            let mode = match from.map(str::trim) {
                Some("soft") => "--soft",
                Some("hard") => "--hard",
                None | Some("") | Some("mixed") => "--mixed",
                Some(other) => return Err(format!("Unknown reset mode: {other}")),
            };
            git(folder, &["reset", mode, sha])?;
            Ok(json!({ "reset": sha, "mode": mode.trim_start_matches("--") }))
        }
        "checkout-commit" => {
            let sha = named()?;
            git(folder, &["checkout", "--detach", sha])?;
            Ok(json!({ "detached": sha }))
        }
        // `name` is the tag, `from` the commit (HEAD when omitted), `message` makes it annotated.
        "tag" => {
            let tag = named()?;
            git(folder, &["check-ref-format", "--allow-onelevel", tag])
                .map_err(|_| format!("\"{tag}\" is not a valid tag name"))?;
            let target = from
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("HEAD");
            match message.map(str::trim).filter(|s| !s.is_empty()) {
                Some(msg) => git(folder, &["tag", "-a", tag, target, "-m", msg])?,
                None => git(folder, &["tag", tag, target])?,
            };
            Ok(json!({ "tag": tag }))
        }
        // Rewrite the last commit: new message and, when files are named, their content too.
        "amend" => {
            let msg = message
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("A commit needs a summary")?;
            if line(folder, &["rev-parse", "-q", "--verify", "HEAD"]).is_none() {
                return Err("There is no commit to amend yet".into());
            }
            if !rels.is_empty() {
                let mut args = vec!["add", "-A", "--"];
                args.extend(rels.iter().map(String::as_str));
                git(folder, &args)?;
            }
            git(folder, &["commit", "--amend", "-m", msg])?;
            Ok(json!({ "commit": line(folder, &["rev-parse", "--short", "HEAD"]) }))
        }
        other => Err(format!("Unknown git action: {other}")),
    }
}

/// A .gitignore line from what the UI sent: a repo path, a folder, or `*.ext`.
fn ignore_pattern(p: &str) -> Result<String, String> {
    let p = p.trim().replace('\\', "/");
    if p.is_empty() || p.contains('\n') {
        return Err("Empty ignore pattern".into());
    }
    if let Some(ext) = p.strip_prefix("*.") {
        if ext.is_empty() || ext.contains('/') {
            return Err(format!("\"{p}\" is not an extension pattern"));
        }
        return Ok(p);
    }
    // a path: anchor it to the root so `src/log` doesn't also hide `a/src/log`
    let rel = safe_rel(&p)?;
    Ok(format!("/{}", rel.trim_start_matches('/')))
}

fn rebase_in_progress(folder: &str) -> bool {
    let Some(dir) = line(folder, &["rev-parse", "--git-dir"]) else {
        return false;
    };
    let dir = Path::new(folder).join(dir);
    dir.join("rebase-merge").exists() || dir.join("rebase-apply").exists()
}

fn sequencer_in_progress(folder: &str, head: &str) -> bool {
    line(folder, &["rev-parse", "-q", "--verify", head]).is_some()
}

/// How two refs relate: commits only on `head` (ahead) and only on `base` (behind).
pub fn compare(folder: &str, base: &str, head: &str) -> Result<Value, String> {
    if root(folder).is_none() {
        return Err(format!("Not a git repository: {folder}"));
    }
    for r in [base, head] {
        if r.trim().is_empty() || r.starts_with('-') {
            return Err(format!("\"{r}\" is not a branch"));
        }
    }
    let range = format!("{base}...{head}");
    let counts = git(folder, &["rev-list", "--left-right", "--count", &range])?;
    let mut it = counts.split_whitespace();
    let behind: i64 = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let ahead: i64 = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let only_head = format!("{base}..{head}");
    let subjects = git(
        folder,
        &["log", "-n", "30", "--pretty=%h%x1f%s", &only_head],
    )?;
    let commits: Vec<Value> = subjects
        .lines()
        .filter_map(|l| {
            let (short, subject) = l.split_once('\u{1f}')?;
            Some(json!({ "short": short, "subject": subject }))
        })
        .collect();
    Ok(json!({ "base": base, "head": head, "ahead": ahead, "behind": behind, "commits": commits }))
}

#[cfg(test)]
mod worktree_tests {
    use super::*;

    #[test]
    fn a_linked_worktree_leads_back_to_its_checkout() {
        let root = std::env::temp_dir().join(format!("op-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let main = root.join("repo");
        let link = main.join(".git/worktrees/feat");
        std::fs::create_dir_all(&link).unwrap();
        std::fs::write(link.join("commondir"), "../..\n").unwrap();
        let wt = root.join("codex-worktrees/repo");
        std::fs::create_dir_all(wt.join("src")).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", link.display())).unwrap();
        assert_eq!(main_worktree(&wt.join("src")), Some(main.clone()));
        assert_eq!(main_worktree(&main), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}

