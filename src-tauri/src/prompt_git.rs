//! Mini-git per project: one commit is the snapshot of every watched folder
//! at a prompt. Revert reads that commit; the project's own git is untouched.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};

use crate::proc;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ponytail: text files <512KB; same walk as the baseline scanner.
const MAX_FILE_BYTES: u64 = 512 * 1024;
const SKIP_DIRS: [&str; 3] = ["node_modules", "target", "dist"];
/// A file written this recently is re-read even when its size and mtime match
/// the copy: a coarse filesystem clock can hide a same-size rewrite in one tick.
const FRESH: Duration = Duration::from_secs(2);
/// An `index.lock` this old was left by a git that died mid-snapshot (the app
/// quit). Every later snapshot failed on it until it was removed by hand.
const STALE_LOCK: Duration = Duration::from_secs(30);

/// One mini-git operation per repo at a time. The capture watcher, the turn
/// flush, the hook spool and Agent Mode all snapshot the same repo; two `git
/// add` at once is an `index.lock` failure, and that prompt silently lost its
/// window.
static REPO_LOCKS: Mutex<Vec<(PathBuf, Arc<Mutex<()>>)>> = Mutex::new(Vec::new());

fn repo_lock(repo: &Path) -> Arc<Mutex<()>> {
    let mut all = REPO_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, m)) = all.iter().find(|(p, _)| p == repo) {
        return Arc::clone(m);
    }
    let m = Arc::new(Mutex::new(()));
    all.push((repo.to_path_buf(), Arc::clone(&m)));
    m
}

/// What the folder's own top-level `.gitignore` leaves out. Build output an
/// agent's `npm run build` rewrites is not that prompt's change, and walking
/// it made every snapshot slower.
// ponytail: the root file only; plain names, `*suffix` and plain paths.
// Negations and inner globs are ignored, so this under-ignores, never over.
#[derive(Default)]
struct Ignore {
    /// (name, directories only)
    names: Vec<(String, bool)>,
    suffixes: Vec<(String, bool)>,
    paths: Vec<(String, bool)>,
}

impl Ignore {
    fn load(root: &Path) -> Self {
        let mut ig = Ignore::default();
        let Ok(text) = std::fs::read_to_string(root.join(".gitignore")) else {
            return ig;
        };
        let glob = |s: &str| s.contains(['*', '?', '[', '\\']);
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let dir_only = line.ends_with('/');
            let line = line.trim_end_matches('/');
            let anchored = line.starts_with('/');
            let p = line.trim_start_matches('/');
            let p = p.strip_prefix("**/").filter(|_| !anchored).unwrap_or(p);
            if p.is_empty() {
                continue;
            }
            if anchored || p.contains('/') {
                if !glob(p) {
                    ig.paths.push((p.to_string(), dir_only));
                }
            } else if let Some(suffix) = p.strip_prefix('*') {
                if !suffix.is_empty() && !glob(suffix) {
                    ig.suffixes.push((suffix.to_string(), dir_only));
                }
            } else if !glob(p) {
                ig.names.push((p.to_string(), dir_only));
            }
        }
        ig
    }

    fn skips(&self, rel: &str, name: &str, is_dir: bool) -> bool {
        let fits = |dir_only: bool| is_dir || !dir_only;
        self.names.iter().any(|(n, d)| fits(*d) && n == name)
            || self
                .suffixes
                .iter()
                .any(|(s, d)| fits(*d) && name.ends_with(s.as_str()))
            || self.paths.iter().any(|(p, d)| fits(*d) && p == rel)
    }
}

fn rel_of(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Candidate files under `root`: not hidden, not in a dependency or output
/// dir, not in the root `.gitignore`, at most [`MAX_FILE_BYTES`]. The callback
/// gets the slash-separated relative path, the path, and its metadata.
fn walk_files(
    root: &Path,
    mut f: impl FnMut(&str, &Path, &std::fs::Metadata) -> Result<(), String>,
) -> Result<(), String> {
    let ignore = Ignore::load(root);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(crate::paths::readable(&dir)) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let p = crate::paths::logical_path(&e.path());
            let Ok(ft) = e.file_type() else { continue };
            let rel = rel_of(root, &p);
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) && !ignore.skips(&rel, &name, true) {
                    stack.push(p);
                }
                continue;
            }
            if ignore.skips(&rel, &name, false) {
                continue;
            }
            // Not only `is_file()`: OneDrive placeholders on Windows are
            // reparse points, so `is_file()` is false and the tree would
            // snapshot empty.
            let Ok(meta) = e.metadata() else { continue };
            if meta.len() > MAX_FILE_BYTES {
                continue;
            }
            f(&rel, &p, &meta)?;
        }
    }
    Ok(())
}

/// Walk text files under `root`. The callback sees one file, then that text
/// is dropped — a snapshot must not hold the whole tree at once.
pub(crate) fn for_each_text_file(
    root: &Path,
    mut f: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    walk_files(root, |rel, path, _| {
        let Some(bytes) = read_shared(path) else {
            return Ok(());
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return Ok(());
        };
        f(rel, &text)
    })
}

fn sanitize(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn base_dir() -> PathBuf {
    #[cfg(test)]
    {
        std::env::temp_dir().join(format!("op-pgit-{}", std::process::id()))
    }
    #[cfg(not(test))]
    {
        crate::paths::app_data_dir().join("prompt-git")
    }
}

pub fn repo_dir(project_id: &str) -> PathBuf {
    base_dir().join(sanitize(project_id))
}

pub fn drop_repo(project_id: &str) {
    let repo = repo_dir(project_id);
    let m = repo_lock(&repo);
    let _guard = m.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_dir_all(&repo);
}

/// Drop the repo of every project not in `keep` - a delete that raced a
/// snapshot, or one from a build that never dropped them. Returns how many.
pub fn drop_orphans(keep: &[String]) -> usize {
    let keep: Vec<String> = keep.iter().map(|id| sanitize(id)).collect();
    let mut n = 0;
    for entry in std::fs::read_dir(base_dir())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        // the shared gitconfig is a file; every repo is a directory
        if !entry.path().is_dir() || keep.contains(&name) {
            continue;
        }
        let repo = entry.path();
        let m = repo_lock(&repo);
        let _guard = m.lock().unwrap_or_else(|e| e.into_inner());
        if std::fs::remove_dir_all(&repo).is_ok() {
            n += 1;
        }
    }
    n
}

fn git_command(repo: &Path, args: &[&str]) -> Command {
    // Forward slashes: Git for Windows / MSYS eat `\` in `-C C:\Users\...`.
    let repo_arg = repo.to_string_lossy().replace('\\', "/");
    let mut cmd = proc::command("git");
    cmd.arg("-c")
        .arg("safe.directory=*")
        .arg("-c")
        .arg("core.longpaths=true")
        .arg("-c")
        .arg("core.autocrlf=false")
        .arg("-c")
        .arg("core.safecrlf=false")
        .arg("-c")
        .arg("commit.gpgsign=false")
        .arg("-c")
        .arg("core.filemode=false")
        .arg("-C")
        .arg(&repo_arg)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", isolated_config())
        .env("GNUPGHOME", repo.join(".git"));
    cmd
}

fn git_once(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = git_command(repo, args)
        .output()
        .map_err(|e| format!("git could not be run: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let msg = if msg.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            msg
        };
        return Err(if msg.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or(""))
        } else {
            msg
        });
    }
    Ok(out.stdout)
}

/// Stdout as git wrote it. File contents must keep their whitespace: a
/// trimmed `after` never matched the file on disk, so Revert skipped it.
fn git_raw(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    git_once(repo, args).or_else(|_| {
        // A scanner or another OpenPrompt build can hold a file for a moment.
        std::thread::sleep(Duration::from_millis(150));
        git_once(repo, args)
    })
}

/// A one-line answer (a sha, a ref), trimmed.
fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    git_raw(repo, args).map(|b| String::from_utf8_lossy(&b).trim().to_string())
}

const ISOLATED_CONFIG: &str = "[user]\n\
     \tname = OpenPrompt\n\
     \temail = openprompt@local\n\
     [commit]\n\
     \tgpgsign = false\n\
     [tag]\n\
     \tgpgsign = false\n\
     [core]\n\
     \tautocrlf = false\n\
     \tsafecrlf = false\n\
     \tlongpaths = true\n\
     \tfilemode = false\n\
     \tfscache = true\n\
     [safe]\n\
     \tdirectory = *\n";

/// User gitconfig (gpgsign, global gitignore, commit-msg hooks, templateDir)
/// must not apply to this throwaway repo. Main-tab git still uses the user's.
/// `fscache` comes from Git for Windows' system config, which NOSYSTEM drops.
fn isolated_config() -> PathBuf {
    static WRITTEN: Mutex<bool> = Mutex::new(false);
    let p = base_dir().join("gitconfig");
    // Written once per run, not truncated under a running git on every call.
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if !*written || !p.is_file() {
        let _ = std::fs::create_dir_all(base_dir());
        *written = std::fs::write(&p, ISOLATED_CONFIG).is_ok();
    }
    p
}

fn ensure_repo(repo: &Path) -> Result<(), String> {
    std::fs::create_dir_all(repo).map_err(err)?;
    // autocrlf, longpaths and gpgsign come from the isolated config and the
    // `-c` flags on every call; three `git config` runs added nothing.
    if !repo.join(".git").is_dir() {
        git(repo, &["init", "-q"])?;
    }
    Ok(())
}

fn clear_stale_lock(repo: &Path) {
    let lock = repo.join(".git").join("index.lock");
    let stale = std::fs::metadata(&lock)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age >= STALE_LOCK);
    if stale && std::fs::remove_file(&lock).is_ok() {
        crate::paths::log_line("mini-git: removed a stale index.lock");
    }
}

/// HEAD from the files git keeps it in, so an unchanged tree costs no process.
fn head(repo: &Path) -> Option<String> {
    crate::git::read_head_in(&repo.join(".git")).unwrap_or_else(|| {
        git(repo, &["rev-parse", "--verify", "-q", "HEAD"])
            .ok()
            .filter(|s| crate::git::is_sha(s))
    })
}

/// Present while a snapshot's files are written but not yet committed, so a
/// failed commit is retried instead of looking clean next time.
fn pending_path(repo: &Path) -> PathBuf {
    repo.join(".git").join("openprompt-pending")
}

fn map_path(repo: &Path) -> PathBuf {
    repo.join(".git").join("openprompt-folders")
}

fn load_map(repo: &Path) -> Map<String, Value> {
    std::fs::read_to_string(map_path(repo))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_map(repo: &Path, map: &Map<String, Value>) -> Result<(), String> {
    if let Some(dir) = map_path(repo).parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    std::fs::write(map_path(repo), serde_json::to_string(map).map_err(err)?).map_err(err)
}

fn prefix_for(repo: &Path, folder: &str) -> Result<String, String> {
    let want = crate::paths::folder_key(folder);
    let mut map = load_map(repo);
    if let Some(k) = map
        .keys()
        .find(|k| crate::paths::folder_key(k) == want)
        .cloned()
    {
        let p = map
            .get(&k)
            .and_then(|v| v.as_str())
            .unwrap_or("d0")
            .to_string();
        if k != folder {
            if let Some(v) = map.remove(&k) {
                map.insert(folder.to_string(), v);
                save_map(repo, &map)?;
            }
        }
        return Ok(p);
    }
    let p = format!("d{}", map.len());
    map.insert(folder.to_string(), json!(p));
    save_map(repo, &map)?;
    Ok(p)
}

/// Snapshot every watched folder into the project's mini-git. Returns HEAD.
pub fn commit_snapshot(project_id: &str, folders: &[String]) -> Result<String, String> {
    snapshot(project_id, folders).map(|(_, now)| now)
}

/// The newest snapshot committed at or before `ms` (epoch ms), if any.
///
/// A turn logged after it ended (Cursor) has to be diffed from the tree as it
/// stood when the prompt was sent. HEAD before the capture is not that tree:
/// a background or other-agent snapshot may already hold the turn's writes.
pub fn snapshot_before(project_id: &str, ms: u64) -> Option<String> {
    if project_id.is_empty() {
        return None;
    }
    // Git reads a number as epoch seconds only from 100000000 (1973) up; a
    // smaller one is a relative date and matched HEAD. No snapshot is older.
    let secs = ms / 1000;
    let repo = repo_dir(project_id);
    if secs < 100_000_000 || !repo.join(".git").is_dir() {
        return None;
    }
    let m = repo_lock(&repo);
    let _guard = m.lock().unwrap_or_else(|e| e.into_inner());
    let before = format!("--before={secs}");
    git(&repo, &["rev-list", "-1", &before, "HEAD"])
        .ok()
        .filter(|s| crate::git::is_sha(s))
}

/// Every snapshot as (commit time in epoch ms, sha), oldest first.
pub fn snapshots(project_id: &str) -> Vec<(u64, String)> {
    let repo = repo_dir(project_id);
    if project_id.is_empty() || !repo.join(".git").is_dir() {
        return vec![];
    }
    let m = repo_lock(&repo);
    let _guard = m.lock().unwrap_or_else(|e| e.into_inner());
    git(&repo, &["log", "--reverse", "--format=%ct %H"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (t, sha) = l.split_once(' ')?;
            Some((t.parse::<u64>().ok()? * 1000, sha.to_string()))
        })
        .collect()
}

/// Snapshot every watched folder. Returns HEAD before and after; they are the
/// same commit when nothing changed since the last snapshot, which then costs
/// a walk of file sizes and times and no git process at all.
pub fn snapshot(project_id: &str, folders: &[String]) -> Result<(Option<String>, String), String> {
    if project_id.is_empty() {
        return Err("no project for mini-git".into());
    }
    let repo = repo_dir(project_id);
    let m = repo_lock(&repo);
    let _guard = m.lock().unwrap_or_else(|e| e.into_inner());
    ensure_repo(&repo)?;
    clear_stale_lock(&repo);
    let prev = head(&repo);
    let pending = pending_path(&repo);
    let mut changed = prev.is_none() || pending.exists();
    // Repo-relative paths actually written or removed. `git add` of just
    // these avoids hashing the whole mirror every time one file changes,
    // which on Windows was a burst of console processes and a stuck machine.
    let mut touched = Vec::new();
    for folder in folders {
        if !Path::new(folder).is_dir() {
            continue;
        }
        let prefix = prefix_for(&repo, folder)?;
        for rel in sync_tree(&repo.join(&prefix), Path::new(folder))? {
            changed = true;
            touched.push(format!("{prefix}/{rel}"));
        }
    }
    if let (false, Some(h)) = (changed, &prev) {
        return Ok((prev.clone(), h.clone()));
    }
    let _ = std::fs::write(&pending, "");
    git_add(&repo, &touched)?;
    git(
        &repo,
        &[
            "-c",
            "user.name=OpenPrompt",
            "-c",
            "user.email=openprompt@local",
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "snapshot",
        ],
    )?;
    let _ = std::fs::remove_file(&pending);
    let now = head(&repo).ok_or("mini-git has no HEAD after a commit")?;
    Ok((prev, now))
}

/// Read a file another process may still be writing. A single sharing
/// violation used to keep the previous copy, so that file never joined the
/// turn's diff.
fn read_shared(path: &Path) -> Option<Vec<u8>> {
    let path = crate::paths::readable(path);
    for attempt in 0..4 {
        match std::fs::read(&path) {
            Ok(bytes) => return Some(bytes),
            Err(_) if attempt < 3 => std::thread::sleep(Duration::from_millis(30 * (attempt + 1))),
            Err(_) => return None,
        }
    }
    None
}

/// Stage `paths` (repo-relative, `/` separators). An empty list, or a change
/// that touches most of the tree, falls back to `git add -A`.
fn git_add(repo: &Path, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() || paths.len() > 200 {
        git(repo, &["add", "-A"])?;
        return Ok(());
    }
    for chunk in paths.chunks(48) {
        let mut args = vec!["add", "-A", "--"];
        args.extend(chunk.iter().map(String::as_str));
        git(repo, &args)?;
    }
    Ok(())
}

/// `d0\src\a.ts` and `d0/src/a.ts` are the same mini-git path. Git for
/// Windows sometimes prints the backslash form; dropping those rows is how a
/// snapshot recorded only some of the files it had just copied.
fn prefixed_rel(git_path: &str) -> Option<(String, String)> {
    let git_path = git_path.trim().trim_matches('\0').replace('\\', "/");
    let (prefix, rel) = git_path.split_once('/')?;
    if prefix.is_empty() || rel.is_empty() || rel.split('/').any(|s| s == "..") {
        return None;
    }
    Some((prefix.to_string(), rel.to_string()))
}

/// Mirror `root`'s text files into `dest`, writing only what changed so `git
/// add` hashes only those. Each returned path (relative, `/`) was written or
/// removed.
fn sync_tree(dest: &Path, root: &Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dest).map_err(err)?;
    let now = SystemTime::now();
    let mut keep = HashSet::new();
    let mut touched = Vec::new();
    walk_files(root, |rel, src, meta| {
        if rel.is_empty() || rel.split('/').any(|s| s == "..") {
            return Ok(());
        }
        let copy = dest.join(rel);
        let copy_meta = std::fs::metadata(&copy).ok();
        let src_time = meta.modified().ok();
        let settled = src_time
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age >= FRESH);
        // The copy carries its source's size and mtime: unchanged, not read.
        if let (true, Some(cm)) = (settled, &copy_meta) {
            if cm.len() == meta.len() && cm.modified().ok() == src_time {
                keep.insert(rel.to_string());
                return Ok(());
            }
        }
        let bytes = match read_shared(src) {
            Some(b) => b,
            None => {
                // Locked mid-write (Windows): keep the last copy rather than
                // record a delete now and a create on the next snapshot.
                if copy_meta.is_some() {
                    keep.insert(rel.to_string());
                }
                return Ok(());
            }
        };
        if std::str::from_utf8(&bytes).is_err() {
            return Ok(());
        }
        keep.insert(rel.to_string());
        let same = copy_meta.as_ref().map(|m| m.len()) == Some(bytes.len() as u64)
            && std::fs::read(&copy).ok().as_deref() == Some(&bytes[..]);
        if !same {
            if let Some(dir) = copy.parent() {
                std::fs::create_dir_all(dir).map_err(err)?;
            }
            std::fs::write(&copy, &bytes).map_err(err)?;
            touched.push(rel.to_string());
        }
        if let (true, Some(t)) = (settled, src_time) {
            if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&copy) {
                let _ = file.set_modified(t);
            }
        }
        Ok(())
    })?;
    touched.extend(prune(dest, dest, &keep));
    Ok(touched)
}

/// Drop files that disappeared since the last snapshot. Ignore lock errors
/// (Windows Defender / OneDrive); the next snapshot will retry. The paths
/// that were removed, relative to `root`.
fn prune(root: &Path, dir: &Path, keep: &HashSet<String>) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let Ok(rel) = p.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            removed.extend(prune(root, &p, keep));
            let _ = std::fs::remove_dir(&p);
        } else if !keep.contains(&rel) && std::fs::remove_file(&p).is_ok() {
            removed.push(rel);
        }
    }
    removed
}

#[derive(Debug)]
pub struct SnapshotDiff {
    pub folder: String,
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Files that changed between two mini-git commits, mapped back to real folders.
pub fn diff_snapshots(
    project_id: &str,
    before: &str,
    after: &str,
) -> Result<Vec<SnapshotDiff>, String> {
    if before == after {
        return Ok(vec![]);
    }
    let repo = repo_dir(project_id);
    let m = repo_lock(&repo);
    let _guard = m.lock().unwrap_or_else(|e| e.into_inner());
    // -z: paths as they are, not C-quoted when they hold spaces or non-ASCII.
    let out = git_raw(
        &repo,
        &["diff", "--name-status", "-z", "--no-renames", before, after],
    )?;
    let out = String::from_utf8_lossy(&out);
    let folders: HashMap<String, String> = load_map(&repo)
        .into_iter()
        .filter_map(|(folder, v)| Some((v.as_str()?.to_string(), folder)))
        .collect();
    // (folder, relative path, path in the mini-git, status)
    let mut rows = vec![];
    let mut fields = out.split('\0');
    while let (Some(status), Some(git_path)) = (fields.next(), fields.next()) {
        let Some(status) = status.trim().chars().next() else {
            break;
        };
        let Some((prefix, rel)) = prefixed_rel(git_path) else {
            continue;
        };
        let Some(folder) = folders.get(&prefix) else {
            continue;
        };
        let git_key = format!("{prefix}/{rel}");
        rows.push((folder.clone(), rel, git_key, status));
    }
    let specs: Vec<Option<String>> = rows
        .iter()
        .flat_map(|(_, _, git_path, status)| {
            [
                (*status != 'A').then(|| format!("{before}:{git_path}")),
                (*status != 'D').then(|| format!("{after}:{git_path}")),
            ]
        })
        .collect();
    let mut blobs = cat_blobs(&repo, &specs)?.into_iter();
    let mut diffs = vec![];
    for (folder, path, _, _) in rows {
        let (before_text, after_text) = (blobs.next().flatten(), blobs.next().flatten());
        if before_text == after_text {
            continue;
        }
        diffs.push(SnapshotDiff {
            folder,
            path,
            before: before_text,
            after: after_text,
        });
    }
    Ok(diffs)
}

/// One file of `folder` as snapshot `sha` holds it.
pub fn file_at(project_id: &str, sha: &str, folder: &str, rel: &str) -> Option<String> {
    let repo = repo_dir(project_id);
    let m = repo_lock(&repo);
    let _guard = m.lock().unwrap_or_else(|e| e.into_inner());
    let want = crate::paths::folder_key(folder);
    let prefix = load_map(&repo)
        .into_iter()
        .find(|(f, _)| crate::paths::folder_key(f) == want)?
        .1
        .as_str()?
        .to_string();
    cat_blobs(&repo, &[Some(format!("{sha}:{prefix}/{rel}"))])
        .ok()?
        .pop()
        .flatten()
}

/// Every requested blob through one `git cat-file --batch`, in order; `None`
/// where a spec is `None` or missing. One process instead of two per file.
fn cat_blobs(repo: &Path, specs: &[Option<String>]) -> Result<Vec<Option<String>>, String> {
    let wanted: Vec<&str> = specs
        .iter()
        .flatten()
        .map(String::as_str)
        .filter(|s| !s.contains('\n'))
        .collect();
    if wanted.is_empty() {
        return Ok(vec![None; specs.len()]);
    }
    let mut cmd = git_command(repo, &["cat-file", "--batch"]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("git could not be run: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("git cat-file has no stdin")?;
    let input: String = wanted.iter().map(|s| format!("{s}\n")).collect();
    // Written off-thread: git answers while it reads, and a full stdout pipe
    // would stall both sides.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let out = child.wait_with_output().map_err(err)?;
    let _ = writer.join();
    let bytes = &out.stdout[..];
    let mut found: HashMap<&str, String> = HashMap::new();
    let mut pos = 0;
    for spec in &wanted {
        let Some(nl) = bytes[pos..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let header = String::from_utf8_lossy(&bytes[pos..pos + nl]).into_owned();
        pos += nl + 1;
        // `<oid> blob <size>`, or `<spec> missing`
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            continue;
        }
        let mut parts = header.split(' ');
        let (Some(_), Some(kind), Some(Ok(size))) = (
            parts.next(),
            parts.next(),
            parts.next().map(str::parse::<usize>),
        ) else {
            break;
        };
        if pos + size > bytes.len() {
            break;
        }
        if kind == "blob" {
            found.insert(
                *spec,
                String::from_utf8_lossy(&bytes[pos..pos + size]).into_owned(),
            );
        }
        pos += size + 1;
    }
    Ok(specs
        .iter()
        .map(|s| s.as_deref().and_then(|s| found.get(s).cloned()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (String, PathBuf, PathBuf) {
        let pid = format!("pgit-{name}-{}", std::process::id());
        drop_repo(&pid);
        let a = std::env::temp_dir().join(format!("{pid}-a"));
        let b = std::env::temp_dir().join(format!("{pid}-b"));
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        (pid, a, b)
    }

    #[test]
    fn backslash_git_paths_still_split() {
        let (prefix, rel) = prefixed_rel(r"d0\src\a ts.md").unwrap();
        assert_eq!(prefix, "d0");
        assert_eq!(rel, "src/a ts.md");
        assert!(prefixed_rel("d0/../x").is_none());
        assert!(prefixed_rel("noslash").is_none());
    }

    #[test]
    fn snapshot_diff_covers_every_folder() {
        let (pid, a, b) = setup("two");
        std::fs::write(a.join("one.md"), "a1").unwrap();
        std::fs::write(b.join("two.md"), "b1").unwrap();
        let folders = vec![
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
        ];
        let before = commit_snapshot(&pid, &folders).unwrap();
        std::fs::write(a.join("one.md"), "a2").unwrap();
        std::fs::write(b.join("new.md"), "n").unwrap();
        let after = commit_snapshot(&pid, &folders).unwrap();
        let mut diffs = diff_snapshots(&pid, &before, &after).unwrap();
        diffs.sort_by(|x, y| x.path.cmp(&y.path));
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0].path, "new.md");
        assert_eq!(diffs[0].folder, folders[1]);
        assert_eq!(diffs[0].before, None);
        assert_eq!(diffs[1].path, "one.md");
        assert_eq!(diffs[1].folder, folders[0]);
        assert_eq!(diffs[1].before.as_deref(), Some("a1"));
        assert_eq!(diffs[1].after.as_deref(), Some("a2"));
        drop_repo(&pid);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn slash_and_verbatim_spellings_share_a_prefix() {
        let (pid, a, b) = setup("slash");
        std::fs::write(a.join("one.md"), "a1").unwrap();
        let orig = a.to_string_lossy().into_owned();
        let alt = crate::paths::folder_key(&orig).replace('/', std::path::MAIN_SEPARATOR_STR);
        let before = commit_snapshot(&pid, &[orig.clone()]).unwrap();
        std::fs::write(a.join("one.md"), "a2").unwrap();
        let after = commit_snapshot(&pid, &[alt]).unwrap();
        let diffs = diff_snapshots(&pid, &before, &after).unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "one.md");
        drop_repo(&pid);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// Contents come back byte for byte, and names with spaces or accents
    /// (which plain `--name-status` C-quotes) still map to their files.
    #[test]
    fn diff_keeps_exact_text_and_odd_names() {
        let (pid, a, b) = setup("exact");
        let folders = vec![a.to_string_lossy().into_owned()];
        std::fs::create_dir_all(a.join("my dir")).unwrap();
        std::fs::write(a.join("my dir/café.md"), "  one\n\n").unwrap();
        let before = commit_snapshot(&pid, &folders).unwrap();
        std::fs::write(a.join("my dir/café.md"), "  two\n\n").unwrap();
        let after = commit_snapshot(&pid, &folders).unwrap();
        let diffs = diff_snapshots(&pid, &before, &after).unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].path, "my dir/café.md");
        assert_eq!(diffs[0].before.as_deref(), Some("  one\n\n"));
        assert_eq!(diffs[0].after.as_deref(), Some("  two\n\n"));
        drop_repo(&pid);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// A tree that did not change is the same commit, and says so.
    #[test]
    fn unchanged_tree_reuses_head() {
        let (pid, a, b) = setup("same");
        let folders = vec![a.to_string_lossy().into_owned()];
        std::fs::write(a.join("one.md"), "a1").unwrap();
        let (none, first) = snapshot(&pid, &folders).unwrap();
        assert_eq!(none, None);
        let (prev, again) = snapshot(&pid, &folders).unwrap();
        assert_eq!(prev.as_deref(), Some(first.as_str()));
        assert_eq!(again, first);
        std::fs::remove_file(a.join("one.md")).unwrap();
        let (prev, gone) = snapshot(&pid, &folders).unwrap();
        assert_eq!(prev.as_deref(), Some(first.as_str()));
        assert_ne!(gone, first);
        let diffs = diff_snapshots(&pid, &first, &gone).unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].after, None);
        drop_repo(&pid);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// Build output the project ignores never reaches a snapshot.
    #[test]
    fn root_gitignore_is_honoured() {
        let (pid, a, b) = setup("ignore");
        let folders = vec![a.to_string_lossy().into_owned()];
        std::fs::write(
            a.join(".gitignore"),
            "# out\nbuild/\n/out\n*.log\n!keep.log\n",
        )
        .unwrap();
        std::fs::write(a.join("src.ts"), "x").unwrap();
        let before = commit_snapshot(&pid, &folders).unwrap();
        for dir in ["build", "out", "src/build"] {
            std::fs::create_dir_all(a.join(dir)).unwrap();
            std::fs::write(a.join(dir).join("bundle.js"), "generated").unwrap();
        }
        std::fs::write(a.join("run.log"), "log").unwrap();
        std::fs::write(a.join("src/out"), "a file named out, not the root dir").unwrap();
        std::fs::write(a.join("src.ts"), "y").unwrap();
        let after = commit_snapshot(&pid, &folders).unwrap();
        let mut paths: Vec<String> = diff_snapshots(&pid, &before, &after)
            .unwrap()
            .into_iter()
            .map(|d| d.path)
            .collect();
        paths.sort();
        assert_eq!(paths, vec!["src.ts", "src/out"]);
        drop_repo(&pid);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// Two threads snapshotting one project used to collide on index.lock.
    #[test]
    fn concurrent_snapshots_all_succeed() {
        let (pid, a, b) = setup("race");
        let folders = vec![a.to_string_lossy().into_owned()];
        std::fs::write(a.join("one.md"), "0").unwrap();
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let (pid, folders, a) = (pid.clone(), folders.clone(), a.clone());
                std::thread::spawn(move || {
                    std::fs::write(a.join(format!("f{i}.md")), format!("{i}")).unwrap();
                    commit_snapshot(&pid, &folders)
                })
            })
            .collect();
        for h in handles {
            assert!(h.join().unwrap().is_ok());
        }
        drop_repo(&pid);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }
}
