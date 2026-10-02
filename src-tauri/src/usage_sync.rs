//! Share this device's AI tool usage with the user's OpenPrompt account, so
//! openprompt.tech shows it - and, on a team plan, so does the team owner's.
//!
//! What leaves the machine is the Usage tab's numbers and nothing under them:
//! per project, local day, repository, branch and tool - prompts, tokens,
//! lines, commits. Never a prompt, a file name or a line of code; the project's
//! name, its repositories' folder names (never their paths) and branch names
//! are the only words. Off with Settings → App (`usageSync`).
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

const ROUTE: &str = "/api/desktop/usage";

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
        // Another account: nothing it has was sent by this device yet.
        st = State {
            sub,
            ..State::default()
        };
    }
    let conn = crate::db::open()?;
    let built = build(&conn);
    let plan = plan(&st, &built);
    let device = json!({
        "os": std::env::consts::OS,
        "appVersion": env!("CARGO_PKG_VERSION"),
    });
    let result = send(&device_id(), &device, &plan, &mut st);
    st.last_sync_at = now_ms();
    st.last_error = result.as_ref().err().cloned();
    save_state(&st);
    result.map(|()| status())
}

/// Everything this device would tell the website, keyed like the state.
struct Built {
    days: BTreeMap<String, Value>,
    /// Git state of each branch a prompt was on, with its last active day.
    branches: Vec<(String, Value)>,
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

    fn to_json(&self, repo: &Option<String>, branch: &Option<String>, tool: &str) -> Value {
        json!({
            "repo": repo,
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

/// The folder name of the report's folder at `folder` - `openprompt-web`, never
/// the path it sits at. None for a prompt in no folder.
fn repo_of(report: &Value, folder: &Value) -> Option<String> {
    let path = report["folders"].get(folder.as_u64()? as usize)?.as_str()?;
    path.rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .map(str::to_string)
}

/// One project's report as project-days of repository × branch × tool cells,
/// and the git state of the branches its prompts were on, repository by
/// repository: `main` in two repos of one project is two branches.
fn fold_report(report: &Value, project_id: &str, name: &str, since: &str, out: &mut Built) {
    type Key = (String, Option<String>, Option<String>, String);
    let mut cells: BTreeMap<Key, Cell> = BTreeMap::new();
    // (repo, branch) → last day a prompt was on it
    let mut used: BTreeMap<(Option<String>, String), String> = BTreeMap::new();
    for p in report["prompts"].as_array().into_iter().flatten() {
        let Some(day) = p["at"].as_i64().and_then(local_day) else {
            continue;
        };
        if day.as_str() < since {
            continue;
        }
        let repo = repo_of(report, &p["folder"]);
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
            day_key(project_id, &day),
            json!({ "day": day, "project": project_id, "projectName": name, "cells": list }),
        );
    }

    // Where those branches stand, each in its own repository.
    let mut states: BTreeMap<(Option<String>, String), Value> = BTreeMap::new();
    for repo in report["repos"].as_array().into_iter().flatten() {
        let repo_name = repo_of(report, &repo["folder"]);
        for b in repo["branches"].as_array().into_iter().flatten() {
            let Some(bn) = b["name"].as_str() else {
                continue;
            };
            let key = (repo_name.clone(), bn.to_string());
            if !used.contains_key(&key) {
                continue;
            }
            let s = states.entry(key).or_insert_with(|| {
                json!({ "project": project_id, "repo": repo_name, "name": bn, "current": false,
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
            json!({ "project": project_id, "repo": repo, "name": bn, "exists": false })
        });
    }
    out.branches
        .extend(states.into_iter().map(|(key, s)| (used[&key].clone(), s)));
}

fn build(conn: &rusqlite::Connection) -> Built {
    let since = local_day(now_ms() as i64 - RETENTION_DAYS * 86_400_000).unwrap_or_default();
    let mut out = Built {
        days: BTreeMap::new(),
        branches: vec![],
    };
    for p in read_store()["projects"].as_array().into_iter().flatten() {
        let Some(id) = p["id"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let name = p["name"].as_str().unwrap_or(id);
        let report = crate::usage::report(conn, id);
        fold_report(&report, id, name, &since, &mut out);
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
/// branch states when they moved.
struct Plan {
    /// (state key, entry, hash) - an emptied day has an empty hash.
    days: Vec<(String, Value, String)>,
    branches: Option<(Vec<Value>, String)>,
}

fn plan(st: &State, built: &Built) -> Plan {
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
        // Gone here - deleted prompts or project - so it goes there too.
        if let Some((project, day)) = key.split_once('\u{0}') {
            days.push((
                key.clone(),
                json!({ "day": day, "project": project, "cells": [] }),
                String::new(),
            ));
        }
    }
    let list: Vec<Value> = built.branches.iter().map(|(_, s)| s.clone()).collect();
    let bh = hash(&json!(list));
    let branches = (bh != st.branches).then_some((list, bh));
    Plan { days, branches }
}

/// The request body for these entries, base64-wrapped as the WAF needs.
fn body(device_id: &str, device: &Value, days: &[Value]) -> Value {
    let inner = json!({ "deviceId": device_id, "device": device, "days": days });
    json!({ "usage64": crate::hosted::b64(inner.to_string().as_bytes()) })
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
            .map(|c| (c["repo"].clone(), c["branch"].clone()));
        let Some((quiet_repo, quiet_branch)) = quietest else {
            // one branch and still too big: its per-commit and per-model detail goes
            for c in cells.iter_mut() {
                c["commits"] = json!([]);
                c["models"] = json!({});
            }
            continue;
        };
        let mut folded: HashMap<String, Value> = HashMap::new();
        cells.retain(|c| {
            if (c["repo"] == quiet_repo && c["branch"] == quiet_branch)
                || c["branch"] == "(other branches)"
            {
                let tool = c["tool"].as_str().unwrap_or("other").to_string();
                // folded rows span repos, so they belong to none
                let f = folded.entry(tool.clone()).or_insert_with(|| {
                    json!({ "repo": null, "branch": "(other branches)", "tool": tool, "commits": [], "models": {} })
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

/// Pack entries into bodies under the cap, largest first so each fits.
fn batches(
    device_id: &str,
    device: &Value,
    days: Vec<(String, Value, String)>,
) -> Vec<Vec<(String, Value, String)>> {
    let mut out: Vec<Vec<(String, Value, String)>> = vec![];
    let mut cur: Vec<(String, Value, String)> = vec![];
    let mut cur_days: Vec<Value> = vec![];
    for (key, entry, h) in days {
        let entry = fit(device_id, device, entry);
        cur_days.push(entry.clone());
        if !cur.is_empty() && body_len(device_id, device, &cur_days) > BODY_CAP {
            out.push(std::mem::take(&mut cur));
            cur_days = vec![entry.clone()];
        }
        cur.push((key, entry, h));
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn send(device_id: &str, device: &Value, plan: &Plan, st: &mut State) -> Result<(), String> {
    // Branch states go first, on their own: they size independently of the days.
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

fn post(body: &Value) -> Result<(), String> {
    let v = crate::hosted::post(ROUTE, body).map_err(|e| {
        // a site without the route answers with its HTML 404 page
        if e.starts_with("HTTP 404") {
            "openprompt.tech does not accept usage syncs yet.".to_string()
        } else {
            e
        }
    })?;
    if v["ok"] == false {
        let failed = v["failed"].as_u64().unwrap_or(0);
        return Err(match v["reason"].as_str().filter(|r| !r.is_empty()) {
            Some(why) => format!("The website did not save {failed} of the days: {why}"),
            None => format!("The website did not save {failed} of the days."),
        });
    }
    Ok(())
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

    fn built() -> Built {
        let mut out = Built {
            days: BTreeMap::new(),
            branches: vec![],
        };
        fold_report(&report(), "p1", "Openprompt", "2026-01-01", &mut out);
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
        let mut out = Built {
            days: BTreeMap::new(),
            branches: vec![],
        };
        fold_report(&rep, "p1", "Clavda", "2026-01-01", &mut out);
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

    /// Only changed days go; a day gone here goes empty; branch states only when they moved.
    #[test]
    fn a_sync_sends_what_changed_and_empties_what_is_gone() {
        let b = built();
        let first = plan(&State::default(), &b);
        assert_eq!(first.days.len(), 2);
        assert!(first.branches.is_some());

        let mut st = State::default();
        for (k, _, h) in &first.days {
            st.days.insert(k.clone(), h.clone());
        }
        st.branches = first.branches.as_ref().unwrap().1.clone();
        let again = plan(&st, &b);
        assert!(again.days.is_empty(), "nothing changed, nothing sent");
        assert!(again.branches.is_none());

        // a day the device no longer has
        st.days.insert(day_key("p1", "2026-08-01"), "old".into());
        let gone = plan(&st, &b);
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
        let mut big = Built {
            days: BTreeMap::new(),
            branches: vec![],
        };
        fold_report(&rep, "p1", "Openprompt", "2026-01-01", &mut big);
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
