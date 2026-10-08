//! Share this device's AI tool usage with the user's OpenPrompt account, so
//! openprompt.tech shows it - and, on a team plan, so does the team owner's.
//!
//! What leaves the machine is the Usage tab's numbers and nothing under them:
//! per project, local day, repository, branch and tool - prompts, tokens,
//! lines, commits. Never a prompt, a file name or a line of code; the project's
//! name, its repositories' folder names (never their paths) and branch names
//! are the only words. Off with Settings → App (`usageSync`).
//!
//! Projects and repositories go by their account-wide ids (`identity.rs`): a
//! project's `uid`, the same on every device that holds it, and a repository
//! id from git history. With them goes what the account's other devices match
//! against - each project's name, uid and repositories (`projects`), the
//! registry `identity::registry` reads back.
//!
//! Usage can start over ([`reset`], or the whole account on the website):
//! only prompts captured from then on count (`usage::counted_from`), and what
//! was synced before is deleted there. Each sync says which reset it counts
//! from; a website whose account was reset since answers with that instant
//! instead of storing anything, and the sync starts over under it.
//!
//! It syncs when something it reports changes - a prompt captured, its tokens,
//! its files, a project, a commit ([`changed`]) - once that burst goes quiet.
//! Nothing runs on a timer. Each project-day is hashed and only changed ones
//! are sent, in base64 batches under the desktop routes' WAF body cap
//! (`POST /api/desktop/usage`). A day whose prompts were deleted here is sent
//! empty, which removes it there.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::paths::{app_data_dir, log_line};
use crate::store::{now_ms, read_store};

/// A burst of changes (one agent turn) is one sync: this long after the last.
const QUIET_MS: u64 = 5_000;
/// …or this long after the first, for a turn that keeps going.
const MAX_WAIT_MS: u64 = 30_000;
/// A sync that failed is tried once more after this; after that, on the next change.
const RETRY_MS: u64 = 60_000;
/// The desktop routes' WAF body cap is 8 000 bytes; stay clear of it.
const BODY_CAP: usize = 7_600;
/// Days the website keeps (lib/tool-usage.ts `USAGE_RETENTION_DAYS`).
const RETENTION_DAYS: i64 = 395;
/// Every project is sent again this often, changed or not, well inside the
/// website's retention of what a device lists.
const PROJECTS_REFRESH_MS: u64 = 30 * 86_400_000;

const ROUTE: &str = "/api/desktop/usage";
/// Deletes everything this device synced (`{ deviceId }`).
const RESET_ROUTE: &str = "/api/desktop/usage/reset";

fn state_path() -> PathBuf {
    app_data_dir().join("usage-sync.json")
}

fn device_path() -> PathBuf {
    app_data_dir().join("device-id")
}

/// What was last sent, so the next sync sends only what changed.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct State {
    /// The account the hashes were sent to; another account starts over.
    sub: String,
    /// `project\u{0}day` → hash of the entry the server has.
    days: BTreeMap<String, String>,
    branches: String,
    /// Project uid → hash of the project the server lists for this device.
    projects: BTreeMap<String, String>,
    /// When every project was last sent, changed or not: the server's copy
    /// of one that never changes would otherwise age out.
    projects_at: u64,
    /// This device's usage was reset while the website could not be told:
    /// what it holds from here is deleted on the next sync that reaches it.
    reset_pending: bool,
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
    if let Ok(s) = std::fs::read_to_string(device_path()) {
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
    let _ = std::fs::write(device_path(), &id);
    id
}

/// Whether the user lets usage sync (missing = on).
pub fn enabled() -> bool {
    read_store()["settings"]["usageSync"].as_bool() != Some(false)
}

pub fn set_enabled(on: bool) -> Result<(), String> {
    crate::store::update(|store| {
        store["settings"]["usageSync"] = json!(on);
        Ok(())
    })
}

/// One sync at a time: the worker and "Sync now" must not interleave their writes.
static RUNNING: Mutex<()> = Mutex::new(());

/// The burst of changes waiting to be synced: when it started and last moved.
#[derive(Default)]
struct Burst {
    first: Option<u64>,
    last: u64,
}

static BURST: Mutex<Burst> = Mutex::new(Burst {
    first: None,
    last: 0,
});
static WAKE: Condvar = Condvar::new();

/// Something the website shows changed on this device. Cheap - it only wakes
/// the sync worker, which waits for the burst to go quiet and then syncs.
pub fn changed() {
    let mut b = BURST.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_ms();
    b.first.get_or_insert(now);
    b.last = now;
    WAKE.notify_one();
}

/// When a waiting burst is due: quiet for [`QUIET_MS`], or [`MAX_WAIT_MS`] old.
fn due(b: &Burst) -> Option<u64> {
    b.first
        .map(|first| (b.last + QUIET_MS).min(first + MAX_WAIT_MS))
}

/// Sync on each burst of changes while the app runs, including in the tray.
/// It starts with one: whatever changed while the app was closed.
pub fn spawn() {
    changed();
    std::thread::spawn(|| {
        let mut retry_at: Option<u64> = None;
        loop {
            let mut b = BURST.lock().unwrap_or_else(|e| e.into_inner());
            let retrying = loop {
                let now = now_ms();
                let (at, retrying) = match due(&b) {
                    Some(at) => (Some(at), false),
                    None => (retry_at, true),
                };
                match at {
                    Some(at) if now >= at => break retrying,
                    Some(at) => {
                        b = WAKE
                            .wait_timeout(b, Duration::from_millis(at - now))
                            .unwrap_or_else(|e| e.into_inner())
                            .0
                    }
                    None => b = WAKE.wait(b).unwrap_or_else(|e| e.into_inner()),
                }
            };
            b.first = None;
            drop(b);
            retry_at = None;
            if !enabled() || crate::auth::id_token().is_none() {
                continue;
            }
            if let Err(e) = sync() {
                log_line(&format!("usage sync: {e}"));
                if !retrying {
                    retry_at = Some(now_ms() + RETRY_MS);
                }
            }
        }
    });
}

/// What Settings shows.
pub fn status() -> Value {
    let st = load_state();
    json!({
        "enabled": enabled(),
        "signedIn": crate::auth::status()["signedIn"] == true,
        "lastSyncAt": (st.last_sync_at > 0).then_some(st.last_sync_at),
        "lastError": st.last_error,
        "days": st.days.len(),
        // usage counts from here on; null if it never started over
        "countedFrom": Some(crate::usage::counted_from()).filter(|at| *at > 0),
        "resetPending": st.reset_pending,
    })
}

/// Build the report and send the days that differ from what the website has.
pub fn sync() -> Result<Value, String> {
    let _one = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    let sub = crate::auth::status()["sub"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if sub.is_empty() || crate::auth::id_token().is_none() {
        return Err("Sign in to OpenPrompt to sync usage.".into());
    }
    let mut st = load_state();
    if st.sub != sub {
        // Another account: nothing it has was sent by this device yet. A reset
        // still waiting to reach the website is this device's, whoever signs in.
        st = State {
            sub,
            reset_pending: st.reset_pending,
            ..State::default()
        };
    }
    let result = run(&mut st);
    st.last_sync_at = now_ms();
    st.last_error = result.as_ref().err().cloned();
    save_state(&st);
    if result.is_ok() {
        // what the other devices published may be this device's projects too
        crate::identity::reconcile();
    }
    result.map(|()| status())
}

/// One sync, with [`RUNNING`] held.
fn run(st: &mut State) -> Result<(), String> {
    if st.reset_pending {
        // A reset the website could not be told of: its copy goes now, and
        // whatever was sent since goes again. Not reachable yet, the sync
        // carries on and the next one tries again.
        match clear_web() {
            Ok(()) => {
                st.reset_pending = false;
                forget_sent(st);
                save_state(st);
            }
            Err(e) => log_line(&format!("usage sync: reset still waiting: {e}")),
        }
    }
    // a folder that became a repository since, or a project from before uids
    crate::identity::ensure_all();
    let conn = crate::db::open()?;
    // Once more at most, under the account's reset, when the website says
    // there was one this device has not counted from yet.
    for _ in 0..2 {
        let built = build(&conn);
        let plan = plan(st, &built, now_ms());
        let device = json!({
            "os": std::env::consts::OS,
            "appVersion": env!("CARGO_PKG_VERSION"),
            // the website refuses usage from before its account's last reset
            "resetAt": crate::usage::counted_from(),
        });
        match send(&device_id(), &device, &plan, st) {
            Ok(()) => return Ok(()),
            Err(Halt::Failed(e)) => return Err(e),
            Err(Halt::Reset(at)) => {
                log_line("usage sync: the account's usage was reset on the website");
                crate::usage::count_from(at as i64)?;
                // it deleted everything: none of it came from here any more
                forget_sent(st);
                save_state(st);
            }
        }
    }
    Err("openprompt.tech asked again to start over. Try Sync now in a minute.".into())
}

/// Forget the days and branch states the website had from here: after a
/// reset it has none. Its listing of the projects is not usage, and stays.
fn forget_sent(st: &mut State) {
    st.days.clear();
    st.branches.clear();
}

/// Delete everything this device synced from the website.
fn clear_web() -> Result<(), String> {
    crate::hosted::post(RESET_ROUTE, &json!({ "deviceId": device_id() }))
        .map(|_| ())
        .map_err(|e| {
            if e.starts_with("HTTP 404") {
                "openprompt.tech cannot reset usage yet.".to_string()
            } else {
                e
            }
        })
}

/// Start over on this device: count usage from now, in the Usage tab and in
/// what syncs, and delete what this device synced to openprompt.tech. The
/// prompts stay. Signed out, or with the website out of reach, the local
/// reset happens now and the website's copy goes on the next sync that
/// reaches it; a website that answers no (a team rule) changes nothing.
pub fn reset() -> Result<Value, String> {
    let one = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    let pending = match crate::auth::id_token() {
        None => true,
        Some(_) => match clear_web() {
            Ok(()) => false,
            Err(e) if e.starts_with("Couldn't reach") => true,
            Err(e) => return Err(e),
        },
    };
    crate::usage::count_from(now_ms() as i64)?;
    let mut st = load_state();
    forget_sent(&mut st);
    st.reset_pending = pending;
    st.last_error = None;
    save_state(&st);
    drop(one);
    // today's prompts since the reset, if any
    changed();
    Ok(status())
}

/// Why a sync stopped.
enum Halt {
    /// The account's usage was reset on openprompt.tech at this instant (epoch
    /// ms), and this device was still counting from before it: the website
    /// stored nothing, and wants it again under the reset.
    Reset(u64),
    Failed(String),
}

impl From<String> for Halt {
    fn from(e: String) -> Self {
        Halt::Failed(e)
    }
}

/// Everything this device would tell the website, keyed like the state.
struct Built {
    days: BTreeMap<String, Value>,
    /// Git state of each branch a prompt was on, with its last active day.
    branches: Vec<(String, Value)>,
    /// Project uid → its name and repositories, which the account's other
    /// devices match their projects against.
    projects: BTreeMap<String, Value>,
}

impl Built {
    fn new() -> Self {
        Built {
            days: BTreeMap::new(),
            branches: vec![],
            projects: BTreeMap::new(),
        }
    }
}

/// Local calendar day of an epoch-ms instant.
fn local_day(at: i64) -> Option<String> {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(at)
        .single()
        .map(|d| d.format("%Y-%m-%d").to_string())
}

#[derive(Default)]
struct Cell {
    prompts: u64,
    tallied: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    requests: u64,
    added: u64,
    removed: u64,
    changed: u64,
    committed: u64,
    reverted: u64,
    commits: BTreeSet<String>,
    models: BTreeMap<String, (u64, u64)>,
}

impl Cell {
    fn add(&mut self, p: &Value) {
        let n = |k: &str| p[k].as_u64().unwrap_or(0);
        self.prompts += 1;
        if p["tallied"] == true {
            self.tallied += 1;
        }
        self.input += n("input");
        self.output += n("output");
        self.cache_read += n("cacheRead");
        self.cache_write += n("cacheWrite");
        self.requests += n("requests");
        let mut kept = false;
        for f in p["files"].as_array().into_iter().flatten() {
            if f[4].as_u64() == Some(1) {
                self.reverted += 1;
                continue;
            }
            kept = true;
            self.added += f[2].as_u64().unwrap_or(0);
            self.removed += f[3].as_u64().unwrap_or(0);
        }
        if kept {
            self.changed += 1;
            if let Some(c) = p["commit"].as_str() {
                self.committed += 1;
                self.commits.insert(c.chars().take(12).collect());
            }
        }
        if let Some(m) = p["model"].as_str().filter(|m| !m.is_empty()) {
            let e = self.models.entry(m.to_string()).or_default();
            e.0 += n("input") + n("output") + n("cacheRead") + n("cacheWrite");
            e.1 += n("requests");
        }
    }

    fn to_json(&self, repo: &Repo, branch: &Option<String>, tool: &str) -> Value {
        json!({
            "repo": repo.0,
            "repoId": repo.1,
            "branch": branch,
            "tool": tool,
            "prompts": self.prompts,
            "tallied": self.tallied,
            "input": self.input,
            "output": self.output,
            "cacheRead": self.cache_read,
            "cacheWrite": self.cache_write,
            "requests": self.requests,
            "added": self.added,
            "removed": self.removed,
            "changed": self.changed,
            "committed": self.committed,
            "reverted": self.reverted,
            "commits": self.commits,
            "models": self.models.iter().map(|(k, (t, r))| (k.clone(), json!([t, r]))).collect::<serde_json::Map<_, _>>(),
        })
    }
}

/// The tools the website knows by name; anything else it files as "other".
fn tool_of(source: &str) -> &str {
    match source {
        "claude" | "cursor" | "codex" | "vscode" | "antigravity" | "agent" => source,
        _ => "other",
    }
}

fn day_key(project: &str, day: &str) -> String {
    format!("{project}\u{0}{day}")
}

/// A repository as the website knows it: its folder name and its id.
type Repo = (Option<String>, Option<String>);

/// The repository of the report's folder at `folder`: its folder name -
/// `openprompt-web`, never the path it sits at - and, for one of the project's
/// own folders, the id `ids` gives it. Both None for a prompt in no folder.
fn repo_at(report: &Value, folder: &Value, ids: &HashMap<String, String>) -> Repo {
    let Some(path) = folder
        .as_u64()
        .and_then(|i| report["folders"].get(i as usize))
        .and_then(Value::as_str)
    else {
        return (None, None);
    };
    let name = path
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .map(str::to_string);
    (name, ids.get(path).cloned())
}

/// One project's report as project-days of repository × branch × tool cells,
/// and the git state of the branches its prompts were on, repository by
/// repository: `main` in two repos of one project is two branches. `uid` is
/// the project's account-wide id; `ids` its folders' repository ids.
fn fold_report(
    report: &Value,
    uid: &str,
    name: &str,
    ids: &HashMap<String, String>,
    since: &str,
    out: &mut Built,
) {
    type Key = (String, Repo, Option<String>, String);
    let mut cells: BTreeMap<Key, Cell> = BTreeMap::new();
    // (repo, branch) → last day a prompt was on it
    let mut used: BTreeMap<(Repo, String), String> = BTreeMap::new();
    for p in report["prompts"].as_array().into_iter().flatten() {
        let Some(day) = p["at"].as_i64().and_then(local_day) else {
            continue;
        };
        if day.as_str() < since {
            continue;
        }
        let repo = repo_at(report, &p["folder"], ids);
        let branch = p["branch"].as_str().map(str::to_string);
        if let Some(b) = &branch {
            let last = used.entry((repo.clone(), b.clone())).or_default();
            if day > *last {
                *last = day.clone();
            }
        }
        let tool = tool_of(p["source"].as_str().unwrap_or("")).to_string();
        cells.entry((day, repo, branch, tool)).or_default().add(p);
    }
    let mut days: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for ((day, repo, branch, tool), cell) in &cells {
        days.entry(day.clone())
            .or_default()
            .push(cell.to_json(repo, branch, tool));
    }
    for (day, list) in days {
        out.days.insert(
            day_key(uid, &day),
            json!({ "day": day, "project": uid, "projectName": name, "cells": list }),
        );
    }

    // Where those branches stand, each in its own repository.
    let mut states: BTreeMap<(Repo, String), Value> = BTreeMap::new();
    for repo in report["repos"].as_array().into_iter().flatten() {
        let at = repo_at(report, &repo["folder"], ids);
        for b in repo["branches"].as_array().into_iter().flatten() {
            let Some(bn) = b["name"].as_str() else {
                continue;
            };
            let key = (at.clone(), bn.to_string());
            if !used.contains_key(&key) {
                continue;
            }
            let s = states.entry(key).or_insert_with(|| {
                json!({ "project": uid, "repo": at.0, "repoId": at.1, "name": bn, "current": false,
                        "default": false, "merged": false, "exists": true, "commits": 0 })
            });
            for k in ["current", "default", "merged"] {
                if b[k] == true {
                    s[k] = json!(true);
                }
            }
            s["commits"] =
                json!(s["commits"].as_u64().unwrap_or(0) + b["commits"].as_u64().unwrap_or(0));
        }
    }
    for (repo, bn) in used.keys() {
        states.entry((repo.clone(), bn.clone())).or_insert_with(|| {
            // on a prompt, in no repo now: deleted (or merged and deleted)
            json!({ "project": uid, "repo": repo.0, "repoId": repo.1, "name": bn, "exists": false })
        });
    }
    out.branches
        .extend(states.into_iter().map(|(key, s)| (used[&key].clone(), s)));
}

/// What the account's other devices match a project against: its uid, name,
/// when the uid was made, and each folder's repository - folder name and id.
fn manifest(p: &Value, uid: &str, name: &str, folders: &[String]) -> Value {
    let repos: Vec<Value> = folders
        .iter()
        .filter_map(|f| {
            let id = p["repos"][f.as_str()].as_str()?;
            Some(json!({ "id": id, "name": crate::identity::folder_name(f) }))
        })
        .collect();
    let since = p["uidAt"]
        .as_u64()
        .or_else(|| p["createdAt"].as_u64())
        .unwrap_or(0);
    json!({ "id": uid, "name": name, "since": since, "repos": repos })
}

fn build(conn: &rusqlite::Connection) -> Built {
    let since = local_day(now_ms() as i64 - RETENTION_DAYS * 86_400_000).unwrap_or_default();
    let mut out = Built::new();
    let store = read_store();
    for p in store["projects"].as_array().into_iter().flatten() {
        let Some(id) = p["id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        // its account-wide id; the local one only if it somehow has none yet
        let uid = p["uid"]
            .as_str()
            .filter(|u| crate::identity::is_uid(u))
            .unwrap_or(id);
        let name = p["name"].as_str().unwrap_or(id);
        let ids: HashMap<String, String> = p["repos"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(f, v)| Some((f.clone(), v.as_str()?.to_string())))
            .collect();
        let report = crate::usage::report(conn, id);
        fold_report(&report, uid, name, &ids, &since, &mut out);
        if crate::identity::is_uid(uid) {
            let folders = crate::store::project_folders(&store, id);
            out.projects
                .insert(uid.to_string(), manifest(p, uid, name, &folders));
        }
    }
    // most recently worked on first, so a trim to fit keeps what matters
    out.branches.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

fn hash(v: &Value) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(v.to_string().as_bytes());
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// What the next sync sends: changed project-days, emptied ones, and the
/// branch states when they moved; changed projects and ones gone.
struct Plan {
    /// (state key, entry, hash) - an emptied day has an empty hash.
    days: Vec<(String, Value, String)>,
    branches: Option<(Vec<Value>, String)>,
    /// (uid, project, hash) - a project gone from here has an empty hash.
    projects: Vec<(String, Value, String)>,
    /// Every project is in `projects`, for the periodic refresh.
    refresh: bool,
}

fn plan(st: &State, built: &Built, now: u64) -> Plan {
    let mut days = vec![];
    for (key, entry) in &built.days {
        let h = hash(entry);
        if st.days.get(key) != Some(&h) {
            days.push((key.clone(), entry.clone(), h));
        }
    }
    for key in st.days.keys() {
        if built.days.contains_key(key) {
            continue;
        }
        // Gone here - deleted prompts or project, or a project that took
        // another uid - so it goes there too.
        if let Some((project, day)) = key.split_once('\u{0}') {
            days.push((
                key.clone(),
                json!({ "day": day, "project": project, "cells": [] }),
                String::new(),
            ));
        }
    }
    // A day under a new uid and the emptying of the same day under the old
    // one go side by side, so they share a request: mid-way through re-sending
    // a project, the website never counts a day twice. Newest days first.
    days.sort_by(|a, b| {
        b.1["day"]
            .as_str()
            .cmp(&a.1["day"].as_str())
            .then_with(|| a.0.cmp(&b.0))
    });
    let list: Vec<Value> = built.branches.iter().map(|(_, s)| s.clone()).collect();
    let bh = hash(&json!(list));
    let branches = (bh != st.branches).then_some((list, bh));

    let refresh = now.saturating_sub(st.projects_at) >= PROJECTS_REFRESH_MS;
    let mut projects = vec![];
    for (uid, m) in &built.projects {
        let h = hash(m);
        if refresh || st.projects.get(uid) != Some(&h) {
            projects.push((uid.clone(), m.clone(), h));
        }
    }
    for uid in st.projects.keys() {
        if !built.projects.contains_key(uid) {
            projects.push((
                uid.clone(),
                json!({ "id": uid, "gone": true }),
                String::new(),
            ));
        }
    }
    Plan {
        days,
        branches,
        projects,
        refresh,
    }
}

/// The request body for these entries, base64-wrapped as the WAF needs.
fn body_of(device_id: &str, device: &Value, days: &[Value], projects: &[Value]) -> Value {
    let mut inner = json!({ "deviceId": device_id, "device": device, "days": days });
    if !projects.is_empty() {
        inner["projects"] = json!(projects);
    }
    json!({ "usage64": crate::hosted::b64(inner.to_string().as_bytes()) })
}

fn body(device_id: &str, device: &Value, days: &[Value]) -> Value {
    body_of(device_id, device, days, &[])
}

fn body_len(device_id: &str, device: &Value, days: &[Value]) -> usize {
    body(device_id, device, days).to_string().len()
}

/// A project-day too big for one request, made to fit: its quietest branches
/// fold into one row per tool until it does. Totals are kept exactly.
fn fit(device_id: &str, device: &Value, mut entry: Value) -> Value {
    for _ in 0..64 {
        if body_len(device_id, device, std::slice::from_ref(&entry)) <= BODY_CAP {
            break;
        }
        let Some(cells) = entry["cells"].as_array_mut() else {
            break;
        };
        // the named branch (of its repo) with the fewest prompts
        let quietest = cells
            .iter()
            .filter(|c| c["branch"].is_string() && c["branch"] != "(other branches)")
            .min_by_key(|c| c["prompts"].as_u64().unwrap_or(0))
            .map(|c| (c["repo"].clone(), c["repoId"].clone(), c["branch"].clone()));
        let Some((quiet_repo, quiet_id, quiet_branch)) = quietest else {
            // one branch and still too big: its per-commit and per-model detail goes
            for c in cells.iter_mut() {
                c["commits"] = json!([]);
                c["models"] = json!({});
            }
            continue;
        };
        let mut folded: HashMap<String, Value> = HashMap::new();
        cells.retain(|c| {
            if (c["repo"] == quiet_repo && c["repoId"] == quiet_id && c["branch"] == quiet_branch)
                || c["branch"] == "(other branches)"
            {
                let tool = c["tool"].as_str().unwrap_or("other").to_string();
                // folded rows span repos, so they belong to none
                let f = folded.entry(tool.clone()).or_insert_with(|| {
                    json!({ "repo": null, "repoId": null, "branch": "(other branches)", "tool": tool, "commits": [], "models": {} })
                });
                for k in [
                    "prompts", "tallied", "input", "output", "cacheRead", "cacheWrite",
                    "requests", "added", "removed", "changed", "committed", "reverted",
                ] {
                    f[k] = json!(f[k].as_u64().unwrap_or(0) + c[k].as_u64().unwrap_or(0));
                }
                false
            } else {
                true
            }
        });
        cells.extend(folded.into_values());
    }
    entry
}

/// Pack entries into bodies under the cap, in order. `len` is the size of a
/// body holding these entries.
fn pack(
    entries: Vec<(String, Value, String)>,
    len: impl Fn(&[Value]) -> usize,
) -> Vec<Vec<(String, Value, String)>> {
    let mut out: Vec<Vec<(String, Value, String)>> = vec![];
    let mut cur: Vec<(String, Value, String)> = vec![];
    let mut cur_vals: Vec<Value> = vec![];
    for (key, entry, h) in entries {
        cur_vals.push(entry.clone());
        if !cur.is_empty() && len(&cur_vals) > BODY_CAP {
            out.push(std::mem::take(&mut cur));
            cur_vals = vec![entry.clone()];
        }
        cur.push((key, entry, h));
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Project-days in bodies under the cap, each made to fit first.
fn batches(
    device_id: &str,
    device: &Value,
    days: Vec<(String, Value, String)>,
) -> Vec<Vec<(String, Value, String)>> {
    let fitted = days
        .into_iter()
        .map(|(k, e, h)| (k, fit(device_id, device, e), h))
        .collect();
    pack(fitted, |d| body_len(device_id, device, d))
}

fn send(device_id: &str, device: &Value, plan: &Plan, st: &mut State) -> Result<(), Halt> {
    // Projects first: they are what another device of the account is waiting
    // to match against, and they are small.
    let projects = pack(plan.projects.clone(), |p| {
        body_of(device_id, device, &[], p).to_string().len()
    });
    let mut listed = true;
    for batch in projects {
        let list: Vec<Value> = batch.iter().map(|(_, p, _)| p.clone()).collect();
        let v = post(&body_of(device_id, device, &[], &list))?;
        // A website from before the registry takes the body and ignores them:
        // keep them pending until one says it stored them.
        if !v["projects"].is_u64() {
            listed = false;
            continue;
        }
        for (uid, _, h) in batch {
            if h.is_empty() {
                st.projects.remove(&uid);
            } else {
                st.projects.insert(uid, h);
            }
        }
        save_state(st);
    }
    if plan.refresh && listed {
        st.projects_at = now_ms();
    }
    // Branch states on their own: they size independently of the days.
    if let Some((branches, h)) = &plan.branches {
        let mut dev = device.clone();
        let mut list = branches.clone();
        // newest first, so what a trim drops is the longest-idle
        while !list.is_empty() {
            dev["branches"] = json!(list);
            if body_len(device_id, &dev, &[]) <= BODY_CAP {
                break;
            }
            list.truncate(list.len() * 3 / 4);
        }
        post(&body(device_id, &dev, &[]))?;
        st.branches = h.clone();
    }
    let total = plan.days.len();
    let mut sent = 0;
    for batch in batches(device_id, device, plan.days.clone()) {
        let days: Vec<Value> = batch.iter().map(|(_, e, _)| e.clone()).collect();
        post(&body(device_id, device, &days))?;
        for (key, _, h) in batch {
            if h.is_empty() {
                st.days.remove(&key);
            } else {
                st.days.insert(key, h);
            }
        }
        sent += days.len();
        // what went is kept even if a later batch fails
        save_state(st);
    }
    if total > 0 {
        log_line(&format!("usage sync: {sent} project-days sent"));
    }
    Ok(())
}

fn post(body: &Value) -> Result<Value, Halt> {
    let v = crate::hosted::post(ROUTE, body).map_err(|e| {
        // a site without the route answers with its HTML 404 page
        if e.starts_with("HTTP 404") {
            "openprompt.tech does not accept usage syncs yet.".to_string()
        } else {
            e
        }
    })?;
    if let Some(at) = v["reset"].as_u64() {
        return Err(Halt::Reset(at));
    }
    if v["ok"] == false {
        let failed = v["failed"].as_u64().unwrap_or(0);
        return Err(Halt::Failed(
            match v["reason"].as_str().filter(|r| !r.is_empty()) {
                Some(why) => format!("The website did not save {failed} of the days: {why}"),
                None => format!("The website did not save {failed} of the days."),
            },
        ));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One agent turn is one sync: due once it goes quiet, or once it has run long.
    #[test]
    fn a_burst_is_due_when_quiet_or_old() {
        assert_eq!(due(&Burst::default()), None, "nothing changed");
        let b = Burst {
            first: Some(1_000),
            last: 3_000,
        };
        assert_eq!(due(&b), Some(3_000 + QUIET_MS));
        let busy = Burst {
            first: Some(1_000),
            last: 1_000 + MAX_WAIT_MS,
        };
        assert_eq!(
            due(&busy),
            Some(1_000 + MAX_WAIT_MS),
            "a long turn still syncs"
        );
    }

    fn prompt(
        at: i64,
        source: &str,
        branch: Option<&str>,
        files: Value,
        commit: Option<&str>,
    ) -> Value {
        json!({
            "id": "1", "source": source, "at": at, "text": "secret prompt text",
            "branch": branch, "folder": 0, "head": null, "model": "claude-opus-5-5",
            "input": 10, "output": 20, "cacheRead": 100, "cacheWrite": 5, "requests": 2,
            "tallied": source == "claude", "files": files, "commit": commit,
        })
    }

    fn noon(y: i32, m: u32, d: u32) -> i64 {
        use chrono::TimeZone;
        chrono::Local
            .with_ymd_and_hms(y, m, d, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp_millis()
    }

    fn report() -> Value {
        json!({
            "folders": ["/w/app"], "paths": ["src/a.ts", "src/b.ts"],
            "prompts": [
                prompt(noon(2026, 9, 24), "claude", Some("feature/x"), json!([[0, 0, 10, 2, 0], [1, 0, 5, 5, 1]]), Some("aaaaaaaaaaaaaaaaaaaa")),
                prompt(noon(2026, 9, 24), "claude", Some("feature/x"), json!([]), None),
                prompt(noon(2026, 9, 24), "cursor", Some("feature/x"), json!([[0, 0, 1, 0, 0]]), None),
                prompt(noon(2026, 9, 25), "claude", None, json!([]), None),
                prompt(noon(2020, 1, 1), "claude", Some("main"), json!([]), None),
            ],
            "repos": [{ "folder": 0, "isRepo": true, "branches": [
                { "name": "feature/x", "current": true, "default": false, "merged": false, "commits": 3 },
                { "name": "main", "current": false, "default": true, "merged": false, "commits": 9 },
                { "name": "unused", "current": false, "default": false, "merged": true, "commits": 1 },
            ] }],
            "commits": {},
        })
    }

    /// The repository id `/w/app` has, as `identity::git_repo_id` would give it.
    const APP: &str = "g0123456789abcdef0123";

    fn ids(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(f, id)| (f.to_string(), id.to_string()))
            .collect()
    }

    fn built() -> Built {
        let mut out = Built::new();
        let ids = ids(&[("/w/app", APP)]);
        fold_report(&report(), "p1", "Openprompt", &ids, "2026-01-01", &mut out);
        out
    }

    /// Per project-day, one cell per branch and tool; the prompt text never leaves.
    #[test]
    fn a_report_folds_into_project_days_of_branch_and_tool_cells() {
        let b = built();
        assert_eq!(b.days.len(), 2, "the 2020 prompt is past retention");
        let day = &b.days[&day_key("p1", "2026-09-24")];
        assert_eq!(day["projectName"], "Openprompt");
        let cells = day["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 2, "feature/x × claude, feature/x × cursor");
        let claude = cells.iter().find(|c| c["tool"] == "claude").unwrap();
        assert_eq!(claude["repo"], "app", "the repo's folder name");
        assert_eq!(claude["repoId"], APP, "and its account-wide id");
        assert_eq!(claude["prompts"], 2);
        assert_eq!(claude["tallied"], 2);
        assert_eq!(
            (claude["added"].as_u64(), claude["removed"].as_u64()),
            (Some(10), Some(2))
        );
        assert_eq!(claude["reverted"], 1);
        assert_eq!(claude["changed"], 1);
        assert_eq!(claude["committed"], 1);
        assert_eq!(
            claude["commits"],
            json!(["aaaaaaaaaaaa"]),
            "short hashes only"
        );
        assert_eq!(claude["models"]["claude-opus-5-5"], json!([270, 4]));
        let cursor = cells.iter().find(|c| c["tool"] == "cursor").unwrap();
        assert_eq!(
            (cursor["tallied"].as_u64(), cursor["changed"].as_u64()),
            (Some(0), Some(1))
        );
        let next = &b.days[&day_key("p1", "2026-09-25")];
        assert_eq!(
            next["cells"][0]["branch"],
            Value::Null,
            "no branch outside git"
        );

        let everything = json!({ "days": b.days, "branches": b.branches }).to_string();
        assert!(!everything.contains("secret prompt text"));
        assert!(!everything.contains("src/a.ts"), "no file names");
        assert!(!everything.contains("/w/app"), "never the folder's path");

        // git state only for branches a prompt was on
        let names: Vec<&str> = b
            .branches
            .iter()
            .map(|(_, s)| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["feature/x"]);
        assert_eq!(b.branches[0].0, "2026-09-24", "with its last active day");
        assert_eq!(b.branches[0].1["current"], true);
        assert_eq!(b.branches[0].1["commits"], 3);
        assert_eq!(b.branches[0].1["repo"], "app");
        assert_eq!(b.branches[0].1["repoId"], APP);
    }

    /// `main` in two repos of one project is two branches, each with its own git state.
    #[test]
    fn the_same_branch_in_two_repos_stays_two() {
        let mut front = prompt(noon(2026, 9, 24), "claude", Some("main"), json!([]), None);
        let mut ota = prompt(noon(2026, 9, 24), "claude", Some("main"), json!([]), None);
        front["folder"] = json!(0);
        ota["folder"] = json!(1);
        let rep = json!({
            "folders": ["C:\\work\\frontend", "/home/me/work/ota/"],
            "prompts": [front, ota],
            "repos": [
                { "folder": 0, "isRepo": true, "branches": [
                    { "name": "main", "current": true, "default": true, "merged": false, "commits": 2 },
                ] },
                { "folder": 1, "isRepo": true, "branches": [
                    { "name": "main", "current": false, "default": true, "merged": false, "commits": 5 },
                ] },
            ],
        });
        let mut out = Built::new();
        fold_report(
            &rep,
            "p1",
            "Clavda",
            &HashMap::new(),
            "2026-01-01",
            &mut out,
        );
        let day = &out.days[&day_key("p1", "2026-09-24")];
        let repos: Vec<&str> = day["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["repo"].as_str().unwrap())
            .collect();
        assert_eq!(repos, ["frontend", "ota"]);
        let states: Vec<(&str, bool, u64)> = out
            .branches
            .iter()
            .map(|(_, s)| {
                (
                    s["repo"].as_str().unwrap(),
                    s["current"] == true,
                    s["commits"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(states, [("frontend", true, 2), ("ota", false, 5)]);
    }

    /// Two folders that share a name are two repositories when their ids differ
    /// - `api` at work and `api` at home - and their branches stay apart too.
    #[test]
    fn folders_with_one_name_stay_two_repositories() {
        let mut a = prompt(noon(2026, 9, 24), "claude", Some("main"), json!([]), None);
        let mut b = prompt(noon(2026, 9, 24), "claude", Some("main"), json!([]), None);
        a["folder"] = json!(0);
        b["folder"] = json!(1);
        let rep = json!({
            "folders": ["/work/api", "/home/api"],
            "prompts": [a, b],
            "repos": [
                { "folder": 0, "branches": [{ "name": "main", "current": true, "commits": 1 }] },
                { "folder": 1, "branches": [{ "name": "main", "current": false, "commits": 4 }] },
            ],
        });
        let mut out = Built::new();
        let ids = ids(&[("/work/api", "g1111111111111111111a"), ("/home/api", APP)]);
        fold_report(&rep, "p1", "Clavda", &ids, "2026-01-01", &mut out);
        let cells = out.days[&day_key("p1", "2026-09-24")]["cells"].clone();
        assert_eq!(cells.as_array().unwrap().len(), 2, "one cell each");
        assert_eq!(out.branches.len(), 2, "main of each");
        let commits: Vec<u64> = out
            .branches
            .iter()
            .map(|(_, s)| s["commits"].as_u64().unwrap())
            .collect();
        assert!(commits.contains(&1) && commits.contains(&4));
    }

    const NOW: u64 = 1_790_000_000_000;

    /// What other devices match against: uid, name, the uid's age, and each
    /// folder's name and id - never a path.
    #[test]
    fn a_project_lists_its_repositories_by_name_and_id() {
        let p = json!({
            "id": "1727000000000", "uid": "11111111-1111-4111-8111-111111111111",
            "uidAt": 42, "name": "Clavda",
            "repos": { r"C:\w\clavda-frontend": APP, "/w/notes": "22222222-2222-4222-8222-222222222222" },
        });
        let m = manifest(
            &p,
            "11111111-1111-4111-8111-111111111111",
            "Clavda",
            &[r"C:\w\clavda-frontend".to_string(), "/w/notes".to_string()],
        );
        assert_eq!(m["since"], 42);
        assert_eq!(
            m["repos"],
            json!([
                { "id": APP, "name": "clavda-frontend" },
                { "id": "22222222-2222-4222-8222-222222222222", "name": "notes" },
            ])
        );
        assert!(!m.to_string().contains("C:"), "never a path");
    }

    /// Projects go when they change, when they are gone, and all of them once
    /// in a while; a project that took another uid empties its old days.
    #[test]
    fn projects_sync_like_days() {
        let mut b = built();
        let uid = "11111111-1111-4111-8111-111111111111";
        b.projects.insert(
            uid.into(),
            json!({ "id": uid, "name": "Openprompt", "repos": [] }),
        );
        let first = plan(&State::default(), &b, NOW);
        assert_eq!(first.projects.len(), 1);
        assert!(first.refresh, "never sent: all of them");

        let mut st = State {
            projects_at: NOW,
            ..State::default()
        };
        st.projects.insert(uid.into(), first.projects[0].2.clone());
        assert!(plan(&st, &b, NOW + 1).projects.is_empty(), "unchanged");
        assert_eq!(
            plan(&st, &b, NOW + PROJECTS_REFRESH_MS).projects.len(),
            1,
            "refreshed before the website's copy can age out"
        );

        st.projects.insert("gone-uid".into(), "h".into());
        let gone = plan(&st, &b, NOW + 1);
        assert_eq!(gone.projects.len(), 1);
        assert_eq!(
            gone.projects[0].1,
            json!({ "id": "gone-uid", "gone": true })
        );
        assert!(gone.projects[0].2.is_empty());

        // the days of an old uid go empty, the new uid's are sent
        let mut moved = State::default();
        moved
            .days
            .insert(day_key("old-uid", "2026-09-24"), "h".into());
        let p = plan(&moved, &b, NOW);
        assert!(p
            .days
            .iter()
            .any(|(k, e, h)| k.starts_with("old-uid") && e["cells"] == json!([]) && h.is_empty()));
        assert!(p
            .days
            .iter()
            .any(|(k, _, h)| k.starts_with("p1") && !h.is_empty()));
        let days: Vec<&str> = p
            .days
            .iter()
            .map(|(_, e, _)| e["day"].as_str().unwrap())
            .collect();
        assert_eq!(
            days,
            ["2026-09-25", "2026-09-24", "2026-09-24"],
            "newest first, a day's write beside the emptying it replaces"
        );
    }

    /// Only changed days go; a day gone here goes empty; branch states only when they moved.
    #[test]
    fn a_sync_sends_what_changed_and_empties_what_is_gone() {
        let b = built();
        let first = plan(&State::default(), &b, NOW);
        assert_eq!(first.days.len(), 2);
        assert!(first.branches.is_some());

        let mut st = State::default();
        for (k, _, h) in &first.days {
            st.days.insert(k.clone(), h.clone());
        }
        st.branches = first.branches.as_ref().unwrap().1.clone();
        let again = plan(&st, &b, NOW);
        assert!(again.days.is_empty(), "nothing changed, nothing sent");
        assert!(again.branches.is_none());

        // a day the device no longer has
        st.days.insert(day_key("p1", "2026-08-01"), "old".into());
        let gone = plan(&st, &b, NOW);
        assert_eq!(gone.days.len(), 1);
        let (_, entry, h) = &gone.days[0];
        assert_eq!(entry["cells"], json!([]));
        assert_eq!(entry["day"], "2026-08-01");
        assert!(h.is_empty());
    }

    /// Every body stays under the cap; an oversized day folds its quietest branches.
    #[test]
    fn bodies_stay_under_the_waf_cap() {
        let device = json!({ "os": "windows", "appVersion": "0.1.10" });
        let id = "0123456789abcdef0123456789abcdef";
        // one enormous day: 60 branches × 2 tools
        let mut prompts = vec![];
        for i in 0..60 {
            for (tool, n) in [("claude", i + 1), ("codex", 1)] {
                for _ in 0..n.min(3) {
                    prompts.push(prompt(
                        noon(2026, 9, 24),
                        tool,
                        Some(&format!("feature/branch-number-{i}")),
                        json!([[0, 0, 1, 1, 0]]),
                        None,
                    ));
                }
            }
        }
        let rep = json!({ "prompts": prompts, "repos": [] });
        let mut big = Built::new();
        fold_report(
            &rep,
            "p1",
            "Openprompt",
            &HashMap::new(),
            "2026-01-01",
            &mut big,
        );
        let before: u64 = big
            .days
            .values()
            .flat_map(|d| d["cells"].as_array().unwrap().iter())
            .map(|c| c["prompts"].as_u64().unwrap())
            .sum();
        let fitted = fit(id, &device, big.days.values().next().unwrap().clone());
        assert!(body_len(id, &device, std::slice::from_ref(&fitted)) <= BODY_CAP);
        let after: u64 = fitted["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["prompts"].as_u64().unwrap())
            .sum();
        assert_eq!(before, after, "folding keeps every prompt");
        assert!(fitted["cells"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["branch"] == "(other branches)"));

        // many small days split across bodies, none over the cap, none lost
        let days: Vec<(String, Value, String)> = (1..=40)
            .map(|d| {
                let e = json!({ "day": format!("2026-08-{d:02}"), "project": "p1", "projectName": "Openprompt",
                                "cells": [built().days.values().next().unwrap()["cells"][0].clone()] });
                (format!("k{d}"), e, "h".into())
            })
            .collect();
        let packed = batches(id, &device, days);
        assert!(packed.len() > 1);
        assert_eq!(packed.iter().map(Vec::len).sum::<usize>(), 40);
        for b in &packed {
            let entries: Vec<Value> = b.iter().map(|(_, e, _)| e.clone()).collect();
            assert!(body_len(id, &device, &entries) <= BODY_CAP);
        }
    }
}
