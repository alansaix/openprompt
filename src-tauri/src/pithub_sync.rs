//! Send a project to the user's Pithub account when it is pushed: its
//! batches and their pit commits, its newest prompts with the files they changed and the tokens
//! they used, and - per prompt - the whole prompt and the lines that changed.
//! Its repositories go by name and remote only, so a prompt's files have a
//! place and another device can clone them. Nothing of git's history goes: no
//! commit and no branch. Code is pushed with git, to its own remote.
//!
//! This is the only way anything leaves the device for Pithub: `pit push`
//! (`pit.rs`) is [`sync`] of that project, while the app is connected to
//! Pithub (`pithub.rs`), which the user does in Settings → App. Nothing runs
//! in the background or on a timer, so the website shows a project as it was
//! when it was last pushed.
//!
//! The other way, a device reads what the account's other devices sent: which
//! projects they hold ([`registry`], for `identity.rs`), and - when the user
//! asks for one ([`restore`]) - its repositories, cloned from GitHub, and its
//! prompts, copied into this device's history.
//!
//! Pithub keeps the snapshot in parts, one row each in its Amplify data API
//! (`SyncPart`: account, key, hash, body). The shapes are written down in
//! `docs/api-contract.md`; keep the two in step. Each part is hashed and only the
//! changed ones are written, so a push after a few prompts is a few requests.
//! A part of the pushed project gone from here - a deleted prompt - is deleted
//! there. A project deleted here stays on Pithub, as a deleted clone leaves
//! its remote; one deleted on the website stays here, and the next push sends
//! it whole again ([`forget`]).
//!
//! A project is the account's that pushed it first, as a repository is its
//! owner's on GitHub: Pithub writes parts only through `pushParts`, which
//! takes a push from that account or from a member of its team for the
//! project, and refuses any other ([`push_parts`]). So connecting another
//! account here does not copy this device's projects into it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::paths::{app_data_dir, log_line, path_key};
use crate::pithub::Session;
use crate::store::{now_ms, read_store};

/// What marks a prompt copied here from another device (`prompts.dedupe_id`):
/// it is that device's to sync, and its files' text is not on this one.
pub const IMPORTED: &str = "pithub:";

/// A project syncs its newest prompts; Pithub is told how many it has in all.
const PROMPTS_PER_PROJECT: usize = 300;
/// Characters of a prompt in the lists. The whole prompt is in its detail.
const SUMMARY_CHARS: usize = 600;
const TEXT_CHARS: usize = 20_000;
/// Files listed under one repository of a prompt.
const FILES_PER_CHANGE: usize = 200;
/// A part is one DynamoDB item, and an item holds 400 KB.
const DETAIL_BYTES: usize = 300_000;
/// What one file of a detail costs beside its id, path and lines: its keys
/// and punctuation.
const ENTRY_BYTES: usize = 40;
/// Unchanged lines shown around a change.
const CONTEXT: usize = 3;
/// Lines × lines the diff matches in the changed middle of a file (4 MB of table).
const DIFF_CELLS: usize = 1_000_000;

fn state_path() -> PathBuf {
    app_data_dir().join("pithub-sync.json")
}

/// What Pithub has from this device, so the next sync sends only what changed.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct State {
    /// The account the parts were sent to; another account starts over.
    sub: String,
    /// Part key → hash of the part Pithub has.
    parts: BTreeMap<String, String>,
    /// Project (its id on this device) → when it was last pushed.
    pushed: BTreeMap<String, u64>,
    last_sync_at: u64,
    last_error: Option<String>,
}

fn load_state() -> State {
    std::fs::read_to_string(state_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_state(st: &State) {
    if let Ok(body) = serde_json::to_string(st) {
        let p = state_path();
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }
}

/// This install's random id: two machines on one account never overwrite each other.
pub fn device_id() -> String {
    let path = app_data_dir().join("device-id");
    if let Ok(s) = std::fs::read_to_string(&path) {
        let s = s.trim();
        if s.len() >= 16 && s.chars().all(|c| c.is_ascii_hexdigit()) {
            return s.to_string();
        }
    }
    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        // no OS randomness is no reason to stop syncing; the clock is unique enough
        bytes[..8].copy_from_slice(&now_ms().to_le_bytes());
    }
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = std::fs::write(path, &id);
    id
}

/// One sync at a time: two pushes must not interleave their writes.
static RUNNING: Mutex<()> = Mutex::new(());

/// Whether a push reaches Pithub: only while the app is connected to it.
pub fn connected() -> bool {
    crate::pithub::status()["connected"] == true
}

/// What Settings shows.
pub fn status() -> Value {
    let st = load_state();
    let mut v = crate::pithub::status();
    // the last push is the connected account's only: another's is not this one's to show
    let mine = crate::pithub::connected_sub().as_deref() == Some(st.sub.as_str());
    v["lastSyncAt"] = json!((mine && st.last_sync_at > 0).then_some(st.last_sync_at));
    v["lastError"] = json!(st.last_error.filter(|_| mine));
    v["parts"] = json!(if mine { st.parts.len() } else { 0 });
    v["syncing"] = json!(RUNNING.try_lock().is_err());
    v
}

/// When the project was last pushed to Pithub from this device, if ever.
pub fn pushed_at(project: &str) -> Option<i64> {
    load_state().pushed.get(project).map(|&at| at as i64)
}

/// Send one project to Pithub: build its snapshot and write the parts that
/// differ from what Pithub has. Nothing leaves this device any other way, so
/// the website shows a project as it was when it was last pushed. Returns how
/// many parts it wrote or deleted.
pub fn sync(project: &str) -> Result<usize, String> {
    let _one = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    let session = crate::pithub::session()?;
    let mut st = load_state();
    if st.sub != session.sub {
        st = State {
            sub: session.sub.clone(),
            ..State::default()
        };
    }
    let result = run(&mut st, &session, project);
    if result.is_ok() {
        st.last_sync_at = now_ms();
        st.pushed.insert(project.to_string(), now_ms());
    }
    st.last_error = result.as_ref().err().cloned();
    // what went is kept even if a later part failed
    save_state(&st);
    result
}

fn run(st: &mut State, session: &Session, project: &str) -> Result<usize, String> {
    // a folder that became a repository since, or a project from before uids
    crate::identity::ensure_all();
    let conn = crate::db::open()?;
    let store = read_store();
    let device = device_id();
    let uid = uid_of(&store, project);
    if !st.parts.is_empty() {
        // what the website deleted since is sent again
        let held = |prefix: &str| -> Result<HashSet<String>, String> {
            Ok(list(session, prefix)?.into_iter().map(|h| h.key).collect())
        };
        let (projects, repos) = (held(&format!("project:{uid}:"))?, held("repo:")?);
        forget(&mut st.parts, &uid, &device, &projects, &repos);
    }
    let places = Places::of(&store);
    let parts = build(&conn, &store, &places, &device, project);
    let team = team_of(&store, project);
    let sent = push(st, session, &conn, parts, &device, &uid, team.as_deref())?;
    if sent > 0 {
        log_line(&format!("pithub sync: {sent} parts sent"));
    }
    Ok(sent)
}

/// Drop from `sent` - the parts counted as on Pithub - what the website has
/// deleted, so the push that follows sends it again. A project deleted there
/// loses this device's project part (`projects`: the ones Pithub holds for
/// `uid`), and everything of it is forgotten; a repository part of this
/// device that is not among `repos` is forgotten on its own.
fn forget(
    sent: &mut BTreeMap<String, String>,
    uid: &str,
    device: &str,
    projects: &HashSet<String>,
    repos: &HashSet<String>,
) {
    let own = format!("project:{uid}:{device}");
    let whole = sent.contains_key(&own) && !projects.contains(&own);
    let prompts = format!("prompt:{uid}:");
    let of_project = [
        format!("project:{uid}:"),
        prompts.clone(),
        format!("pit-batch:{uid}:"),
        format!("pit-commit:{uid}:"),
    ];
    // `prompt:<uid>:<at>:<id>` has its lines in `detail:<id>`
    let details: HashSet<String> = sent
        .keys()
        .filter_map(|k| k.strip_prefix(prompts.as_str())?.split_once(':'))
        .map(|(_, id)| format!("detail:{id}"))
        .collect();
    let mine = format!(":{device}");
    sent.retain(|key, _| {
        if whole
            && (of_project.iter().any(|p| key.starts_with(p.as_str())) || details.contains(key))
        {
            return false;
        }
        !(key.starts_with("repo:") && key.ends_with(mine.as_str()) && !repos.contains(key))
    });
}

// -- the snapshot ---------------------------------------------------------------

/// Where each folder on the repository list stands.
struct Places {
    /// The list, in its order: folder and repository id.
    repos: Vec<(String, String)>,
    /// Repository id by `path_key`, so a folder spelled another way matches.
    ids: HashMap<String, String>,
}

impl Places {
    /// A project's folder goes by the id the project gave it; a repository in
    /// no project by its git id, and not at all before its first commit.
    fn of(store: &Value) -> Places {
        let mut owned: HashMap<String, String> = HashMap::new();
        for p in store["projects"].as_array().into_iter().flatten() {
            let Some(id) = p["id"].as_str() else { continue };
            for f in crate::store::project_folders(store, id) {
                if let Some(repo) = crate::identity::repo_id(store, id, &f) {
                    owned.insert(path_key(&f), repo);
                }
            }
        }
        let mut places = Places {
            repos: vec![],
            ids: HashMap::new(),
        };
        for folder in crate::store::repo_list(store) {
            let key = path_key(&folder);
            let Some(id) = owned
                .remove(&key)
                .or_else(|| crate::identity::git_repo_id(&folder))
            else {
                continue;
            };
            places.ids.insert(key, id.clone());
            places.repos.push((folder, id));
        }
        places
    }
}

/// Prompts captured on this device, in SQL: not one copied from another ([`IMPORTED`]).
pub(crate) const OWN: &str = "(dedupe_id IS NULL OR dedupe_id NOT LIKE 'pithub:%')";

/// A part to have on Pithub.
struct Part {
    key: String,
    /// What marks the part changed.
    hash: String,
    body: Body,
}

enum Body {
    Ready(String),
    /// A prompt's whole text and patches, built only when the part is sent:
    /// it reads every file the prompt changed.
    Detail(PromptRow),
}

fn ready(key: String, body: &Value) -> Part {
    let body = body.to_string();
    Part {
        key,
        hash: hash(&body),
        body: Body::Ready(body),
    }
}

fn hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// The first `max` characters of `text`.
fn start(text: &str, max: usize) -> &str {
    text.char_indices()
        .nth(max)
        .map_or(text, |(i, _)| &text[..i])
}

struct PromptRow {
    row: i64,
    text: String,
    source: String,
    at: i64,
    /// Where it was typed.
    folder: Option<String>,
    usage: Option<Value>,
    files: Vec<FileRow>,
}

struct FileRow {
    /// The `changes` row.
    id: i64,
    repo_id: String,
    /// Inside its repository, with `/`.
    path: String,
    status: &'static str,
    added: i64,
    removed: i64,
}

/// A project's account-wide id; its local one only if it somehow has none yet.
fn uid_of(store: &Value, project: &str) -> String {
    store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"].as_str() == Some(project))
        .and_then(|p| p["uid"].as_str())
        .filter(|u| crate::identity::is_uid(u))
        .unwrap_or(project)
        .to_string()
}

/// Every part Pithub should have of project `only` from this device: the
/// project, its repositories by name, its prompts and its batches.
fn build(conn: &Connection, store: &Value, places: &Places, device: &str, only: &str) -> Vec<Part> {
    let its: HashSet<String> = crate::store::project_folders(store, only)
        .iter()
        .map(|f| path_key(f))
        .collect();
    let mut parts: Vec<Part> = places
        .repos
        .iter()
        .filter(|(folder, _)| its.contains(&path_key(folder)))
        .map(|(folder, id)| ready(format!("repo:{id}:{device}"), &repo_part(folder, id)))
        .collect();

    let mut details = vec![];
    for p in store["projects"].as_array().into_iter().flatten() {
        let Some(local) = p["id"].as_str().filter(|s| *s == only) else {
            continue;
        };
        // its account-wide id; the local one only if it somehow has none yet
        let uid = p["uid"]
            .as_str()
            .filter(|u| crate::identity::is_uid(u))
            .unwrap_or(local);
        let folders = crate::store::project_folders(store, local);
        let repo_ids: Vec<&String> = folders
            .iter()
            .filter_map(|f| places.ids.get(&path_key(f)))
            .collect();
        let held: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM prompts WHERE project_id = ?1 AND {OWN}"),
                [local],
                |r| r.get(0),
            )
            .unwrap_or(0);
        parts.push(ready(
            format!("project:{uid}:{device}"),
            &json!({
                "id": uid,
                "name": p["name"].as_str().unwrap_or(local),
                // when the uid was made: of two devices' uids the older one wins
                "since": crate::identity::uid_at(p),
                "repoIds": repo_ids,
                "prompts": held,
            }),
        ));

        crate::usage::fill_line_counts(conn, local);
        for prompt in prompts(conn, local, &folders, places) {
            // the row id is this device's, so the device leads it
            let id = format!("{}-{}", start(device, 8), prompt.row);
            parts.push(ready(
                format!("prompt:{uid}:{:013}:{id}", prompt.at),
                &prompt_part(&prompt, &id, uid),
            ));
            details.push(Part {
                key: format!("detail:{id}"),
                hash: detail_stamp(&prompt),
                body: Body::Detail(prompt),
            });
        }
        // its made batches: which prompts are in each. Main has no part.
        let own = |row: i64| format!("{}-{row}", start(device, 8));
        // the commits made in them, main's too: a message and its prompts
        for (id, mut body) in crate::pit::commit_parts(conn, local, uid, &own) {
            body["device"] = json!(device);
            parts.push(ready(format!("pit-commit:{uid}:{id}"), &body));
        }
        for (id, mut body) in crate::pit::parts(conn, local, uid, &own) {
            body["device"] = json!(device);
            // not `batch:`, which sorts before `device:` where the site starts reading
            let mut part = ready(format!("pit-batch:{uid}:{id}"), &body);
            // when it was pushed is not what marks it changed: a batch that is
            // as it was is not sent again, and keeps the time it last went
            body["pushedAt"] = json!(now_ms());
            part.body = Body::Ready(body.to_string());
            parts.push(part);
        }
    }
    // what the lists show first, the heavy parts after
    parts.extend(details);
    parts
}

/// `github.com/owner/repo` from a remote's URL: no scheme, no credentials, no
/// `.git`. Empty for a path on this machine, which is nobody else's business.
fn remote_name(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let host_of = |authority: &str| {
        authority
            .rsplit('@')
            .next()
            .unwrap_or(authority)
            .to_string()
    };
    match url.split_once("://") {
        Some(("file", _)) => String::new(),
        Some((_, rest)) => {
            let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
            format!("{}/{path}", host_of(authority))
                .trim_end_matches('/')
                .to_string()
        }
        // `git@host:owner/repo`. `C:\repos\x` has a one-letter "host".
        None => match url.split_once(':') {
            Some((authority, path)) if authority.len() > 1 && !authority.contains(['/', '\\']) => {
                format!("{}/{}", host_of(authority), path.trim_start_matches('/'))
            }
            _ => String::new(),
        },
    }
}

/// A repository as Pithub knows it: what it is called and where it can be
/// cloned from. Its history is git's and stays with git.
fn repo_part(folder: &str, id: &str) -> Value {
    json!({
        "id": id,
        "name": crate::identity::folder_name(folder),
        "remote": crate::git::remote_urls(folder)
            .first()
            .map(|url| remote_name(url))
            .unwrap_or_default(),
    })
}

/// The project's newest prompts, newest first, each with the files it changed
/// that are still changed (a reverted one is not).
fn prompts(
    conn: &Connection,
    project: &str,
    folders: &[String],
    places: &Places,
) -> Vec<PromptRow> {
    let newest = format!(
        "SELECT id FROM prompts WHERE project_id = ?1 AND {OWN} ORDER BY at DESC, id DESC LIMIT ?2"
    );
    let limit = PROMPTS_PER_PROJECT as i64;

    let mut rows: Vec<PromptRow> = conn
        .prepare(&format!(
            "SELECT p.id, p.text, p.source, p.at, p.folder, u.model,
                    u.input, u.output, u.cache_read + u.cache_write, u.requests
             FROM prompts p LEFT JOIN prompt_usage u ON u.prompt_id = p.id
             WHERE p.id IN ({newest}) ORDER BY p.at DESC, p.id DESC"
        ))
        .and_then(|mut st| {
            let rows = st.query_map(params![project, limit], |r| {
                let n = |i: usize| r.get::<_, Option<i64>>(i).map(|v| v.unwrap_or(0).max(0));
                let (input, output, cached, requests) = (n(6)?, n(7)?, n(8)?, n(9)?);
                let usage = (input + output + cached + requests > 0).then(|| {
                    let model = r.get::<_, Option<String>>(5).ok().flatten();
                    json!({
                        "model": model.filter(|m| !m.is_empty()).unwrap_or_else(|| "unknown".into()),
                        "input": input,
                        "output": output,
                        "cached": cached,
                        "requests": requests,
                    })
                });
                Ok(PromptRow {
                    row: r.get(0)?,
                    text: r.get(1)?,
                    source: r.get(2)?,
                    at: r.get(3)?,
                    folder: r.get(4)?,
                    usage,
                    files: vec![],
                })
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    let index: HashMap<i64, usize> = rows.iter().enumerate().map(|(i, p)| (p.row, i)).collect();

    type Change = (i64, i64, Option<String>, String, bool, bool, i64, i64);
    let changes: Vec<Change> = conn
        .prepare(&format!(
            "SELECT prompt_id, id, folder, path, before IS NULL, after IS NULL,
                    COALESCE(added, 0), COALESCE(removed, 0)
             FROM changes WHERE reverted = 0 AND prompt_id IN ({newest}) ORDER BY id"
        ))
        .and_then(|mut st| {
            let rows = st.query_map(params![project, limit], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?;
            rows.collect()
        })
        .unwrap_or_default();

    for (prompt, id, folder, path, no_before, no_after, added, removed) in changes {
        let Some(&i) = index.get(&prompt) else {
            continue;
        };
        // an old row names no folder: the prompt's, else the project's first
        let Some(folder) = folder
            .or(rows[i].folder.clone())
            .or(folders.first().cloned())
        else {
            continue;
        };
        // a folder no longer on the list is no repository Pithub knows
        let Some(repo_id) = places.ids.get(&path_key(&folder)) else {
            continue;
        };
        rows[i].files.push(FileRow {
            id,
            repo_id: repo_id.clone(),
            // never a path of this machine: inside the repository, or the name alone
            path: crate::paths::relative_to(&folder, &path)
                .unwrap_or_else(|| crate::identity::folder_name(&path)),
            status: match (no_before, no_after) {
                (true, _) => "added",
                (_, true) => "deleted",
                _ => "modified",
            },
            added,
            removed,
        });
    }
    rows
}

fn prompt_part(p: &PromptRow, id: &str, project: &str) -> Value {
    // one entry per repository, in the order the prompt first touched them
    let mut changes: Vec<(&str, Vec<Value>)> = vec![];
    for f in &p.files {
        let i = match changes.iter().position(|c| c.0 == f.repo_id) {
            Some(i) => i,
            None => {
                changes.push((&f.repo_id, vec![]));
                changes.len() - 1
            }
        };
        if changes[i].1.len() < FILES_PER_CHANGE {
            changes[i].1.push(json!({
                "path": f.path,
                "status": f.status,
                "additions": f.added,
                "deletions": f.removed,
            }));
        }
    }
    json!({
        "id": id,
        "projectId": project,
        "source": p.source,
        "text": start(&p.text, SUMMARY_CHARS),
        "at": p.at,
        "usage": p.usage.iter().collect::<Vec<_>>(),
        "changes": changes
            .into_iter()
            .map(|(repo, files)| json!({ "repoId": repo, "files": files }))
            .collect::<Vec<_>>(),
    })
}

/// What marks a prompt's detail changed, without reading its files.
///
/// ponytail: an edit that leaves a file's line counts as they were is not
/// sent again. Hash the files' text here if that ever shows on Pithub.
fn detail_stamp(p: &PromptRow) -> String {
    let files: Vec<Value> = p
        .files
        .iter()
        .map(|f| json!([f.id, f.repo_id, f.path, f.added, f.removed]))
        .collect();
    hash(&json!([p.text.len(), files]).to_string())
}

/// A prompt's whole text and the lines each of its files changed.
fn detail(conn: &Connection, p: &PromptRow) -> String {
    type Texts = (Option<String>, Option<String>);
    let texts: HashMap<i64, Texts> = conn
        .prepare("SELECT id, before, after FROM changes WHERE prompt_id = ?1 AND reverted = 0")
        .and_then(|mut st| {
            let rows = st.query_map([p.row], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
            rows.collect()
        })
        .unwrap_or_default();
    let text = start(&p.text, TEXT_CHARS);
    // what the row holds is the JSON, escapes included
    let cost = |s: &str| serde_json::to_string(s).map_or(usize::MAX, |j| j.len());
    let mut left = DETAIL_BYTES.saturating_sub(cost(text));
    let mut files: Vec<Value> = vec![];
    for f in &p.files {
        // The entry itself counts too: a prompt that changed hundreds of
        // files went over what Pithub takes in a part on these alone, and a
        // part it refuses stops every push after it. The rest are in the
        // prompt's own part, with their counts.
        let entry = cost(&f.repo_id) + cost(&f.path) + ENTRY_BYTES;
        let Some(rest) = left.checked_sub(entry) else {
            break;
        };
        left = rest;
        let mut lines = match texts.get(&f.id) {
            // never the lines of a file that may hold a credential
            Some(_) if crate::context::is_secret_path(&f.path) => String::new(),
            Some((before, after)) => patch(before.as_deref(), after.as_deref()),
            None => String::new(),
        };
        // a file whose lines do not fit is listed without them
        match left.checked_sub(cost(&lines)) {
            Some(rest) => left = rest,
            None => lines.clear(),
        }
        files.push(json!({ "repoId": f.repo_id, "path": f.path, "patch": lines }));
    }
    json!({ "text": text, "files": files }).to_string()
}

/// The lines that changed between two versions of a file (`None` = absent),
/// as Pithub reads them: hunks headed `@@ -<old line> +<new line> @@`, each
/// line led by `+`, `-` or a space, with [`CONTEXT`] unchanged lines around.
pub(crate) fn patch(before: Option<&str>, after: Option<&str>) -> String {
    let a: Vec<&str> = before.map(|s| s.lines().collect()).unwrap_or_default();
    let b: Vec<&str> = after.map(|s| s.lines().collect()).unwrap_or_default();
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);

    // the unchanged lines just before the middle, the middle, those just after
    let lead = head.min(CONTEXT);
    let mut ops: Vec<(char, &str)> = a[head - lead..head].iter().map(|l| (' ', *l)).collect();
    if ma.len() * mb.len() <= DIFF_CELLS {
        // longest common subsequence, filled from the end so the walk runs forward
        let w = mb.len() + 1;
        let mut lcs = vec![0u32; (ma.len() + 1) * w];
        for i in (0..ma.len()).rev() {
            for j in (0..mb.len()).rev() {
                lcs[i * w + j] = if ma[i] == mb[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < ma.len() && j < mb.len() {
            if ma[i] == mb[j] {
                ops.push((' ', ma[i]));
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
                ops.push(('-', ma[i]));
                i += 1;
            } else {
                ops.push(('+', mb[j]));
                j += 1;
            }
        }
        ops.extend(ma[i..].iter().map(|l| ('-', *l)));
        ops.extend(mb[j..].iter().map(|l| ('+', *l)));
    } else {
        // ponytail: too much changed to match line by line, so the middle
        // goes out whole and comes in whole. A Myers diff would match it.
        ops.extend(ma.iter().map(|l| ('-', *l)));
        ops.extend(mb.iter().map(|l| ('+', *l)));
    }
    let after_middle = a.len() - tail;
    ops.extend(
        a[after_middle..after_middle + tail.min(CONTEXT)]
            .iter()
            .map(|l| (' ', *l)),
    );

    let mut keep = vec![false; ops.len()];
    for i in (0..ops.len()).filter(|&i| ops[i].0 != ' ') {
        let end = (i + CONTEXT).min(ops.len() - 1);
        keep[i.saturating_sub(CONTEXT)..=end].fill(true);
    }
    let mut out = String::new();
    let (mut old, mut new) = (head - lead + 1, head - lead + 1);
    let mut open = false;
    for (i, (kind, line)) in ops.iter().enumerate() {
        if keep[i] && !open {
            if !out.is_empty() {
                out.push('\n');
            }
            // a file that was not there, or is gone, starts at line 0
            let side = |empty: bool, n: usize| if empty { 0 } else { n };
            out.push_str(&format!(
                "@@ -{} +{} @@",
                side(a.is_empty(), old),
                side(b.is_empty(), new)
            ));
        }
        open = keep[i];
        if open {
            out.push('\n');
            out.push(*kind);
            out.push_str(line);
        }
        if *kind != '+' {
            old += 1;
        }
        if *kind != '-' {
            new += 1;
        }
    }
    out
}

// -- Pithub's data API ----------------------------------------------------------

/// Delete one of the account's parts. A refusal means it is not there, which
/// is what was wanted.
fn delete_part(s: &Session, key: &str) -> Result<(), String> {
    graphql(
        s,
        "mutation Part($input: DeleteSyncPartInput!) { deleteSyncPart(input: $input) { key } }",
        json!({ "input": { "account": s.sub, "key": key } }),
    )?;
    Ok(())
}

/// Parts in one `pushParts` request, and the bodies' characters in it: under
/// what the data API takes in one request.
const PARTS_PER_PUSH: usize = 25;
const BYTES_PER_PUSH: usize = 700_000;

/// Write parts of project `uid` through `pushParts` (`docs/api-contract.md`):
/// the only way a part is written. Pithub
/// refuses a project that is not the account's own or its team's, with a
/// reason to show. Returns the team the parts now carry, as Pithub decided.
fn push_parts(s: &Session, uid: &str, parts: &[Value]) -> Result<Option<String>, String> {
    let v = graphql(
        s,
        "mutation Push($project: String, $parts: String!) { pushParts(project: $project, parts: $parts) }",
        json!({ "project": uid, "parts": Value::Array(parts.to_vec()).to_string() }),
    )?;
    if let Some(why) = v["errors"][0]["message"].as_str() {
        return Err(if why.contains("pushParts") {
            "This OpenPrompt web is older than this app. Deploy its backend, then push.".into()
        } else {
            why.to_string()
        });
    }
    let answer: Value = v["data"]["pushParts"]
        .as_str()
        .and_then(|a| serde_json::from_str(a).ok())
        .ok_or("OpenPrompt's answer to a push was not JSON.")?;
    Ok(answer["team"].as_str().map(str::to_string))
}

/// One request to the data API. An answer with `errors` is still an answer.
pub(crate) fn graphql(s: &Session, query: &str, variables: Value) -> Result<Value, String> {
    let resp = ureq::post(&s.graphql_url)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .header("Authorization", &s.token)
        .send_json(json!({ "query": query, "variables": variables }))
        .map_err(|e| format!("Couldn't reach OpenPrompt: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Bad reply from OpenPrompt (HTTP {status}): {e}"))?;
    let v: Value = serde_json::from_str(&raw)
        .map_err(|_| format!("OpenPrompt's reply was not JSON (HTTP {status})."))?;
    if status >= 400 && v["errors"][0]["message"].as_str().is_none() {
        return Err(format!("HTTP {status} from OpenPrompt."));
    }
    Ok(v)
}

/// A part as Pithub holds it: its key, its body, and when it was written.
struct Held {
    key: String,
    body: Value,
    at: String,
}

impl Held {
    /// The pieces of the key after its kind: `repo:<id>:<device>` → id, device.
    fn ids(&self) -> (&str, &str) {
        let mut it = self.key.splitn(3, ':').skip(1);
        (it.next().unwrap_or_default(), it.next().unwrap_or_default())
    }
}

/// Every part of the account whose key starts with `prefix`, every device's.
fn list(s: &Session, prefix: &str) -> Result<Vec<Held>, String> {
    list_in(s, None, prefix)
}

/// [`list`], or with `team`, every member's parts of the projects shared with
/// that team: the data API lets a member read them (`SyncPart.team`).
fn list_in(s: &Session, team: Option<&str>, prefix: &str) -> Result<Vec<Held>, String> {
    const OWN: &str = "query Parts($account: String!, $prefix: String!, $nextToken: String) {
        listSyncParts(account: $account, key: { beginsWith: $prefix }, limit: 1000, nextToken: $nextToken) {
            items { key body updatedAt } nextToken } }";
    const TEAM: &str = "query Parts($team: String!, $prefix: String!, $nextToken: String) {
        listSyncPartsByTeam(team: $team, key: { beginsWith: $prefix }, limit: 1000, nextToken: $nextToken) {
            items { key body updatedAt } nextToken } }";
    let (query, field, mut vars) = match team {
        Some(t) => (
            TEAM,
            "listSyncPartsByTeam",
            json!({ "team": t, "prefix": prefix }),
        ),
        None => (
            OWN,
            "listSyncParts",
            json!({ "account": s.sub, "prefix": prefix }),
        ),
    };
    let mut out = vec![];
    let mut next = Value::Null;
    loop {
        vars["nextToken"] = next.clone();
        let v = graphql(s, query, vars.clone())?;
        if let Some(why) = v["errors"][0]["message"].as_str() {
            return Err(format!("OpenPrompt said: {why}"));
        }
        let page = &v["data"][field];
        for item in page["items"].as_array().into_iter().flatten() {
            let body = item["body"]
                .as_str()
                .and_then(|b| serde_json::from_str(b).ok());
            if let (Some(key), Some(body)) = (item["key"].as_str(), body) {
                out.push(Held {
                    key: key.to_string(),
                    body,
                    at: item["updatedAt"].as_str().unwrap_or_default().to_string(),
                });
            }
        }
        next = page["nextToken"].clone();
        if next.is_null() {
            return Ok(out);
        }
    }
}

/// The account's projects against this device: which are here, and which of
/// their repositories are not. A repository is here when a folder on the
/// repository list has its id, whatever the folder is called.
pub fn account() -> Result<Value, String> {
    let s = crate::pithub::session()?;
    let (mut projects, mut repos) = (list(&s, "project:")?, list(&s, "repo:")?);
    // The projects shared with the caller's teams, every member's copy: uid → (team, its name).
    // ponytail: teams are read only if the backend has them; an older one has none.
    let mut shared: HashMap<String, (String, String)> = HashMap::new();
    if let Ok(mine) = crate::pithub::teams() {
        for t in mine["teams"].as_array().into_iter().flatten() {
            let Some(id) = t["id"].as_str() else { continue };
            let name = t["name"].as_str().unwrap_or_default();
            let theirs = list_in(&s, Some(id), "project:")?;
            for p in &theirs {
                shared.insert(p.ids().0.to_lowercase(), (id.to_string(), name.to_string()));
            }
            projects.extend(theirs);
            repos.extend(list_in(&s, Some(id), "repo:")?);
        }
    }
    // own parts of a shared project come back from both lists
    for list in [&mut projects, &mut repos] {
        list.sort_by(|a, b| a.key.cmp(&b.key));
        list.dedup_by(|a, b| a.key == b.key);
    }
    let store = read_store();
    let places = Places::of(&store);
    let here: HashMap<&str, &str> = places
        .repos
        .iter()
        .map(|(f, id)| (id.as_str(), f.as_str()))
        .collect();
    let local: HashMap<String, String> = store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some((
                p["uid"].as_str()?.to_lowercase(),
                p["id"].as_str()?.to_string(),
            ))
        })
        .collect();
    // the same repository from two devices is one; a copy that names its remote wins
    let mut repo: BTreeMap<&str, &Value> = BTreeMap::new();
    for r in &repos {
        let known = repo
            .get(r.ids().0)
            .is_some_and(|b| b["remote"].as_str().is_some_and(|u| !u.is_empty()));
        if !known {
            repo.insert(r.ids().0, &r.body);
        }
    }

    struct Row<'a> {
        name: &'a str,
        at: &'a str,
        prompts: i64,
        repos: Vec<&'a str>,
    }
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for p in &projects {
        let uid = p.ids().0;
        let row = rows.entry(uid.to_lowercase()).or_insert(Row {
            name: "",
            at: "",
            prompts: 0,
            repos: vec![],
        });
        // as the copy that synced last names it
        if p.at.as_str() >= row.at {
            row.at = &p.at;
            row.name = p.body["name"].as_str().unwrap_or_default();
        }
        row.prompts += p.body["prompts"].as_i64().unwrap_or(0);
        for id in p.body["repoIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !row.repos.contains(&id) {
                row.repos.push(id);
            }
        }
    }
    let projects: Vec<Value> = rows
        .iter()
        .map(|(uid, row)| {
            json!({
                "uid": uid,
                "name": row.name,
                "prompts": row.prompts,
                "team": shared.get(uid).map(|t| &t.0),
                "teamName": shared.get(uid).map(|t| &t.1),
                "localId": local.get(uid),
                "repos": row.repos.iter().map(|id| {
                    let body = repo.get(id);
                    json!({
                        "id": id,
                        "name": body.map(|b| b["name"].clone()).unwrap_or_default(),
                        "remote": body.map(|b| b["remote"].clone()).unwrap_or_default(),
                        "folder": here.get(id),
                    })
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({ "projects": projects, "github": crate::github::token().is_some() }))
}

/// The team a project here is shared with (`team-<uuid>`, a group of Pithub's
/// user pool), if any. Its parts carry it, so the team's members can read them.
pub(crate) fn team_of(store: &Value, project: &str) -> Option<String> {
    store["projects"]
        .as_array()?
        .iter()
        .find(|p| p["id"].as_str() == Some(project))?["team"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// Share project `project` with `team` (None: make it private again). The next
/// push sends its parts again with the team on them.
pub fn set_team(project: &str, team: Option<&str>, name: Option<&str>) -> Result<(), String> {
    crate::store::update(|s| {
        let p = s["projects"]
            .as_array_mut()
            .and_then(|a| a.iter_mut().find(|p| p["id"].as_str() == Some(project)))
            .ok_or("Project not found")?;
        p["team"] = json!(team);
        p["teamName"] = json!(team.and(name));
        Ok(())
    })
}

/// Each project here belongs to the team made for it, as the hub's answer to a
/// team read (`pithub::teams`) says: a team made for it on the site links it,
/// and one left, removed or deleted unlinks it. A project's team is
/// what its parts carry on the next push.
pub fn reconcile_teams(answer: &Value) {
    for (project, team, name) in team_changes(&read_store(), answer) {
        let _ = set_team(&project, team.as_deref(), name.as_deref());
    }
}

/// [`reconcile_teams`]' decision: (project id, its team now, that team's name)
/// for each project whose team is not what the answer says.
fn team_changes(store: &Value, answer: &Value) -> Vec<(String, Option<String>, Option<String>)> {
    let Some(teams) = answer["teams"].as_array() else {
        return vec![];
    };
    let by_project: HashMap<String, (&str, &str)> = teams
        .iter()
        .filter_map(|t| {
            Some((
                t["project"]["uid"].as_str()?.to_lowercase(),
                (t["id"].as_str()?, t["name"].as_str().unwrap_or_default()),
            ))
        })
        .collect();
    let mut out = vec![];
    for p in store["projects"].as_array().into_iter().flatten() {
        let Some(id) = p["id"].as_str() else { continue };
        let uid = p["uid"].as_str().unwrap_or_default().to_lowercase();
        let now = p["team"].as_str().filter(|t| !t.is_empty());
        match by_project.get(&uid) {
            Some((team, name)) if now != Some(*team) => out.push((
                id.to_string(),
                Some(team.to_string()),
                Some(name.to_string()),
            )),
            None if now.is_some() => out.push((id.to_string(), None, None)),
            _ => {}
        }
    }
    out
}

// -- the team's GitHub access ----------------------------------------------------

/// The GitHub repositories (`owner/name`, lowercase) of project `project` here.
fn github_repos_of(store: &Value, project: &str) -> Vec<String> {
    let mut repos: Vec<String> = crate::store::project_folders(store, project)
        .iter()
        .filter_map(|f| crate::git::remote_urls(f).first().map(|u| remote_name(u)))
        .filter_map(|r| github_repo(&r).map(str::to_lowercase))
        .collect();
    repos.sort();
    repos.dedup();
    repos
}

/// What to add and what to take off so that `granted` - the `owner/repo login`
/// pairs this app made collaborators - is each repository × each login.
fn access_changes(
    repos: &[String],
    logins: &[String],
    granted: &[String],
) -> (Vec<String>, Vec<String>) {
    let want: Vec<String> = repos
        .iter()
        .flat_map(|r| logins.iter().map(move |l| format!("{r} {l}")))
        .collect();
    let add = want
        .iter()
        .filter(|w| !granted.contains(w))
        .cloned()
        .collect();
    let remove = granted
        .iter()
        .filter(|g| !want.contains(g))
        .cloned()
        .collect();
    (add, remove)
}

/// The owner's side of a team's repositories: each member of a team this
/// account owns who linked a GitHub login is made a collaborator on the
/// project's GitHub repositories, and one who left is taken off. Only the
/// collaborators this app added are ever taken off (`githubGranted` on the
/// project). Returns what could not be done, to show.
///
/// ponytail: what was granted is kept on this device, so one who leaves is
/// taken off by the owner's device that added them. Keep it on Pithub if
/// owners move between machines.
pub fn share_repos(answer: &Value) -> Vec<String> {
    let me = crate::github::status()["login"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    // project uid → the GitHub logins of its team's members, for the teams this account owns
    let mut members: HashMap<String, Vec<String>> = HashMap::new();
    for t in answer["teams"].as_array().into_iter().flatten() {
        let Some(uid) = t["project"]["uid"].as_str().filter(|_| t["owner"] == true) else {
            continue;
        };
        let logins = t["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["owner"] != true)
            .filter_map(|m| m["github"].as_str())
            .map(str::to_lowercase)
            .filter(|l| !l.is_empty() && *l != me)
            .collect();
        members.insert(uid.to_lowercase(), logins);
    }
    let store = read_store();
    let mut problems = vec![];
    for p in store["projects"].as_array().into_iter().flatten() {
        let (Some(id), Some(uid)) = (p["id"].as_str(), p["uid"].as_str()) else {
            continue;
        };
        let granted: Vec<String> = p["githubGranted"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g.as_str().map(str::to_string))
            .collect();
        let want = members
            .get(&uid.to_lowercase())
            .cloned()
            .unwrap_or_default();
        if want.is_empty() && granted.is_empty() {
            continue;
        }
        let (add, remove) = access_changes(&github_repos_of(&store, id), &want, &granted);
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        if crate::github::token().is_none() {
            problems.push(format!(
                "Connect GitHub in Settings so \"{}\"'s team gets its repositories.",
                p["name"].as_str().unwrap_or("this project")
            ));
            continue;
        }
        let mut now = granted.clone();
        for entry in add {
            let (repo, login) = entry.split_once(' ').unwrap_or_default();
            match crate::github::add_collaborator(repo, login) {
                Ok(()) => now.push(entry),
                Err(e) => problems.push(format!("Couldn't add @{login} to {repo}: {e}.")),
            }
        }
        for entry in remove {
            let (repo, login) = entry.split_once(' ').unwrap_or_default();
            match crate::github::remove_collaborator(repo, login) {
                Ok(()) => now.retain(|g| *g != entry),
                Err(e) => problems.push(format!("Couldn't take @{login} off {repo}: {e}.")),
            }
        }
        let id = id.to_string();
        let _ = crate::store::update(|s| {
            if let Some(p) = s["projects"]
                .as_array_mut()
                .and_then(|a| a.iter_mut().find(|p| p["id"].as_str() == Some(&id)))
            {
                p["githubGranted"] = json!(now);
            }
            Ok(())
        });
    }
    problems
}

/// `owner/repo` of a part's `remote`, if it is on GitHub: what can be cloned here.
fn github_repo(remote: &str) -> Option<&str> {
    remote
        .strip_prefix("github.com/")
        .filter(|r| r.split('/').count() == 2)
}

/// Bring a project of the account to this device: clone the repositories it
/// lacks from GitHub into `dest_dir`, make the project here under the same
/// uid (or add the folders to it), and copy the prompts its other devices
/// captured into this device's history.
///
/// A repository with no GitHub remote cannot be fetched and is named in
/// `skipped`. Run again after a failure: what was cloned is on the list.
pub fn restore(uid: &str, dest_dir: &str) -> Result<Value, String> {
    let uid = uid.trim().to_lowercase();
    let account = account()?;
    let project = account["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["uid"] == uid.as_str())
        .ok_or("That project is not on your OpenPrompt account any more.")?;
    let name = project["name"].as_str().unwrap_or_default().to_string();

    // A team project's private repositories: the invitations its owner's app sent
    let team = project["team"].as_str().is_some();
    if team && crate::github::token().is_some() {
        let missing: Vec<&str> = project["repos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["folder"].is_null())
            .filter_map(|r| r["remote"].as_str().and_then(github_repo))
            .collect();
        if let Err(e) = crate::github::accept_invitations(&missing) {
            log_line(&format!("pithub restore: GitHub invitations: {e}"));
        }
    }

    let (mut folders, mut cloned, mut skipped) = (vec![], vec![], vec![]);
    for r in project["repos"].as_array().into_iter().flatten() {
        if let Some(folder) = r["folder"].as_str() {
            folders.push(folder.to_string());
            continue;
        }
        let Some(repo) = r["remote"].as_str().and_then(github_repo) else {
            skipped.push(r["name"].clone());
            continue;
        };
        let path = crate::git::clone_github(repo, dest_dir)
            .map_err(|e| no_access(&e, repo, team))?["path"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        // on the list at once, so a second try finds it here
        crate::commands::add_repo(path.clone())?;
        cloned.push(path.clone());
        folders.push(path);
    }
    if folders.is_empty() {
        return Err(format!(
            "None of \"{name}\"'s repositories is on GitHub, so there is nothing to clone."
        ));
    }

    let local = match project["localId"].as_str() {
        Some(id) => {
            let mut all = crate::store::project_folders(&read_store(), id);
            for f in &folders {
                if !all.iter().any(|a| path_key(a) == path_key(f)) {
                    all.push(f.clone());
                }
            }
            crate::commands::set_project_folders(id.to_string(), all)?;
            id.to_string()
        }
        None => {
            crate::commands::create_project_as(name, folders, Some(uid.clone()))?;
            read_store()["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| {
                    p["uid"]
                        .as_str()
                        .is_some_and(|u| u.eq_ignore_ascii_case(&uid))
                })
                .and_then(|p| p["id"].as_str())
                .ok_or("The project was made but could not be found again.")?
                .to_string()
        }
    };
    if let Some(team) = project["team"].as_str() {
        set_team(&local, Some(team), project["teamName"].as_str())?;
    }
    let prompts = import(&crate::pithub::session()?, &uid, &local)?;
    Ok(json!({ "cloned": cloned, "skipped": skipped, "prompts": prompts }))
}

/// A clone of a team project's repository that GitHub refused, said so a
/// member knows how they get it.
fn no_access(e: &str, repo: &str, team: bool) -> String {
    if !team || !e.starts_with("Repository not found") {
        return e.to_string();
    }
    if crate::github::token().is_none() {
        return format!(
            "{repo} is private. Connect GitHub in Settings: the team's owner then adds you to it."
        );
    }
    format!(
        "You don't have {repo} on GitHub yet. The team's owner adds you from their OpenPrompt app \
         now that your GitHub is linked - try again once they have opened it."
    )
}

/// What the account's other devices pushed for a project that is on this
/// device: `pit fetch`. Returns how many prompts were new.
pub fn bring(project: &str) -> Result<usize, String> {
    let store = read_store();
    let uid = store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"].as_str() == Some(project))
        .and_then(|p| p["uid"].as_str())
        .filter(|u| crate::identity::is_uid(u))
        .ok_or("The project has no account id yet.")?
        .to_string();
    import(&crate::pithub::session()?, &uid, project)
}

/// Copy the prompts the account's other devices captured for project `uid`
/// into this device's history, each with the files it changed and the tokens
/// it used, so the Usage tab and the agent's context have the earlier work,
/// and put them in the batches those devices had them in. A prompt already
/// copied is left as it is.
///
/// ponytail: the 600 characters Pithub lists and the files' line counts, not
/// the whole prompt or the lines. Read `detail:<id>` here if the agent needs them.
fn import(s: &Session, uid: &str, project: &str) -> Result<usize, String> {
    // a team project: every member's prompts, batches and commits
    let team = team_of(&read_store(), project);
    let team = team.as_deref();
    let parts = list_in(s, team, &format!("prompt:{uid}:"))?;
    let conn = crate::db::open()?;
    let places = Places::of(&read_store());
    let folder: HashMap<&str, &str> = places
        .repos
        .iter()
        .map(|(f, id)| (id.as_str(), f.as_str()))
        .collect();
    let device = device_id();
    let copied = copy(&conn, &parts, project, &folder, &device)?;
    let batches = list_in(s, team, &format!("pit-batch:{uid}:"))?;
    let commits = list_in(s, team, &format!("pit-commit:{uid}:"))?;
    crate::pit::adopt(
        &conn,
        project,
        &format!("{}-", start(&device, 8)),
        &batches.iter().map(|b| &b.body).collect::<Vec<_>>(),
        &commits.iter().map(|c| &c.body).collect::<Vec<_>>(),
    );
    Ok(copied)
}

/// Write the prompt parts that are not `device`'s own into project `project`.
/// `folder` is where each repository id is on this device.
fn copy(
    conn: &Connection,
    parts: &[Held],
    project: &str,
    folder: &HashMap<&str, &str>,
    device: &str,
) -> Result<usize, String> {
    let mine = format!("{}-", start(device, 8));
    let sql = |e: rusqlite::Error| format!("Could not save a prompt: {e}");
    // All of them or none: a prompt saved without its files is taken for
    // copied by the next pull, and its files never follow.
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let conn = &tx;
    let mut copied = 0;
    for part in parts {
        let b = &part.body;
        let Some(id) = b["id"].as_str().filter(|id| !id.starts_with(&mine)) else {
            continue;
        };
        let changes: Vec<&Value> = b["changes"].as_array().into_iter().flatten().collect();
        let first = changes.first();
        let added = conn
            .execute(
                "INSERT OR IGNORE INTO prompts(project_id, text, source, at, dedupe_id, sealed, folder)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
                params![
                    project,
                    b["text"].as_str().unwrap_or_default(),
                    b["source"].as_str().unwrap_or("pithub"),
                    b["at"].as_i64().unwrap_or(0),
                    format!("{IMPORTED}{id}"),
                    first.and_then(|c| folder.get(c["repoId"].as_str()?)),
                ],
            )
            .map_err(sql)?;
        if added == 0 {
            continue;
        }
        let row = conn.last_insert_rowid();
        for change in changes {
            let at = change["repoId"].as_str().and_then(|id| folder.get(id));
            for f in change["files"].as_array().into_iter().flatten() {
                // the text is not here: empty stands for "a file", NULL for "no file"
                let status = f["status"].as_str().unwrap_or_default();
                conn.execute(
                    "INSERT INTO changes(prompt_id, project_id, folder, path, before, after, added, removed)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        row,
                        project,
                        at,
                        f["path"].as_str().unwrap_or_default(),
                        (status != "added").then_some(""),
                        (status != "deleted").then_some(""),
                        f["additions"].as_i64().unwrap_or(0),
                        f["deletions"].as_i64().unwrap_or(0),
                    ],
                )
                .map_err(sql)?;
            }
        }
        if let Some(u) = b["usage"].get(0) {
            conn.execute(
                "INSERT OR REPLACE INTO prompt_usage(prompt_id, model, input, output, cache_read, requests)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    row,
                    u["model"].as_str(),
                    u["input"].as_i64().unwrap_or(0),
                    u["output"].as_i64().unwrap_or(0),
                    u["cached"].as_i64().unwrap_or(0),
                    u["requests"].as_i64().unwrap_or(0),
                ],
            )
            .map_err(sql)?;
        }
        copied += 1;
    }
    tx.commit().map_err(sql)?;
    Ok(copied)
}

/// Write one part. A part Pithub has is updated and a new one created; the
/// other verb covers a state file out of step with Pithub - a part deleted
/// there, or the file lost here.
/// What marks a part as Pithub has it: its hash, and the team it carries, so
/// a part is sent again when the project's team changes.
fn stamp(hash: &str, team: Option<&str>) -> String {
    match team {
        Some(t) => format!("{hash}@{t}"),
        None => hash.to_string(),
    }
}

/// Parts waiting to go in one `pushParts` request: (key, hash, part).
#[derive(Default)]
struct Batch {
    parts: Vec<(String, String, Value)>,
    bytes: usize,
}

impl Batch {
    fn full_for(&self, body: &str) -> bool {
        !self.parts.is_empty()
            && (self.parts.len() >= PARTS_PER_PUSH || self.bytes + body.len() > BYTES_PER_PUSH)
    }

    fn add(&mut self, key: String, hash: String, body: String) {
        self.bytes += body.len();
        let part = json!({ "key": key, "hash": hash, "body": body });
        self.parts.push((key, hash, part));
    }

    /// Send them, and count them as on Pithub with the team Pithub gave them.
    fn send(&mut self, st: &mut State, s: &Session, uid: &str) -> Result<usize, String> {
        if self.parts.is_empty() {
            return Ok(0);
        }
        let bodies: Vec<Value> = self.parts.iter().map(|(_, _, p)| p.clone()).collect();
        let team = push_parts(s, uid, &bodies)?;
        let sent = self.parts.len();
        for (key, hash, _) in self.parts.drain(..) {
            // the device's part never carries a team
            let team = team.as_deref().filter(|_| !key.starts_with("device:"));
            st.parts.insert(key, stamp(&hash, team));
        }
        self.bytes = 0;
        // a first sync is long; what went is not sent again if it stops
        save_state(st);
        Ok(sent)
    }
}

/// Write the parts of project `uid` that changed, delete the ones of it that
/// are gone from here, and say when this device synced. What Pithub has of
/// other projects is left as it is. Returns how many parts it wrote or deleted.
///
/// Pithub decides the team the parts carry; `team` is what this device
/// expects, so a part already sent with it is not sent again.
fn push(
    st: &mut State,
    s: &Session,
    conn: &Connection,
    parts: Vec<Part>,
    device: &str,
    uid: &str,
    team: Option<&str>,
) -> Result<usize, String> {
    let device_key = format!("device:{device}");
    let wanted: HashSet<&str> = parts.iter().map(|p| p.key.as_str()).collect();
    let gone = gone(st.parts.keys(), &wanted, uid);

    let mut sent = 0;
    let mut batch = Batch::default();
    for part in parts {
        if st.parts.get(&part.key) == Some(&stamp(&part.hash, team)) {
            continue;
        }
        let body = match &part.body {
            Body::Ready(body) => body.clone(),
            Body::Detail(prompt) => detail(conn, prompt),
        };
        if batch.full_for(&body) {
            sent += batch.send(st, s, uid)?;
        }
        batch.add(part.key, part.hash, body);
    }
    sent += batch.send(st, s, uid)?;
    for key in gone {
        delete_part(s, &key)?;
        st.parts.remove(&key);
        sent += 1;
    }

    // When this copy last pushed, so the site can keep the newest project and repo.
    if sent > 0 || !st.parts.contains_key(&device_key) {
        let about = json!({ "syncedAt": now_ms() }).to_string();
        batch.add(device_key, hash(&about), about);
        batch.send(st, s, uid)?;
    }
    Ok(sent)
}

/// The parts Pithub `has` of project `uid` that are not `wanted` any more: its
/// project part, its prompts with their details, its batches and commits. A repository is
/// never among them: another project may hold it.
fn gone<'a>(
    has: impl Iterator<Item = &'a String>,
    wanted: &HashSet<&str>,
    uid: &str,
) -> Vec<String> {
    let has: Vec<&String> = has.collect();
    let prompts = format!("prompt:{uid}:");
    let own = [
        format!("project:{uid}:"),
        prompts.clone(),
        format!("pit-batch:{uid}:"),
        format!("pit-commit:{uid}:"),
    ];
    let mut out = vec![];
    for key in &has {
        if wanted.contains(key.as_str()) || !own.iter().any(|p| key.starts_with(p.as_str())) {
            continue;
        }
        out.push((*key).clone());
        // `prompt:<uid>:<at>:<id>` has its lines in `detail:<id>`
        if let Some(id) = key
            .strip_prefix(prompts.as_str())
            .and_then(|k| k.split_once(':'))
        {
            let detail = format!("detail:{}", id.1);
            if has.iter().any(|k| **k == detail) && !wanted.contains(detail.as_str()) {
                out.push(detail);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_is_the_changed_lines_with_three_around() {
        let before = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n";
        // one line changed and one added, close enough to share a hunk
        assert_eq!(
            patch(Some(before), Some("a\nb\nc\nd\nE\nf\ng\nh\ni\nj\nk\n")),
            "@@ -2 +2 @@\n b\n c\n d\n-e\n+E\n f\n g\n h\n i\n j\n+k"
        );
        // two changes far apart are two hunks, each numbered from its own first line
        let long: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
        let mut edited = long.clone();
        edited[1] = "two".into();
        edited.remove(17);
        assert_eq!(
            patch(Some(&long.join("\n")), Some(&edited.join("\n"))),
            "@@ -1 +1 @@\n 1\n-2\n+two\n 3\n 4\n 5\n@@ -15 +15 @@\n 15\n 16\n 17\n-18\n 19\n 20"
        );
        assert_eq!(patch(None, Some("x\ny\n")), "@@ -0 +1 @@\n+x\n+y");
        assert_eq!(patch(Some("x\n"), None), "@@ -1 +0 @@\n-x");
        assert_eq!(patch(Some(before), Some(before)), "");
    }

    /// A copy that fails part of the way leaves no prompt behind, so the next
    /// pull copies it whole rather than taking it for done.
    #[test]
    fn a_copy_that_fails_leaves_no_prompt_without_its_files() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let parts = [Held {
            key: "prompt:u:1700000000000:aaaaaaaa-7".into(),
            body: json!({
                "id": "aaaaaaaa-7", "projectId": "u", "source": "claude", "text": "Add a greeting",
                "at": 1700000000000i64,
                "usage": [{ "model": "claude-opus", "input": 10, "output": 20, "cached": 0, "requests": 1 }],
                "changes": [{ "repoId": "g1", "files": [
                    { "path": "src/hi.ts", "status": "added", "additions": 3, "deletions": 0 },
                ] }],
            }),
            at: String::new(),
        }];
        let folder = HashMap::from([("g1", "/code/web")]);
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();

        // the usage cannot be written: the prompt and its file go with it
        conn.execute_batch("ALTER TABLE prompt_usage RENAME TO elsewhere")
            .unwrap();
        assert!(copy(&conn, &parts, "local", &folder, "bbbbbbbbbbbbbbbb").is_err());
        assert_eq!(count("SELECT COUNT(*) FROM prompts"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM changes"), 0);

        conn.execute_batch("ALTER TABLE elsewhere RENAME TO prompt_usage")
            .unwrap();
        assert_eq!(
            copy(&conn, &parts, "local", &folder, "bbbbbbbbbbbbbbbb").unwrap(),
            1
        );
        assert_eq!(count("SELECT COUNT(*) FROM changes"), 1);
    }

    /// A prompt another device sent is copied once, with its files and
    /// tokens, and is not this device's to send back.
    #[test]
    fn another_devices_prompts_are_copied_once_and_not_sent_back() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let part = |id: &str| Held {
            key: format!("prompt:u:1700000000000:{id}"),
            body: json!({
                "id": id, "projectId": "u", "source": "claude", "text": "Add a greeting",
                "at": 1700000000000i64,
                "usage": [{ "model": "claude-opus", "input": 10, "output": 20, "cached": 340, "requests": 2 }],
                "changes": [{ "repoId": "g1", "files": [
                    { "path": "src/hi.ts", "status": "added", "additions": 3, "deletions": 0 },
                    { "path": "README.md", "status": "modified", "additions": 1, "deletions": 1 },
                ] }],
            }),
            at: String::new(),
        };
        let parts = [part("aaaaaaaa-7"), part("bbbbbbbb-9")];
        let folder = HashMap::from([("g1", "/code/web")]);
        // this device is bbbbbbbb…: its own prompt stays where it is
        assert_eq!(
            copy(&conn, &parts, "local", &folder, "bbbbbbbbbbbbbbbb").unwrap(),
            1
        );
        assert_eq!(
            copy(&conn, &parts, "local", &folder, "bbbbbbbbbbbbbbbb").unwrap(),
            0
        );

        let row: (String, String, i64) = conn
            .query_row(
                "SELECT text, folder, sealed FROM prompts WHERE dedupe_id = 'pithub:aaaaaaaa-7'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("Add a greeting".into(), "/code/web".into(), 1));
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        // "added" has no before, "modified" has both; the counts came with the part
        assert_eq!(
            count("SELECT COUNT(*) FROM changes WHERE before IS NULL AND added = 3"),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM changes WHERE before = '' AND removed = 1"),
            1
        );
        assert_eq!(
            count("SELECT input + output + cache_read FROM prompt_usage"),
            370
        );

        let places = Places {
            repos: vec![],
            ids: HashMap::new(),
        };
        assert!(prompts(&conn, "local", &[], &places).is_empty());
    }

    #[test]
    fn a_project_is_shared_only_with_a_team_it_names() {
        let store = json!({ "projects": [
            { "id": "a", "team": "team-1" },
            { "id": "b", "team": "" },
            { "id": "c" },
        ] });
        assert_eq!(team_of(&store, "a").as_deref(), Some("team-1"));
        assert_eq!(team_of(&store, "b"), None);
        assert_eq!(team_of(&store, "c"), None);
        assert_eq!(team_of(&store, "gone"), None);
    }

    #[test]
    fn a_project_follows_the_team_made_for_it() {
        let store = json!({ "projects": [
            { "id": "a", "uid": "U1" },
            { "id": "b", "uid": "u2", "team": "team-old" },
            { "id": "c", "uid": "u3", "team": "team-3" },
        ] });
        let answer = json!({ "teams": [
            { "id": "team-1", "name": "Core", "project": { "uid": "u1" } },
            { "id": "team-3", "name": "Kept", "project": { "uid": "u3" } },
        ] });
        assert_eq!(
            team_changes(&store, &answer),
            vec![
                (
                    "a".to_string(),
                    Some("team-1".to_string()),
                    Some("Core".to_string())
                ),
                ("b".to_string(), None, None),
            ]
        );
        // an answer with no teams list (an error) changes nothing
        assert!(team_changes(&store, &json!({})).is_empty());
    }

    #[test]
    fn a_team_gets_each_repository_and_who_left_is_taken_off() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let repos = s(&["acme/api", "acme/web"]);
        // the first time, everyone on everything
        let (add, remove) = access_changes(&repos, &s(&["bob", "cy"]), &[]);
        assert_eq!(
            add,
            s(&["acme/api bob", "acme/api cy", "acme/web bob", "acme/web cy"])
        );
        assert!(remove.is_empty());
        // cy left and a repository went from the project: only what this app added goes
        let granted = s(&["acme/api bob", "acme/api cy", "acme/old bob"]);
        let (add, remove) = access_changes(&repos[..1], &s(&["bob"]), &granted);
        assert!(add.is_empty());
        assert_eq!(remove, s(&["acme/api cy", "acme/old bob"]));
        // a team deleted: all of it
        let (_, remove) = access_changes(&repos, &[], &granted);
        assert_eq!(remove, granted);
    }

    #[test]
    fn a_github_remote_names_its_repository() {
        assert_eq!(github_repo("github.com/acme/web"), Some("acme/web"));
        assert_eq!(github_repo("gitlab.com/acme/web"), None);
        assert_eq!(github_repo(""), None);
    }

    #[test]
    fn a_remote_is_named_without_its_credentials() {
        assert_eq!(
            remote_name("https://github.com/acme/web.git"),
            "github.com/acme/web"
        );
        assert_eq!(
            remote_name("https://me:secret@github.com/acme/web"),
            "github.com/acme/web"
        );
        assert_eq!(
            remote_name("git@github.com:acme/web.git"),
            "github.com/acme/web"
        );
        assert_eq!(
            remote_name("ssh://git@host.dev:22/acme/web.git"),
            "host.dev:22/acme/web"
        );
        assert_eq!(remote_name("/Users/me/code/web.git"), "");
        assert_eq!(remote_name("C:\\code\\web"), "");
        assert_eq!(remote_name("file:///Users/me/code/web"), "");
    }

    /// A push of one project deletes what is gone from it, with a gone
    /// prompt's lines, and nothing of another project or of a repository.
    #[test]
    fn a_push_deletes_only_its_own_projects_stale_parts() {
        let has: Vec<String> = [
            "device:d",
            "project:a:d",
            "prompt:a:0000000000001:d-1",
            "detail:d-1",
            "prompt:a:0000000000002:d-2",
            "detail:d-2",
            "pit-batch:a:b1",
            "repo:g1:d",
            "project:other:d",
            "prompt:other:0000000000001:d-9",
            "detail:d-9",
        ]
        .iter()
        .map(|k| k.to_string())
        .collect();
        // prompt 1 and the batch are gone from the project; prompt 2 stays
        let wanted = HashSet::from(["project:a:d", "prompt:a:0000000000002:d-2", "detail:d-2"]);
        assert_eq!(
            gone(has.iter(), &wanted, "a"),
            ["prompt:a:0000000000001:d-1", "detail:d-1", "pit-batch:a:b1"]
        );
    }

    /// A project deleted on the website is forgotten whole, so the next push
    /// sends it again; another project and a repository still there are not.
    #[test]
    fn a_project_deleted_on_the_website_is_sent_again() {
        let sent = || -> BTreeMap<String, String> {
            [
                "device:d",
                "project:a:d",
                "prompt:a:0000000000001:d-1",
                "detail:d-1",
                "pit-batch:a:b1",
                "repo:g1:d",
                "repo:g2:d",
                "project:other:d",
                "prompt:other:0000000000001:d-9",
                "detail:d-9",
            ]
            .iter()
            .map(|k| (k.to_string(), "h".to_string()))
            .collect()
        };
        let set =
            |keys: &[&str]| -> HashSet<String> { keys.iter().map(|k| k.to_string()).collect() };

        // deleted there with its own repository g1; g2 is another project's too
        let mut after = sent();
        forget(
            &mut after,
            "a",
            "d",
            &set(&[]),
            &set(&["repo:g2:d", "repo:g1:x"]),
        );
        assert_eq!(
            after.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "detail:d-9",
                "device:d",
                "project:other:d",
                "prompt:other:0000000000001:d-9",
                "repo:g2:d",
            ]
        );

        // still there: nothing is forgotten
        let mut same = sent();
        forget(
            &mut same,
            "a",
            "d",
            &set(&["project:a:d"]),
            &set(&["repo:g1:d", "repo:g2:d"]),
        );
        assert_eq!(same, sent());
    }

    /// A project with one prompt that changed two files and one made batch,
    /// built into the parts Pithub reads (`docs/api-contract.md`). Nothing
    /// of git's is in them.

    #[test]
    fn a_snapshot_is_built_into_parts() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO batches(id, project_id, title, created_at) VALUES ('b1', 'local', 'Greeting', 5);
             INSERT INTO prompts(id, project_id, text, source, at, folder, branch, commit_sha, batch_id)
               VALUES (7, 'local', 'Add a greeting', 'claude', 1700000000000, '/code/web', 'feat/hi', 'abc1234', 'b1');
             INSERT INTO prompt_usage(prompt_id, model, input, output, cache_read, cache_write, requests)
               VALUES (7, 'claude-opus', 10, 20, 300, 40, 2);
             INSERT INTO changes(prompt_id, project_id, folder, path, before, after)
               VALUES (7, 'local', '/code/web', 'src/hi.ts', NULL, 'export const hi = 1;'),
                      (7, 'local', '/code/web', '/code/web/README.md', 'old', 'new'),
                      (7, 'local', '/code/web', 'gone.ts', 'x', 'y');
             UPDATE changes SET reverted = 1 WHERE path = 'gone.ts';",
        )
        .unwrap();
        let uid = "11111111-2222-3333-4444-555555555555";
        let store = json!({ "projects": [{ "id": "local", "uid": uid, "name": "Web", "folders": ["/code/web"] }] });
        // no repository part: that one asks git for the remote
        let places = Places {
            repos: vec![],
            ids: HashMap::from([(path_key("/code/web"), "g0123".to_string())]),
        };

        let parts = build(&conn, &store, &places, "0123456789abcdef", "local");
        let keys: Vec<&str> = parts.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                &format!("project:{uid}:0123456789abcdef"),
                &format!("prompt:{uid}:1700000000000:01234567-7"),
                &format!("pit-batch:{uid}:b1"),
                "detail:01234567-7",
            ]
        );
        // the prompt was typed on a branch, at a commit: neither goes
        for part in &parts {
            if let Body::Ready(body) = &part.body {
                for word in ["branch", "commit", "feat/hi", "abc1234"] {
                    assert!(!body.contains(word), "{word} in {body}");
                }
            }
        }
        let body = |i: usize| match &parts[i].body {
            Body::Ready(body) => serde_json::from_str::<Value>(body).unwrap(),
            Body::Detail(prompt) => serde_json::from_str(&detail(&conn, prompt)).unwrap(),
        };
        assert_eq!(
            body(0),
            json!({ "id": uid, "name": "Web", "since": 0, "repoIds": ["g0123"], "prompts": 1 })
        );
        assert_eq!(
            body(1),
            json!({
                "id": "01234567-7",
                "projectId": uid,
                "source": "claude",
                "text": "Add a greeting",
                "at": 1700000000000i64,
                "usage": [{ "model": "claude-opus", "input": 10, "output": 20, "cached": 340, "requests": 2 }],
                "changes": [{
                    "repoId": "g0123",
                    "files": [
                        { "path": "src/hi.ts", "status": "added", "additions": 1, "deletions": 0 },
                        { "path": "README.md", "status": "modified", "additions": 1, "deletions": 1 },
                    ],
                }],
            })
        );
        let mut batch = body(2);
        // when it was pushed is the clock's, and not part of what marks it changed
        assert!(batch["pushedAt"].as_i64().unwrap() > 0);
        batch.as_object_mut().unwrap().remove("pushedAt");
        assert_eq!(
            batch,
            json!({
                "id": "b1", "projectId": uid, "device": "0123456789abcdef", "title": "Greeting",
                "createdAt": 5, "promptIds": ["01234567-7"],
            })
        );
        assert_eq!(parts[2].hash, hash(&batch.to_string()));
        assert_eq!(
            body(3),
            json!({
                "text": "Add a greeting",
                "files": [
                    { "repoId": "g0123", "path": "src/hi.ts", "patch": "@@ -0 +1 @@\n+export const hi = 1;" },
                    { "repoId": "g0123", "path": "README.md", "patch": "@@ -1 +1 @@\n-old\n+new" },
                ],
            })
        );
    }
}
