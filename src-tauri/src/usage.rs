//! The Usage tab: how each AI tool was used to build a project, per branch.
//!
//! Three sources meet here. Tokens come from `prompt_usage`, which the
//! transcript watcher fills from each tool's own usage lines
//! (`capture/tokens.rs`). Code comes from the prompt-attributed `changes`
//! rows (`track.rs`), counted into lines added/removed once and cached on the
//! row. Git says which branch a prompt was typed on (stamped at capture), and
//! which commit later carried its files - the first commit after the prompt,
//! on that branch, that touched one of them.
//!
//! The report is every prompt of the project as a compact row, so the page can
//! slice by time range, tool and branch without asking again.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

/// Tokens a turn billed, split the way the providers bill them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Input not served from the prompt cache.
    pub input: u64,
    /// Output, reasoning included.
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Model calls the turn made.
    pub requests: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0 && self.requests == 0
    }

    pub fn add(&mut self, o: &Tokens) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.requests += o.requests;
    }

    /// Field by field, floored at zero: what `self` has on top of `o`.
    pub fn minus(&self, o: &Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(o.input),
            output: self.output.saturating_sub(o.output),
            cache_read: self.cache_read.saturating_sub(o.cache_read),
            cache_write: self.cache_write.saturating_sub(o.cache_write),
            requests: self.requests.saturating_sub(o.requests),
        }
    }

    pub fn max(&self, o: &Tokens) -> Tokens {
        Tokens {
            input: self.input.max(o.input),
            output: self.output.max(o.output),
            cache_read: self.cache_read.max(o.cache_read),
            cache_write: self.cache_write.max(o.cache_write),
            requests: self.requests.max(o.requests),
        }
    }
}

/// Lines added and removed between two versions of a file (`None` = absent).
///
/// The shared head and tail are cut off first; inside the changed middle a
/// line present on both sides counts as kept wherever it moved to. That is a
/// shade under what a full diff reports for reordered code, which suits a
/// usage figure better than a slow exact diff of every file ever touched.
pub fn line_counts(before: Option<&str>, after: Option<&str>) -> (u64, u64) {
    let a: Vec<&str> = before.map(|s| s.lines().collect()).unwrap_or_default();
    let b: Vec<&str> = after.map(|s| s.lines().collect()).unwrap_or_default();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a, b) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut pool: HashMap<&str, usize> = HashMap::new();
    for l in a {
        *pool.entry(l).or_default() += 1;
    }
    let mut added = 0u64;
    for l in b {
        match pool.get_mut(l) {
            Some(n) if *n > 0 => *n -= 1,
            _ => added += 1,
        }
    }
    let kept = b.len() as u64 - added;
    (added, a.len() as u64 - kept)
}

/// Count the lines of every change row of the project not counted yet.
/// One file's text in memory at a time; only the counts are collected.
fn fill_line_counts(conn: &Connection, project_id: &str) {
    let counted: Vec<(i64, u64, u64)> = conn
        .prepare(
            "SELECT c.id, c.before, c.after FROM changes c
             JOIN prompts p ON p.id = c.prompt_id
             WHERE p.project_id = ?1 AND c.added IS NULL",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| {
                let (added, removed) = line_counts(
                    r.get::<_, Option<String>>(1)?.as_deref(),
                    r.get::<_, Option<String>>(2)?.as_deref(),
                );
                Ok((r.get::<_, i64>(0)?, added, removed))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    if counted.is_empty() || conn.execute_batch("BEGIN").is_err() {
        return;
    }
    for (id, added, removed) in counted {
        let _ = conn.execute(
            "UPDATE changes SET added = ?1, removed = ?2 WHERE id = ?3",
            params![added as i64, removed as i64, id],
        );
    }
    let _ = conn.execute_batch("COMMIT");
}

/// Commits read per folder. A long-lived project reports its newest ones.
const LOG_LIMIT: usize = 3000;
/// Commits listed under one branch.
const BRANCH_COMMITS: usize = 60;
/// Commit timestamps are whole seconds; a prompt is milliseconds.
const SECOND_MS: i64 = 1000;

struct PromptRow {
    id: i64,
    source: String,
    at: i64,
    text: String,
    branch: Option<String>,
    folder: Option<String>,
    head: Option<String>,
    model: Option<String>,
    tokens: Tokens,
    /// A usage row exists: the tool reports tokens for this prompt.
    tallied: bool,
}

struct FileRow {
    folder: Option<String>,
    path: String,
    added: i64,
    removed: i64,
    reverted: bool,
}

/// One folder's commits, indexed for linking prompts to them.
struct Repo {
    refs: crate::git::Refs,
    commits: Vec<crate::git::LinkCommit>,
    by_hash: HashMap<String, usize>,
    /// Commit indices per file, oldest first.
    by_file: HashMap<String, Vec<usize>>,
    reach: HashMap<String, HashSet<usize>>,
}

impl Repo {
    fn new(refs: crate::git::Refs, commits: Vec<crate::git::LinkCommit>) -> Repo {
        let by_hash = commits
            .iter()
            .enumerate()
            .map(|(i, c)| (c.hash.clone(), i))
            .collect();
        let mut by_file: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, c) in commits.iter().enumerate() {
            for f in &c.files {
                by_file.entry(f.clone()).or_default().push(i);
            }
        }
        for v in by_file.values_mut() {
            v.sort_by_key(|&i| (commits[i].at_ms, std::cmp::Reverse(i)));
        }
        Repo {
            refs,
            commits,
            by_hash,
            by_file,
            reach: HashMap::new(),
        }
    }

    /// The tip a branch name resolves to: the local branch, else a remote one.
    fn tip(&self, branch: &str) -> Option<&str> {
        let tips = &self.refs.tips;
        tips.iter()
            .find(|t| !t.remote && t.name == branch)
            .or_else(|| {
                tips.iter().find(|t| {
                    t.remote
                        && t.name
                            .split_once('/')
                            .is_some_and(|(_, rest)| rest == branch)
                })
            })
            .map(|t| t.hash.as_str())
    }

    /// Commits of the window reachable from `branch` (memoized).
    fn reach(&mut self, branch: &str) -> Option<&HashSet<usize>> {
        if !self.reach.contains_key(branch) {
            // A tip older than the window reaches nothing we read.
            let start = *self.by_hash.get(self.tip(branch)?)?;
            let mut seen = HashSet::new();
            let mut stack = vec![start];
            while let Some(i) = stack.pop() {
                if !seen.insert(i) {
                    continue;
                }
                for p in &self.commits[i].parents {
                    if let Some(&j) = self.by_hash.get(p) {
                        stack.push(j);
                    }
                }
            }
            self.reach.insert(branch.to_string(), seen);
        }
        self.reach.get(branch)
    }

    /// The first commit at or after `at` that touched one of `files`, among
    /// `only` when given.
    fn first_commit(
        &self,
        at: i64,
        files: &[&str],
        only: Option<&HashSet<usize>>,
    ) -> Option<usize> {
        files
            .iter()
            .filter_map(|f| {
                self.by_file.get(*f)?.iter().copied().find(|&i| {
                    self.commits[i].at_ms + SECOND_MS > at && only.is_none_or(|s| s.contains(&i))
                })
            })
            .min_by_key(|&i| self.commits[i].at_ms)
    }
}

/// Read one folder's git state for the report, commits back to `since_ms`.
fn read_repo(folder: &str, since_ms: Option<i64>) -> Option<Repo> {
    let refs = crate::git::refs(folder)?;
    let commits = since_ms
        .map(|s| crate::git::commits_since(folder, s, LOG_LIMIT))
        .unwrap_or_default();
    Some(Repo::new(refs, commits))
}

/// Keys the same folder the same way however a transcript spelled it.
fn key(folder: &str) -> String {
    crate::paths::folder_key(folder)
}

/// Index of the project folder that is `path` or contains it.
///
/// A prompt typed in `repo/docs` belongs to `repo`, not to a new folder. The
/// longest match wins, so `repo/pkg` is not claimed by `repo`.
fn project_folder(path: &str, folders: &[String]) -> Option<usize> {
    let path = key(path);
    let mut best: Option<(usize, usize)> = None;
    for (i, folder) in folders.iter().enumerate() {
        let folder = key(folder);
        let inside = path == folder || path.starts_with(&format!("{folder}/"));
        if inside && best.is_none_or(|(n, _)| folder.len() > n) {
            best = Some((folder.len(), i));
        }
    }
    best.map(|(_, i)| i)
}

/// When usage last started over (epoch ms; 0 = never): Settings → App →
/// Reset usage on this device, or a reset of the whole account on
/// openprompt.tech that the usage sync brought back. Only prompts captured
/// from then on count - in the Usage tab and in what syncs. The prompts
/// themselves stay: capture history, diffs and revert are not usage.
pub fn counted_from() -> i64 {
    crate::store::read_store()["settings"]["usageResetAt"]
        .as_i64()
        .unwrap_or(0)
}

/// Count usage from `at` (epoch ms) on. Never moves back: a later reset wins.
pub fn count_from(at: i64) -> Result<(), String> {
    crate::store::update(|s| {
        let had = s["settings"]["usageResetAt"].as_i64().unwrap_or(0);
        s["settings"]["usageResetAt"] = json!(had.max(at));
        Ok(())
    })
}

/// Everything the Usage tab shows for one project, since usage last started over.
pub fn report(conn: &Connection, project_id: &str) -> Value {
    report_since(conn, project_id, counted_from())
}

/// [`report`], counting only prompts captured at or after `from_ms` (epoch ms).
pub fn report_since(conn: &Connection, project_id: &str, from_ms: i64) -> Value {
    fill_line_counts(conn, project_id);

    let prompts: Vec<PromptRow> = conn
        .prepare(
            "SELECT p.id, p.source, p.at, substr(p.text, 1, 240), p.branch, p.folder,
                    p.commit_sha, u.model, COALESCE(u.input, 0), COALESCE(u.output, 0),
                    COALESCE(u.cache_read, 0), COALESCE(u.cache_write, 0),
                    COALESCE(u.requests, 0), u.prompt_id IS NOT NULL
             FROM prompts p LEFT JOIN prompt_usage u ON u.prompt_id = p.id
             WHERE p.project_id = ?1 AND p.at >= ?2 ORDER BY p.at, p.id",
        )
        .and_then(|mut st| {
            let rows = st.query_map(rusqlite::params![project_id, from_ms], |r| {
                let n = |i: usize| r.get::<_, i64>(i).map(|v| v.max(0) as u64);
                Ok(PromptRow {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    at: r.get(2)?,
                    text: r.get(3)?,
                    branch: r.get(4)?,
                    folder: r.get(5)?,
                    head: r.get(6)?,
                    model: r.get(7)?,
                    tokens: Tokens {
                        input: n(8)?,
                        output: n(9)?,
                        cache_read: n(10)?,
                        cache_write: n(11)?,
                        requests: n(12)?,
                    },
                    tallied: r.get::<_, i64>(13)? != 0,
                })
            })?;
            rows.collect()
        })
        .unwrap_or_default();

    let mut files: HashMap<i64, Vec<FileRow>> = HashMap::new();
    if let Ok(mut st) = conn.prepare(
        "SELECT c.prompt_id, c.folder, c.path, COALESCE(c.added, 0), COALESCE(c.removed, 0),
                c.reverted
         FROM changes c JOIN prompts p ON p.id = c.prompt_id
         WHERE p.project_id = ?1 AND p.at >= ?2 ORDER BY c.id",
    ) {
        if let Ok(rows) = st.query_map(rusqlite::params![project_id, from_ms], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                FileRow {
                    folder: r.get(1)?,
                    path: r.get::<_, String>(2)?.replace('\\', "/"),
                    added: r.get(3)?,
                    removed: r.get(4)?,
                    reverted: r.get::<_, i64>(5)? != 0,
                },
            ))
        }) {
            for (id, f) in rows.flatten() {
                files.entry(id).or_default().push(f);
            }
        }
    }

    // Folder table: the project's own folders first, then any a prompt names.
    let mut folders: Vec<String> =
        crate::store::project_folders(&crate::store::read_store(), project_id);
    let mut folder_ix: HashMap<String, usize> = folders
        .iter()
        .enumerate()
        .map(|(i, f)| (key(f), i))
        .collect();
    let connected = folders.len();
    let mut folder_of = |f: &str, folders: &mut Vec<String>| -> usize {
        // A nested path stays on the project repo that contains it.
        if let Some(i) = project_folder(f, &folders[..connected]) {
            return i;
        }
        *folder_ix.entry(key(f)).or_insert_with(|| {
            folders.push(f.to_string());
            folders.len() - 1
        })
    };

    // Git reaches back to a day before the oldest prompt that changed a file there.
    let mut since: HashMap<usize, i64> = HashMap::new();
    for p in &prompts {
        for f in files.get(&p.id).into_iter().flatten() {
            if let Some(ix) = f.folder.as_deref().map(|f| folder_of(f, &mut folders)) {
                let s = since.entry(ix).or_insert(p.at);
                *s = (*s).min(p.at);
            }
        }
    }
    // Every connected folder at once: each costs a handful of git runs.
    let mut repos: Vec<Option<Repo>> = std::thread::scope(|s| {
        let jobs: Vec<_> = folders[..connected]
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let from = since.get(&i).map(|at| at - 86_400_000);
                s.spawn(move || read_repo(f, from))
            })
            .collect();
        jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
    });

    let mut paths: Vec<String> = vec![];
    let mut path_ix: HashMap<String, usize> = HashMap::new();
    let mut linked: HashSet<(usize, usize)> = HashSet::new();
    let mut rows = Vec::with_capacity(prompts.len());
    for p in &prompts {
        let own_ix = p.folder.as_deref().map(|f| folder_of(f, &mut folders));
        let mine = files.get(&p.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut by_folder: HashMap<usize, Vec<&str>> = HashMap::new();
        let mut out_files = vec![];
        for f in mine {
            let fx = f.folder.as_deref().map(|d| folder_of(d, &mut folders));
            let px = *path_ix.entry(f.path.clone()).or_insert_with(|| {
                paths.push(f.path.clone());
                paths.len() - 1
            });
            out_files.push(json!([px, fx, f.added, f.removed, f.reverted as u8]));
            if let (Some(fx), false) = (fx, f.reverted) {
                by_folder.entry(fx).or_default().push(f.path.as_str());
            }
        }
        // The commit that carried this prompt's work: on the branch it was typed
        // on when that is the repo it ran in, else on any branch.
        let mut commit: Option<(usize, usize)> = None;
        for (fx, list) in &by_folder {
            let Some(repo) = repos.get_mut(*fx).and_then(Option::as_mut) else {
                continue;
            };
            let on_branch = own_ix == Some(*fx);
            let branch = p.branch.as_deref().filter(|_| on_branch);
            if let Some(b) = branch {
                repo.reach(b);
            }
            let only = branch.and_then(|b| repo.reach.get(b));
            if let Some(i) = repo.first_commit(p.at, list, only) {
                let at = repo.commits[i].at_ms;
                if commit.is_none_or(|(cf, ci)| {
                    repos[cf].as_ref().is_none_or(|r| r.commits[ci].at_ms > at)
                }) {
                    commit = Some((*fx, i));
                }
            }
        }
        if let Some(c) = commit {
            linked.insert(c);
        }
        let folder = own_ix;
        rows.push(json!({
            "id": p.id.to_string(),
            "source": p.source,
            "at": p.at,
            "text": p.text,
            "branch": p.branch,
            "folder": folder,
            "head": p.head,
            "model": p.model,
            "input": p.tokens.input,
            "output": p.tokens.output,
            "cacheRead": p.tokens.cache_read,
            "cacheWrite": p.tokens.cache_write,
            "requests": p.tokens.requests,
            "tallied": p.tallied,
            "files": out_files,
            "commit": commit.and_then(|(fx, i)| repos[fx].as_ref().map(|r| r.commits[i].hash.clone())),
        }));
    }

    // Per repo: each local branch, its own commits (not on the default branch)
    // and whether it is merged.
    let mut commits: serde_json::Map<String, Value> = serde_json::Map::new();
    let mut listed: HashSet<(usize, usize)> = HashSet::new();
    let mut repo_rows = vec![];
    // one slot per connected folder, in folder order
    for (fx, slot) in repos.iter_mut().enumerate() {
        let Some(repo) = slot.as_mut() else {
            repo_rows.push(json!({ "folder": fx, "isRepo": false, "branches": [] }));
            continue;
        };
        let default = repo.refs.default.clone();
        let base: HashSet<usize> = default
            .as_deref()
            .and_then(|d| repo.reach(d).cloned())
            .unwrap_or_default();
        let locals: Vec<(String, i64)> = repo
            .refs
            .tips
            .iter()
            .filter(|t| !t.remote)
            .map(|t| (t.name.clone(), t.at_ms))
            .collect();
        let mut branches = vec![];
        for (name, at) in locals {
            let is_default = default.as_deref() == Some(name.as_str());
            let mut own: Vec<usize> = repo
                .reach(&name)
                .map(|r| {
                    r.iter()
                        .copied()
                        .filter(|i| is_default || !base.contains(i))
                        .collect()
                })
                .unwrap_or_default();
            own.sort_by_key(|&i| std::cmp::Reverse(repo.commits[i].at_ms));
            let count = own.len();
            own.truncate(BRANCH_COMMITS);
            for &i in &own {
                listed.insert((fx, i));
            }
            branches.push(json!({
                "name": name,
                "at": at,
                "current": repo.refs.current.as_deref() == Some(name.as_str()),
                "default": is_default,
                "merged": !is_default && repo.refs.merged.contains(&name),
                "commits": count,
                "recent": own.iter().map(|&i| repo.commits[i].hash.clone()).collect::<Vec<_>>(),
            }));
        }
        repo_rows.push(json!({
            "folder": fx,
            "isRepo": true,
            "current": repo.refs.current,
            "default": default,
            "branches": branches,
        }));
    }
    for (fx, i) in linked.iter().chain(listed.iter()) {
        let Some(c) = repos[*fx].as_ref().map(|r| &r.commits[*i]) else {
            continue;
        };
        commits.entry(c.hash.clone()).or_insert_with(|| {
            json!({
                "short": c.short,
                "subject": c.subject,
                "at": c.at_ms,
                "folder": fx,
                "files": c.files.len(),
            })
        });
    }

    json!({
        "generatedAt": crate::store::now_ms(),
        // when usage last started over, for the tab to say so
        "countedFrom": (from_ms > 0).then_some(from_ms),
        "folders": folders,
        "paths": paths,
        "prompts": rows,
        "repos": repo_rows,
        "commits": commits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nested_path_stays_on_the_project_repo() {
        let folders = vec!["C:/work/frontend".to_string(), "C:/work/ota".to_string()];
        assert_eq!(project_folder("C:/work/ota", &folders), Some(1));
        assert_eq!(
            project_folder("C:\\work\\ota\\docs\\cloud-ota", &folders),
            Some(1)
        );
        assert_eq!(project_folder("C:/work/ota-other", &folders), None);
        assert_eq!(project_folder("C:/work/frontend/src", &folders), Some(0));
    }

    /// After a reset, prompts from before it stay in the database but no
    /// longer count - in the Usage tab or in what syncs.
    #[test]
    fn prompts_before_a_reset_do_not_count() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        for at in [100, 200, 300] {
            crate::db::insert(
                &conn,
                "p",
                &format!("prompt {at}"),
                "claude",
                at,
                None,
                None,
            )
            .unwrap();
        }
        let counted = |since| -> Vec<i64> {
            report_since(&conn, "p", since)["prompts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["at"].as_i64().unwrap())
                .collect()
        };
        assert_eq!(counted(0), [100, 200, 300]);
        assert_eq!(counted(200), [200, 300], "from the reset on, inclusive");
        assert_eq!(report_since(&conn, "p", 200)["countedFrom"], 200);
        assert_eq!(report_since(&conn, "p", 0)["countedFrom"], Value::Null);
        let kept: i64 = conn
            .query_row("SELECT COUNT(*) FROM prompts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 3, "the prompts themselves stay");
    }

    #[test]
    fn line_counts_follow_the_edit_not_the_file_size() {
        // created and deleted files count every line
        assert_eq!(line_counts(None, Some("a\nb\nc\n")), (3, 0));
        assert_eq!(line_counts(Some("a\nb\n"), None), (0, 2));
        assert_eq!(line_counts(None, None), (0, 0));
        // one line changed in the middle of a long file
        let before = (0..200).map(|i| format!("line {i}\n")).collect::<String>();
        let after = before.replace("line 100\n", "line one hundred\n");
        assert_eq!(line_counts(Some(&before), Some(&after)), (1, 1));
        // an insertion and nothing else
        let grown = before.replace("line 50\n", "line 50\nnew\nnewer\n");
        assert_eq!(line_counts(Some(&before), Some(&grown)), (2, 0));
        // a moved block is not an edit
        assert_eq!(
            line_counts(Some("a\nb\nc\nd\n"), Some("a\nc\nb\nd\n")),
            (0, 0)
        );
        // line endings are not an edit either
        assert_eq!(line_counts(Some("a\r\nb\r\n"), Some("a\nb\n")), (0, 0));
        // repeated lines are matched one for one
        assert_eq!(line_counts(Some("x\nx\n"), Some("x\nx\nx\n")), (1, 0));
    }

    #[test]
    fn tokens_arithmetic_floors_at_zero() {
        let a = Tokens {
            input: 5,
            output: 10,
            cache_read: 0,
            cache_write: 3,
            requests: 1,
        };
        let b = Tokens {
            input: 7,
            output: 4,
            cache_read: 1,
            cache_write: 3,
            requests: 1,
        };
        assert_eq!(
            a.minus(&b),
            Tokens {
                output: 6,
                ..Default::default()
            }
        );
        assert_eq!(a.max(&b).total(), 7 + 10 + 1 + 3);
        assert!(Tokens::default().is_empty());
        let mut c = a.clone();
        c.add(&b);
        assert_eq!((c.total(), c.requests), (33, 2));
    }

    fn commit(hash: &str, at_s: i64, parents: &[&str], files: &[&str]) -> crate::git::LinkCommit {
        crate::git::LinkCommit {
            hash: hash.into(),
            short: hash.into(),
            at_ms: at_s * 1000,
            parents: parents.iter().map(|p| p.to_string()).collect(),
            subject: format!("commit {hash}"),
            files: files.iter().map(|f| f.to_string()).collect(),
        }
    }

    fn tip(name: &str, hash: &str, remote: bool) -> crate::git::Tip {
        crate::git::Tip {
            name: name.into(),
            hash: hash.into(),
            at_ms: 0,
            remote,
        }
    }

    /// main: m1 ← m2 (a.ts)   feature: m1 ← f1 (a.ts) ← f2 (b.ts)
    fn repo() -> Repo {
        Repo::new(
            crate::git::Refs {
                current: Some("feature".into()),
                default: Some("main".into()),
                tips: vec![
                    tip("main", "m2", false),
                    tip("feature", "f2", false),
                    tip("origin/gone", "f2", true),
                ],
                merged: vec![],
            },
            vec![
                commit("f2", 40, &["f1"], &["b.ts"]),
                commit("m2", 30, &["m1"], &["a.ts"]),
                commit("f1", 20, &["m1"], &["a.ts"]),
                commit("m1", 10, &[], &["a.ts", "b.ts"]),
            ],
        )
    }

    #[test]
    fn a_prompt_links_to_the_first_commit_after_it_on_its_branch() {
        let mut r = repo();
        let feature = r.reach("feature").cloned().unwrap();
        let main = r.reach("main").cloned().unwrap();
        let at = |i: Option<usize>| i.map(|i| r.commits[i].hash.as_str());
        // typed at 15s on feature, touching a.ts: f1, not main's later m2
        assert_eq!(
            at(r.first_commit(15_000, &["a.ts"], Some(&feature))),
            Some("f1")
        );
        // the same prompt on main is carried by m2
        assert_eq!(
            at(r.first_commit(15_000, &["a.ts"], Some(&main))),
            Some("m2")
        );
        // any branch: the earliest of them
        assert_eq!(at(r.first_commit(15_000, &["a.ts"], None)), Some("f1"));
        // the earliest across the prompt's files
        assert_eq!(
            at(r.first_commit(25_000, &["a.ts", "b.ts"], Some(&feature))),
            Some("f2")
        );
        // not committed yet
        assert_eq!(r.first_commit(50_000, &["a.ts"], None), None);
        // a commit in the same second as the prompt still counts
        assert_eq!(
            at(r.first_commit(20_400, &["a.ts"], Some(&feature))),
            Some("f1")
        );
        // a branch deleted locally resolves through its remote copy
        assert!(r.reach("gone").is_some_and(|s| s.contains(&0)));
        assert!(r.reach("nope").is_none());
    }
}
