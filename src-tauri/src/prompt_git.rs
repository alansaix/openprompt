//! Mini-git per project: one commit is the snapshot of every watched folder
//! at a prompt. Revert reads that commit; the project's own git is untouched.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::proc;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ponytail: text files <512KB; same walk as the baseline scanner.
const MAX_FILE_BYTES: u64 = 512 * 1024;
const SKIP_DIRS: [&str; 3] = ["node_modules", "target", "dist"];

/// Walk `root` → (relative path, content). Skips hidden, SKIP_DIRS, binary, oversized.
pub(crate) fn list_text_files(root: &Path) -> Vec<(String, String)> {
    let mut out = vec![];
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
            } else if ft.is_file() {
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
                out.push((rel, text));
            }
        }
    }
    out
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
    let mut cmd = proc::command("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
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

fn ensure_repo(repo: &Path) -> Result<(), String> {
    std::fs::create_dir_all(repo).map_err(err)?;
    if !repo.join(".git").is_dir() {
        git(repo, &["init", "-q"])?;
        git(repo, &["config", "core.autocrlf", "false"])?;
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
    let mut map = load_map(repo);
    if let Some(p) = map.get(folder).and_then(|v| v.as_str()) {
        return Ok(p.to_string());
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
        let _ = std::fs::remove_dir_all(&dest);
        for (rel, content) in list_text_files(Path::new(folder)) {
            if rel.contains("..") {
                continue;
            }
            let path = dest.join(&rel);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(err)?;
            }
            std::fs::write(&path, content).map_err(err)?;
        }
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
}
