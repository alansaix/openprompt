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
mod tests {
    use super::*;

    /// A file git has just checked out, as content rather than as bytes.
    ///
    /// Git for Windows defaults to `core.autocrlf=true`, so a blob stored with
    /// LF is written to the working tree with CRLF. That is git doing its job -
    /// what these tests are checking is *which* content came back, so compare
    /// the content and let the platform pick its line endings.
    fn restored(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
    }

    fn run(dir: &Path, args: &[&str]) {
        let out = crate::proc::command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A folder's remotes, as the team repository check reads them; none outside a repo.
    #[test]
    fn remote_urls_lists_every_remote_once() {
        let dir = std::env::temp_dir().join(format!("remotes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let f = dir.to_string_lossy().into_owned();
        assert!(remote_urls(&f).is_empty(), "not a repository yet");
        run(&dir, &["init", "-q"]);
        assert!(remote_urls(&f).is_empty(), "a repository with no remote");
        run(
            &dir,
            &["remote", "add", "origin", "git@github.com:acme/app.git"],
        );
        run(
            &dir,
            &["remote", "add", "fork", "https://github.com/me/app.git"],
        );
        let urls = remote_urls(&f);
        assert_eq!(urls.len(), 2, "{urls:?}");
        assert!(urls.contains(&"git@github.com:acme/app.git".to_string()));
        // a subfolder of the clone answers for the repository it is in
        assert_eq!(remote_urls(&dir.join("sub").to_string_lossy()).len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tip the usage sync watches moves with commits and branch switches,
    /// is read the same from a subfolder, and survives `git gc` packing refs.
    #[test]
    fn tip_moves_with_commits_and_checkouts() {
        let dir = std::env::temp_dir().join(format!("tip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let f = dir.to_string_lossy().into_owned();
        assert_eq!(tip(&f), None, "not a repository");
        run(&dir, &["init", "-q", "-b", "main"]);
        let unborn = tip(&f).unwrap();
        assert_eq!(unborn, "ref: refs/heads/main@", "no commit yet");

        let commit = |msg: &str| {
            std::fs::write(dir.join("a.txt"), msg).unwrap();
            run(&dir, &["add", "."]);
            run(
                &dir,
                &[
                    "-c",
                    "user.name=T",
                    "-c",
                    "user.email=t@t",
                    "commit",
                    "-q",
                    "-m",
                    msg,
                ],
            );
        };
        commit("one");
        let one = tip(&f).unwrap();
        assert!(
            one.starts_with("ref: refs/heads/main@") && one != unborn,
            "{one}"
        );
        assert_eq!(tip(&dir.join("sub").to_string_lossy()), Some(one.clone()));
        commit("two");
        let two = tip(&f).unwrap();
        assert_ne!(two, one);

        run(&dir, &["checkout", "-q", "-b", "feature"]);
        let feature = tip(&f).unwrap();
        assert!(feature.starts_with("ref: refs/heads/feature@"), "{feature}");
        run(&dir, &["checkout", "-q", "main"]);
        run(&dir, &["gc", "-q"]);
        assert_eq!(tip(&f), Some(two), "read from packed-refs after gc");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What names a repository across machines: a clone has the same, two
    /// folders of one repository differ by place, another repository differs.
    #[test]
    fn origin_is_the_same_in_every_clone() {
        let base = std::env::temp_dir().join(format!("origin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (src, clone, other) = (base.join("src"), base.join("clone"), base.join("other"));
        for d in [src.join("apps/web"), src.join("apps/api"), other.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        let s = |p: &Path| p.to_string_lossy().into_owned();
        assert_eq!(origin(&s(&src)), None, "not a repository");
        run(&src, &["init", "-q", "-b", "main"]);
        assert_eq!(origin(&s(&src)), None, "no commit yet");
        let commit = |dir: &Path| {
            std::fs::write(dir.join("a.txt"), "a").unwrap();
            std::fs::write(dir.join("apps/web/w.txt"), "w").ok();
            std::fs::write(dir.join("apps/api/x.txt"), "x").ok();
            run(dir, &["add", "."]);
            run(
                dir,
                &[
                    "-c",
                    "user.name=T",
                    "-c",
                    "user.email=t@t",
                    "commit",
                    "-q",
                    "-m",
                    "first",
                ],
            );
        };
        commit(&src);
        let (root, top) = origin(&s(&src)).unwrap();
        assert!(is_sha(&root) && top.is_empty(), "{root} {top}");
        assert_eq!(origin(&s(&src.join("apps/web"))).unwrap().1, "apps/web");

        run(&base, &["clone", "-q", &s(&src), &s(&clone)]);
        let id = |p: &Path| crate::identity::git_repo_id(&s(p));
        assert_eq!(id(&clone), id(&src), "a clone is the same repository");
        assert_eq!(id(&clone.join("apps/web")), id(&src.join("apps/web")));
        assert_ne!(
            id(&src.join("apps/web")),
            id(&src.join("apps/api")),
            "two folders of one monorepo are two"
        );

        run(&other, &["init", "-q", "-b", "main"]);
        std::fs::write(other.join("a.txt"), "a").unwrap();
        run(&other, &["add", "."]);
        run(
            &other,
            &[
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "first",
            ],
        );
        assert_ne!(id(&other), id(&src), "another repository");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// New repo: init, scaffold, commit — same as GitHub Desktop.
    #[test]
    fn new_repository_is_initialised_and_committed() {
        let parent = std::env::temp_dir().join(format!("init-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        std::fs::create_dir_all(&parent).unwrap();
        let p = parent.to_string_lossy().into_owned();

        let spec = |name: &'static str| NewRepository {
            name,
            parent: &p,
            description: "A demo",
            readme: true,
            gitignore: "Node",
            license: "MIT License",
        };
        let made = init_repository(&spec("demo-app")).expect("init");
        let dir = std::path::PathBuf::from(made["path"].as_str().unwrap());
        let f = dir.to_string_lossy().into_owned();

        // A repository, on `main`, with nothing left uncommitted…
        let i = info(&f);
        assert_eq!(i["isRepo"], true);
        assert_eq!(i["branch"], "main");
        assert_eq!(
            i["changed"], 0,
            "the scaffold is committed, not left staged"
        );
        // …holding exactly what the form asked for.
        let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
        assert!(readme.starts_with("# demo-app\n"), "{readme}");
        assert!(
            readme.contains("A demo"),
            "the description goes in the README: {readme}"
        );
        assert!(std::fs::read_to_string(dir.join(".gitignore"))
            .unwrap()
            .contains("node_modules/"));
        let license = std::fs::read_to_string(dir.join("LICENSE")).unwrap();
        assert!(license.starts_with("MIT License"), "{license}");
        // Upstream writes the copyright line as `[year] [fullname]`; every
        // token the writer knows about must be gone by the time it lands.
        for token in ["[year]", "[fullname]", "[project]", "{year}", "{fullname}"] {
            assert!(
                !license.contains(token),
                "{token} was left unfilled: {license}"
            );
        }
        assert!(
            license.contains(&current_year().to_string()),
            "the copyright year is filled in: {license}"
        );
        let commits = log(&f, 10).unwrap();
        assert_eq!(commits.len(), 1, "one initial commit");
        assert_eq!(commits[0]["subject"], "Initial commit");

        // Git had no identity of its own here, so the account's was used - and
        // written to this repo only, never to the machine's global config.
        if let Some(used) = made["identity"].as_str() {
            let author = git(&f, &["log", "-1", "--format=%an <%ae>"]).unwrap();
            assert_eq!(author.trim(), used, "the commit is authored as reported");
            assert!(
                line(&f, &["config", "--local", "user.email"]).is_some(),
                "the identity is set on the repo"
            );
            assert!(
                line(&f, &["config", "--global", "user.email"]).is_none(),
                "and never on the machine's global config"
            );
        }

        // Refuse a non-empty existing name; there is no undo.
        std::fs::write(dir.join("work.txt"), "mine\n").unwrap();
        assert!(init_repository(&spec("demo-app")).is_err());
        // …and a name carrying a path would put the repo somewhere else entirely.
        assert!(init_repository(&spec("../escape")).is_err());
        assert!(init_repository(&spec("nested/app")).is_err());
        assert!(init_repository(&spec("   ")).is_err());

        // No files asked for leaves a bare `git init`.
        let bare = init_repository(&NewRepository {
            name: "bare-app",
            parent: &p,
            description: "",
            readme: false,
            gitignore: "",
            license: "",
        })
        .expect("bare init");
        assert_eq!(bare["committed"], false);
        let bare_dir = std::path::PathBuf::from(bare["path"].as_str().unwrap());
        assert!(bare_dir.join(".git").is_dir(), "still a repository");
        assert!(!bare_dir.join("README.md").exists());
        assert!(!bare_dir.join("LICENSE").exists());

        // Every key the form offers writes the file it promises.
        let opts = repository_options();
        for key in opts["gitignore"].as_array().unwrap() {
            let k = key.as_str().unwrap();
            let made = init_repository(&NewRepository {
                name: &format!("ig-{k}"),
                parent: &p,
                description: "",
                readme: false,
                gitignore: k,
                license: "",
            })
            .expect("gitignore template");
            let at = std::path::PathBuf::from(made["path"].as_str().unwrap()).join(".gitignore");
            assert!(at.is_file(), "{k} wrote no .gitignore");
        }

        let _ = std::fs::remove_dir_all(&parent);
    }

    /// Mixed commit: a deletion plus a new file in one selection.
    #[test]
    fn commit_a_deletion_and_a_new_file() {
        let dir = std::env::temp_dir().join(format!("commit-mix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.to_string_lossy().into_owned();
        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("b.txt"), "two\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-m", "first"]);

        std::fs::remove_file(dir.join("a.txt")).unwrap();
        std::fs::write(dir.join("c.txt"), "new\n").unwrap();

        // Both show up, and the paths the UI ticks are the ones it sends back.
        let i = info(&f);
        let paths: Vec<String> = i["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["path"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(paths, vec!["a.txt".to_string(), "c.txt".to_string()]);

        // Deletion has no after; new file has no before.
        let gone = file_diff(&f, "a.txt").expect("deleted file opens");
        assert_eq!(gone["before"], "one\n");
        assert!(gone["after"].is_null());
        let fresh = file_diff(&f, "c.txt").expect("new file opens");
        assert!(fresh["before"].is_null());
        assert_eq!(fresh["after"], "new\n");

        // "Generate message" describes both halves in one diff.
        let d = diff(&f, &paths).expect("diff");
        assert!(d.contains("deleted file"), "{d}");
        assert!(d.contains("new file"), "{d}");

        // …and the commit itself stages the deletion and the addition together.
        action(&f, "commit", None, None, Some("mixed"), &paths).expect("commit");
        let after = info(&f);
        assert_eq!(after["changed"], 0, "nothing left over after the commit");
        let entry = log(&f, 1).unwrap()[0].clone();
        let names: Vec<&str> = entry["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|x| x["path"].as_str())
            .collect();
        assert!(
            names.contains(&"a.txt") && names.contains(&"c.txt"),
            "{entry}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One pass: a real repo, an edit, a feature branch, a commit, and a discard.
    #[test]
    fn repo_info_branch_commit_discard() {
        let dir = std::env::temp_dir().join(format!("git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.to_string_lossy().into_owned();

        // not a repo yet
        assert_eq!(info(&f)["isRepo"], false);

        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-m", "first"]);

        // clean tree
        let i = info(&f);
        assert_eq!(i["isRepo"], true);
        assert_eq!(i["branch"], "main");
        assert_eq!(i["changed"], 0);
        assert_eq!(head(&f).0.as_deref(), Some("main"));

        // an edit and a new file show up as working-tree changes
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new\n").unwrap();
        let i = info(&f);
        assert_eq!(i["changed"], 2);
        assert_eq!(i["untracked"], 1);
        let d = file_diff(&f, "a.txt").unwrap();
        assert_eq!(d["before"], "one\n");
        assert_eq!(d["after"], "two\n");
        assert!(file_diff(&f, "../escape").is_err());

        // GitHub Flow: feature branch off main, commit onto it
        action(&f, "branch", Some("feature/x"), Some("main"), None, &[]).unwrap();
        assert_eq!(branches(&f).unwrap()["current"], "feature/x");
        assert_eq!(branches(&f).unwrap()["default"], "main");
        action(&f, "commit", None, None, Some("second"), &[]).unwrap();
        assert_eq!(info(&f)["changed"], 0);
        run(
            &dir,
            &[
                "commit",
                "--allow-empty",
                "-m",
                "with body",
                "-m",
                "Line one\n\nLine two",
            ],
        );
        let l = log(&f, 10).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0]["subject"], "with body");
        assert_eq!(l[0]["body"], "Line one\n\nLine two");
        assert_eq!(l[1]["subject"], "second");
        assert_eq!(l[1]["files"], 2);
        assert!(l[1]["added"].as_i64().unwrap() >= 2);
        let hash = l[1]["hash"].as_str().unwrap();
        let cd = commit_file_diff(&f, hash, "a.txt").unwrap();
        assert_eq!(cd["before"], "one\n");
        assert_eq!(cd["after"], "two\n");

        // discard takes named files back to HEAD, and only those
        std::fs::write(dir.join("a.txt"), "three\n").unwrap();
        std::fs::write(dir.join("c.txt"), "keep\n").unwrap();
        action(&f, "discard", None, None, None, &["a.txt".into()]).unwrap();
        assert_eq!(restored(&dir.join("a.txt")), "two\n");
        assert!(dir.join("c.txt").exists());
        // an untracked file is discarded by deletion
        action(&f, "discard", None, None, None, &["c.txt".into()]).unwrap();
        assert!(!dir.join("c.txt").exists());
        // and nothing is thrown away without being named
        assert!(action(&f, "discard", None, None, None, &[]).is_err());
        assert!(action(&f, "branch", Some("bad name"), None, None, &[]).is_err());
        assert!(action(&f, "commit", None, None, Some("empty"), &[]).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new directory expands to its files, not one folder row.
    #[test]
    fn untracked_directory_lists_each_file() {
        let dir = std::env::temp_dir().join(format!("git-test-udir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        let f = dir.to_string_lossy().into_owned();
        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("root.txt"), "r\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-m", "first"]);

        std::fs::write(dir.join("calculator.js"), "1\n").unwrap();
        std::fs::write(dir.join("lib/logger.js"), "2\n").unwrap();
        std::fs::write(dir.join("lib/operations.js"), "3\n").unwrap();
        std::fs::write(dir.join("lib/parse.js"), "4\n").unwrap();

        let i = info(&f);
        let paths: Vec<&str> = i["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["path"].as_str())
            .collect();
        assert!(
            !paths.iter().any(|p| *p == "lib/" || *p == "lib"),
            "must not collapse to the directory: {paths:?}"
        );
        for want in [
            "calculator.js",
            "lib/logger.js",
            "lib/operations.js",
            "lib/parse.js",
        ] {
            assert!(paths.contains(&want), "missing {want} in {paths:?}");
        }
        assert_eq!(i["changed"], 4);
        assert_eq!(i["untracked"], 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Diff includes staged, unstaged, and new files.
    #[test]
    fn diff_covers_staged_unstaged_and_new_files() {
        let dir = std::env::temp_dir().join(format!("git-test-diff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.to_string_lossy().into_owned();
        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);

        // before the first commit there is no HEAD to diff against
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        run(&dir, &["add", "-A"]);
        assert!(diff(&f, &[]).unwrap().contains("+one"));
        run(&dir, &["commit", "-m", "first"]);

        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        run(&dir, &["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "staged then edited\n").unwrap();
        std::fs::write(dir.join("new.txt"), "brand new\n").unwrap();
        let d = diff(&f, &[]).unwrap();
        assert!(
            d.contains("+staged then edited"),
            "final state, not the staged half: {d}"
        );
        assert!(d.contains("+brand new"), "untracked file missing: {d}");

        // and a selection only describes what was selected
        let only_new = diff(&f, &["new.txt".into()]).unwrap();
        assert!(only_new.contains("+brand new"));
        assert!(!only_new.contains("staged then edited"));
        assert!(diff(&f, &["nothing.txt".into()]).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder deleted after it was added must not read as "just not a git
    /// repository" - that sent the workspace on to offer `git init` into a
    /// path that is not there any more.
    #[test]
    fn a_deleted_folder_is_reported_as_missing() {
        let root = std::env::temp_dir().join(format!("missing-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        let plain = root.join("plain");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        run(&repo, &["init", "-b", "main"]);

        let at = |p: &std::path::Path| info(&p.to_string_lossy());

        // Three states the UI has to tell apart.
        let live = at(&repo);
        assert_eq!(live["isRepo"], true);
        assert_eq!(
            live["missing"],
            Value::Null,
            "a live repo says nothing here"
        );

        let not_a_repo = at(&plain);
        assert_eq!(not_a_repo["isRepo"], false);
        assert_eq!(
            not_a_repo["missing"], false,
            "it exists, it just isn't a repo"
        );

        std::fs::remove_dir_all(&repo).unwrap();
        let gone = at(&repo);
        assert_eq!(gone["isRepo"], false);
        assert_eq!(gone["missing"], true, "the folder is gone: {gone}");
        // Still names the folder, so the UI can show which one went.
        assert_eq!(gone["folder"], repo.to_string_lossy().as_ref());

        // And initialising into it fails rather than recreating it.
        assert!(init_existing(&repo.to_string_lossy()).is_err());
        assert!(!repo.exists(), "a failed init must not create the folder");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A folder added to a project without git can be made a repository here,
    /// rather than dead-ending at "Not a git repository".
    #[test]
    fn an_existing_folder_becomes_a_repository() {
        let root = std::env::temp_dir().join(format!("init-existing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let plain = root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("notes.txt"), "already here\n").unwrap();
        let f = plain.to_string_lossy().into_owned();

        assert_eq!(info(&f)["isRepo"], false, "starts as a plain folder");
        let made = init_existing(&f).expect("init");
        assert_eq!(made["branch"], "main");

        // A repository on `main`, with the files that were already there
        // waiting as changes rather than committed behind the user's back.
        let i = info(&f);
        assert_eq!(i["isRepo"], true);
        assert_eq!(i["branch"], "main");
        assert!(
            i["changed"].as_i64().unwrap() > 0,
            "existing files show up as changes to commit: {i}"
        );
        assert!(
            log(&f, 10).map(|c| c.is_empty()).unwrap_or(true),
            "nothing is committed without being asked"
        );

        // Doing it twice, or inside a repo, would nest one repository in
        // another and silently shadow the outer one.
        assert!(init_existing(&f).is_err(), "already a repository");
        let nested = plain.join("inner");
        std::fs::create_dir_all(&nested).unwrap();
        let err = init_existing(&nested.to_string_lossy()).unwrap_err();
        assert!(err.contains("already tracked"), "{err}");

        assert!(init_existing(&root.join("gone").to_string_lossy()).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A project may watch a *subdirectory* of a repo.
    #[test]
    fn subdirectory_of_a_repo() {
        let dir = std::env::temp_dir().join(format!("git-test-sub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app")).unwrap();
        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("app/a.txt"), "one\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-m", "first"]);

        let sub = dir.join("app").to_string_lossy().into_owned();
        std::fs::write(dir.join("app/a.txt"), "two\n").unwrap();
        let i = info(&sub);
        assert_eq!(i["prefix"], "app/");
        assert_eq!(i["files"][0]["path"], "app/a.txt"); // repo-root relative
        assert_eq!(file_diff(&sub, "app/a.txt").unwrap()["before"], "one\n");

        // …and the root-relative path commits from the subdirectory
        action(
            &sub,
            "commit",
            None,
            None,
            Some("from sub"),
            &["app/a.txt".into()],
        )
        .unwrap();
        assert_eq!(info(&sub)["changed"], 0);
        std::fs::write(dir.join("app/a.txt"), "three\n").unwrap();
        action(&sub, "discard", None, None, None, &["app/a.txt".into()]).unwrap();
        assert_eq!(restored(&dir.join("app/a.txt")), "two\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A credential-helper stack trace becomes one actionable line. Which line
    /// depends on whether a GitHub token is stored, which is a property of the
    /// machine the test runs on - so assert the branch that matches it rather
    /// than only passing for a developer who has never connected GitHub.
    #[test]
    fn auth_error_without_token_is_short() {
        let raw = "Missing or invalid credentials. Error: connect ECONNREFUSED /var/folders/vscode-git.sock\n\
                   remote: Repository not found.\n\
                   fatal: Authentication failed for 'https://github.com/org/repo.git/'";
        let expected = if crate::github::token().is_none() {
            "Connect GitHub in Settings to fetch and push."
        } else {
            "GitHub sign-in failed - reconnect in Settings."
        };
        assert_eq!(friendly_error(raw), expected);
        // Either way it replaces the trace instead of forwarding it.
        assert!(!friendly_error(raw).contains("ECONNREFUSED"));
    }

    #[test]
    fn non_auth_error_keeps_git_summary() {
        let raw = "error: pathspec 'nope' did not match any file(s) known to git\n\
                   fatal: pathspec 'nope' did not match any file(s) known to git";
        assert_eq!(
            friendly_error(raw),
            "pathspec 'nope' did not match any file(s) known to git"
        );
    }

    /// The GitHub Desktop-style item actions: stage/unstage/ignore on files,
    /// rebase/compare on branches, revert/reset/tag/cherry-pick/amend on commits.
    #[test]
    fn item_actions_on_files_branches_and_commits() {
        let dir = std::env::temp_dir().join(format!("git-test-items-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.to_string_lossy().into_owned();
        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-m", "first"]);

        // -- files: stage / unstage flip the index, nothing else --
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("new.log"), "log\n").unwrap();
        action(&f, "stage", None, None, None, &["a.txt".into()]).unwrap();
        assert_eq!(info(&f)["staged"], 1);
        action(&f, "unstage", None, None, None, &["a.txt".into()]).unwrap();
        assert_eq!(info(&f)["staged"], 0);
        assert!(action(&f, "stage", None, None, None, &[]).is_err());

        // -- ignore: a pattern lands in the root .gitignore once, anchored paths, and
        //    the file disappears from status --
        action(&f, "ignore", None, None, None, &["*.log".into()]).unwrap();
        action(&f, "ignore", None, None, None, &["*.log".into()]).unwrap();
        let gi = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert_eq!(gi.matches("*.log").count(), 1);
        assert!(!info(&f)["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["path"] == "new.log"));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/x.txt"), "x\n").unwrap();
        action(&f, "ignore", None, None, None, &["sub/".into()]).unwrap();
        let gi = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(gi.lines().any(|l| l == "/sub/"), "{gi}");
        assert!(action(&f, "ignore", None, None, None, &["../etc".into()]).is_err());
        std::fs::remove_dir_all(dir.join("sub")).unwrap();
        std::fs::remove_file(dir.join("new.log")).unwrap();

        // -- commits: revert adds an inverse commit, reset walks back --
        action(
            &f,
            "commit",
            None,
            None,
            Some("second"),
            &["a.txt".into(), ".gitignore".into()],
        )
        .unwrap();
        let second = line(&f, &["rev-parse", "HEAD"]).unwrap();
        action(&f, "revert", Some(&second), None, None, &[]).unwrap();
        assert_eq!(restored(&dir.join("a.txt")), "one\n");
        assert_eq!(log(&f, 10).unwrap().len(), 3);
        action(&f, "reset", Some(&second), Some("hard"), None, &[]).unwrap();
        assert_eq!(restored(&dir.join("a.txt")), "two\n");
        assert_eq!(log(&f, 10).unwrap().len(), 2);
        assert!(action(&f, "reset", Some(&second), Some("sideways"), None, &[]).is_err());

        // amend rewrites HEAD's message (and takes named files with it)
        std::fs::write(dir.join("a.txt"), "three\n").unwrap();
        action(
            &f,
            "amend",
            None,
            None,
            Some("second, amended"),
            &["a.txt".into()],
        )
        .unwrap();
        let top = &log(&f, 1).unwrap()[0];
        assert_eq!(top["subject"], "second, amended");
        assert_eq!(log(&f, 10).unwrap().len(), 2);
        assert_eq!(info(&f)["changed"], 0);

        // tags: lightweight and annotated, bad names refused
        action(&f, "tag", Some("v1"), None, None, &[]).unwrap();
        action(&f, "tag", Some("v1.1"), Some("HEAD"), Some("release"), &[]).unwrap();
        assert!(action(&f, "tag", Some("bad name"), None, None, &[]).is_err());
        assert_eq!(
            line(&f, &["tag", "--list", "v1*"]).unwrap().lines().count(),
            2
        );

        // -- branches: compare counts both directions, rebase replays cleanly --
        action(&f, "branch", Some("feature"), Some("main"), None, &[]).unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        action(&f, "commit", None, None, Some("on feature"), &[]).unwrap();
        action(&f, "checkout", Some("main"), None, None, &[]).unwrap();
        std::fs::write(dir.join("c.txt"), "c\n").unwrap();
        action(&f, "commit", None, None, Some("on main"), &[]).unwrap();
        let cmp = compare(&f, "main", "feature").unwrap();
        assert_eq!(cmp["ahead"], 1);
        assert_eq!(cmp["behind"], 1);
        assert_eq!(cmp["commits"][0]["subject"], "on feature");
        assert!(compare(&f, "--exec=x", "feature").is_err());

        action(&f, "checkout", Some("feature"), None, None, &[]).unwrap();
        action(&f, "rebase", Some("main"), None, None, &[]).unwrap();
        assert!(dir.join("c.txt").exists());
        assert_eq!(compare(&f, "main", "feature").unwrap()["behind"], 0);

        // cherry-pick onto another branch switches there and applies the commit
        let feat = line(&f, &["rev-parse", "HEAD"]).unwrap();
        action(&f, "cherry-pick", Some(&feat), Some("main"), None, &[]).unwrap();
        assert_eq!(branches(&f).unwrap()["current"], "main");
        assert!(dir.join("b.txt").exists());

        // a conflicting revert is aborted, not left half-done
        std::fs::write(dir.join("a.txt"), "four\n").unwrap();
        action(&f, "commit", None, None, Some("four"), &[]).unwrap();
        let err = action(&f, "revert", Some(&second), None, None, &[]).unwrap_err();
        assert!(err.contains("aborted"), "{err}");
        assert!(!sequencer_in_progress(&f, "REVERT_HEAD"));
        assert_eq!(info(&f)["changed"], 0);

        // checkout-commit detaches HEAD
        action(&f, "checkout-commit", Some(&second), None, None, &[]).unwrap();
        assert!(line(&f, &["symbolic-ref", "-q", "--short", "HEAD"]).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ignore_patterns_are_anchored_or_extensions() {
        assert_eq!(ignore_pattern("*.log").unwrap(), "*.log");
        assert_eq!(ignore_pattern("src/gen").unwrap(), "/src/gen");
        assert_eq!(ignore_pattern("build/").unwrap(), "/build/");
        assert!(ignore_pattern("../x").is_err());
        assert!(ignore_pattern("*.a/b").is_err());
        assert!(ignore_pattern("").is_err());
    }

    /// rename, merge, stash/pop, delete - and the guard rails on each.
    #[test]
    fn merge_stash_rename_delete() {
        let dir = std::env::temp_dir().join(format!("git-test-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.to_string_lossy().into_owned();
        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-m", "first"]);

        // feature work, renamed mid-flight
        action(&f, "branch", Some("feature/x"), Some("main"), None, &[]).unwrap();
        std::fs::write(dir.join("b.txt"), "feature\n").unwrap();
        action(&f, "commit", None, None, Some("feature work"), &[]).unwrap();
        action(&f, "rename-branch", Some("feature/y"), None, None, &[]).unwrap();
        assert_eq!(branches(&f).unwrap()["current"], "feature/y");
        assert!(action(&f, "rename-branch", Some("bad name"), None, None, &[]).is_err());
        // rename a branch you are not on (the branch switcher right-click)
        action(&f, "checkout", Some("main"), None, None, &[]).unwrap();
        action(
            &f,
            "rename-branch",
            Some("feature/z"),
            Some("feature/y"),
            None,
            &[],
        )
        .unwrap();
        assert_eq!(branches(&f).unwrap()["current"], "main");
        action(&f, "checkout", Some("feature/z"), None, None, &[]).unwrap();
        action(&f, "rename-branch", Some("feature/y"), None, None, &[]).unwrap();
        assert_eq!(branches(&f).unwrap()["current"], "feature/y");

        // stash parks everything (untracked too), pop brings it back
        std::fs::write(dir.join("c.txt"), "wip\n").unwrap();
        action(&f, "stash", None, None, None, &[]).unwrap();
        let i = info(&f);
        assert_eq!(i["changed"], 0);
        assert_eq!(i["stashes"], 1);
        assert!(action(&f, "stash", None, None, None, &[]).is_err()); // nothing left
        action(&f, "stash-pop", None, None, None, &[]).unwrap();
        let i = info(&f);
        assert_eq!(i["changed"], 1);
        assert_eq!(i["stashes"], 0);
        std::fs::remove_file(dir.join("c.txt")).unwrap();

        // merge the feature into main, then the branch can go
        action(&f, "checkout", Some("main"), None, None, &[]).unwrap();
        action(&f, "merge", Some("feature/y"), None, None, &[]).unwrap();
        assert!(dir.join("b.txt").exists());
        action(&f, "delete-branch", Some("feature/y"), None, None, &[]).unwrap();
        assert!(!branches(&f).unwrap()["local"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "feature/y"));

        // deleting the checked-out branch hops to the default branch first…
        action(&f, "branch", Some("feature/z"), Some("main"), None, &[]).unwrap();
        action(&f, "delete-branch", Some("feature/z"), None, None, &[]).unwrap();
        assert_eq!(branches(&f).unwrap()["current"], "main");
        // …and the default branch itself stays put
        assert!(action(&f, "delete-branch", Some("main"), None, None, &[]).is_err());

        // a conflicting merge reads as conflicts, not git noise
        action(&f, "branch", Some("clash"), Some("main"), None, &[]).unwrap();
        std::fs::write(dir.join("a.txt"), "theirs\n").unwrap();
        action(&f, "commit", None, None, Some("theirs"), &[]).unwrap();
        action(&f, "checkout", Some("main"), None, None, &[]).unwrap();
        std::fs::write(dir.join("a.txt"), "ours\n").unwrap();
        action(&f, "commit", None, None, Some("ours"), &[]).unwrap();
        let err = action(&f, "merge", Some("clash"), None, None, &[]).unwrap_err();
        assert!(err.contains("conflict"), "unexpected: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn github_repo_parsing() {
        for input in [
            "owner/repo",
            "https://github.com/owner/repo",
            "https://github.com/owner/repo.git",
            "https://github.com/owner/repo/",
            "github.com/owner/repo",
            "git@github.com:owner/repo.git",
        ] {
            let (url, name) = parse_github_repo(input).unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(url, "https://github.com/owner/repo.git", "{input}");
            assert_eq!(name, "repo", "{input}");
        }
        assert_eq!(parse_github_repo("o/repo.js").unwrap().1, "repo.js");
        for bad in [
            "",
            "repo",
            "owner/repo/tree/main",
            "https://gitlab.com/owner/repo",
            "owner/re po",
            "-flag/$(rm)",
        ] {
            assert!(parse_github_repo(bad).is_err(), "should reject {bad}");
        }
    }

    #[test]
    fn branch_header_parsing() {
        let (b, u, a, be) = parse_branch_header("## main...origin/main [ahead 1, behind 2]");
        assert_eq!(
            (b.as_deref(), u.as_deref(), a, be),
            (Some("main"), Some("origin/main"), 1, 2)
        );
        let (b, u, a, _) = parse_branch_header("## feature/x");
        assert_eq!((b.as_deref(), u, a), (Some("feature/x"), None, 0));
        assert_eq!(parse_branch_header("## HEAD (no branch)").0, None);
        assert_eq!(
            parse_branch_header("## No commits yet on main")
                .0
                .as_deref(),
            Some("main")
        );
    }

    /// Remote-tracking refs belong only in Remote.
    #[test]
    fn remote_feature_branch_is_not_listed_as_local() {
        let dir = std::env::temp_dir().join(format!(
            "git-branch-list-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.to_string_lossy().into_owned();
        run(&dir, &["init", "-b", "main"]);
        run(&dir, &["config", "user.email", "t@example.com"]);
        run(&dir, &["config", "user.name", "Test"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-m", "first"]);
        run(
            &dir,
            &["update-ref", "refs/remotes/origin/HEAD", "refs/heads/main"],
        );
        run(
            &dir,
            &[
                "update-ref",
                "refs/remotes/origin/feature/branch-feature",
                "HEAD",
            ],
        );
        // leftover from porcelain `git branch` treating a remote name as create
        run(
            &dir,
            &[
                "update-ref",
                "refs/heads/origin/feature/branch-feature",
                "HEAD",
            ],
        );

        let b = branches(&f).unwrap();
        let local: Vec<&str> = b["local"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|x| x["name"].as_str())
            .collect();
        let remote: Vec<&str> = b["remote"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|x| x["name"].as_str())
            .collect();
        assert_eq!(local, ["main"]);
        assert!(
            remote.contains(&"origin/feature/branch-feature"),
            "{remote:?}"
        );
        assert!(
            !remote.iter().any(|n| n.ends_with("/HEAD") || *n == "HEAD"),
            "symbolic remote HEAD is not a branch: {remote:?}"
        );
        assert!(
            !local
                .iter()
                .any(|n| n.contains("origin/") || n.starts_with('/') || n.starts_with("heads/")),
            "remote-tracking names must not appear under Local: {local:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
