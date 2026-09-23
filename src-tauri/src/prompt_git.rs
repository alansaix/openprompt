//! Mini-git per project: one commit is the snapshot of every watched folder
//! at a prompt. Revert reads that commit; the project's own git is untouched.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::proc;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ponytail: text files <512KB; same walk as the baseline scanner.
const MAX_FILE_BYTES: u64 = 512 * 1024;
const SKIP_DIRS: [&str; 3] = ["node_modules", "target", "dist"];

/// Walk text files under `root`. The callback sees one file, then that text
/// is dropped — a snapshot must not hold the whole tree at once.
pub(crate) fn for_each_text_file(
    root: &Path,
    mut f: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(p);
                }
                continue;
            }
            // Not only `is_file()`: OneDrive placeholders on Windows are
            // reparse points, so `is_file()` is false and the tree would
            // snapshot empty.
            if e.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(&p) else {
                continue;
            };
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            f(&rel, &text)?;
        }
    }
    Ok(())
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
    let _ = std::fs::remove_dir_all(repo_dir(project_id));
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    git_once(repo, args).or_else(|_| git_once(repo, args))
}

fn git_once(repo: &Path, args: &[&str]) -> Result<String, String> {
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
        return Err(if msg.is_empty() {
            format!("git {} failed", args.first().copied().unwrap_or(""))
        } else {
            msg
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// User gitconfig (gpgsign, global gitignore, commit-msg hooks, templateDir)
/// must not apply to this throwaway repo. Main-tab git still uses the user's.
fn isolated_config() -> PathBuf {
    let p = base_dir().join("gitconfig");
    let _ = std::fs::create_dir_all(base_dir());
    let _ = std::fs::write(
        &p,
        "[user]\n\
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
         [safe]\n\
         \tdirectory = *\n",
    );
    p
}

fn ensure_repo(repo: &Path) -> Result<(), String> {
    std::fs::create_dir_all(repo).map_err(err)?;
    if !repo.join(".git").is_dir() {
        git(repo, &["init", "-q"])?;
        git(repo, &["config", "core.autocrlf", "false"])?;
        git(repo, &["config", "core.longpaths", "true"])?;
        git(repo, &["config", "commit.gpgsign", "false"])?;
    }
    Ok(())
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

fn folder_for_prefix(repo: &Path, prefix: &str) -> Option<String> {
    load_map(repo)
        .into_iter()
        .find_map(|(folder, v)| (v.as_str() == Some(prefix)).then_some(folder))
}

/// Snapshot every watched folder into the project's mini-git. Returns HEAD.
pub fn commit_snapshot(project_id: &str, folders: &[String]) -> Result<String, String> {
    if project_id.is_empty() {
        return Err("no project for mini-git".into());
    }
    let repo = repo_dir(project_id);
    ensure_repo(&repo)?;
    for folder in folders {
        if !Path::new(folder).is_dir() {
            continue;
        }
        let prefix = prefix_for(&repo, folder)?;
        let dest = repo.join(&prefix);
        write_tree(&dest, Path::new(folder))?;
    }
    git(&repo, &["add", "-A"])?;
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
    git(&repo, &["rev-parse", "HEAD"])
}

/// Start of this prompt's mini-git window.
///
/// VS Code appends the request only after the agent has already written the
/// files, so the commit just taken is the end of the window when its tree
/// differs from its parent. A prompt that changed nothing keeps `committed`.
/// Every other IDE logs the prompt first, and must keep `committed` — using
/// the parent there would claim edits that landed before this prompt.
pub fn window_start(project_id: &str, committed: &str, late: bool) -> String {
    if !late || !committed.chars().all(|c| c.is_ascii_hexdigit()) {
        return committed.to_string();
    }
    let repo = repo_dir(project_id);
    let Ok(parent) = git(&repo, &["rev-parse", "--verify", &format!("{committed}^")]) else {
        return committed.to_string();
    };
    match diff_snapshots(project_id, &parent, committed) {
        Ok(d) if !d.is_empty() => parent,
        _ => committed.to_string(),
    }
}

fn write_tree(dest: &Path, root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(err)?;
    let mut keep = HashSet::new();
    for_each_text_file(root, |rel, content| {
        if rel.is_empty() || rel.split('/').any(|s| s == "..") {
            return Ok(());
        }
        keep.insert(rel.to_string());
        let path = dest.join(rel);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        std::fs::write(&path, content).map_err(err)?;
        Ok(())
    })?;
    prune(dest, dest, &keep);
    Ok(())
}

/// Drop files that disappeared since the last snapshot. Ignore lock errors
/// (Windows Defender / OneDrive); the next snapshot will retry.
fn prune(root: &Path, dir: &Path, keep: &HashSet<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(rel) = p.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            prune(root, &p, keep);
            let _ = std::fs::remove_dir(&p);
        } else if !keep.contains(&rel) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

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
    let repo = repo_dir(project_id);
    if before == after {
        return Ok(vec![]);
    }
    let out = git(
        &repo,
        &["diff", "--name-status", "--no-renames", before, after],
    )?;
    let mut rows = vec![];
    for line in out.lines() {
        let mut parts = line.splitn(2, '\t');
        let Some(status) = parts.next() else { continue };
        let Some(git_path) = parts.next() else {
            continue;
        };
        let git_path = git_path.replace('\\', "/");
        let Some((prefix, rel)) = git_path.split_once('/') else {
            continue;
        };
        if rel.contains("..") {
            continue;
        }
        let Some(folder) = folder_for_prefix(&repo, prefix) else {
            continue;
        };
        let blob = |sha: &str| git(&repo, &["show", &format!("{sha}:{git_path}")]).ok();
        let (before_text, after_text) = match status.chars().next().unwrap_or('M') {
            'A' => (None, blob(after)),
            'D' => (blob(before), None),
            _ => (blob(before), blob(after)),
        };
        if before_text.as_deref() == after_text.as_deref() {
            continue;
        }
        rows.push(SnapshotDiff {
            folder,
            path: rel.to_string(),
            before: before_text,
            after: after_text,
        });
    }
    Ok(rows)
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
}
