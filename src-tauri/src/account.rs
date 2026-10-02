//! Plan/quota cache from `GET /api/desktop/account`. Server re-checks.
//!
//! Commit messages, Smart Enhance and Quick Enhance each have a daily
//! allowance that counts every call, whichever model wrote it: the hosted
//! routes count their own, and [`record`] reports the ones a connected agent
//! wrote.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::store::now_ms;

/// How long a cached snapshot is trusted.
const FRESH_MS: u64 = 30_000;

/// How often background sync may mint a token. Cached IDs can lag a plan change.
const SYNC_MS: u64 = 60_000;

/// Event the UI listens on when the plan actually changed (or was re-fetched).
const ACCOUNT_EVENT: &str = "account";

/// Free-plan allowances; an unreachable server must not hand out more.
const FREE_DAILY_CALLS: u64 = 500;
const FREE_PROJECT_LIMIT: u64 = 5;
/// Named agents a free project may define. Mirrors FREE_TEAM_AGENTS on the site.
const FREE_TEAM_AGENT_LIMIT: u64 = 3;

/// Free-plan OpenPrompt-agent allowance. Pro and Team include the agent; the server enforces.
const FREE_AGENT_TOKENS: u64 = 0;

static CACHE: Mutex<Option<(u64, Value)>> = Mutex::new(None);

/// When the plan snapshot was last stored. The UI poll uses this so a plan
/// change refreshes locked projects without rereading every prompt.
pub fn cached_at() -> u64 {
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|(t, _)| *t)
        .unwrap_or(0)
}
static LAST_SYNC: Mutex<u64> = Mutex::new(0);
static APP: OnceLock<AppHandle> = OnceLock::new();

fn cache_path() -> std::path::PathBuf {
    crate::paths::app_data_dir().join("account.json")
}

/// Free-plan shape for first fetch and whenever the server is unreachable.
fn offline_default() -> Value {
    json!({
        "tier": "free",
        "used": { "commit": 0, "enhance": 0, "wording": 0 },
        "limits": { "commit": FREE_DAILY_CALLS, "enhance": FREE_DAILY_CALLS, "wording": FREE_DAILY_CALLS },
        "remaining": { "commit": FREE_DAILY_CALLS, "enhance": FREE_DAILY_CALLS, "wording": FREE_DAILY_CALLS },
        "projects": { "count": 0, "limit": FREE_PROJECT_LIMIT },
        "teamAgents": { "limit": FREE_TEAM_AGENT_LIMIT },
        "features": { "promptContext": true, "codebaseIndexing": true },
        "agent": {
            "tokens": 0,
            "turns": 0,
            "limit": FREE_AGENT_TOKENS,
            "remaining": FREE_AGENT_TOKENS,
            // Own 6h window, not the 24h one above.
            "resetSeconds": 6 * 60 * 60,
            "available": false,
            // No window has started offline; empty means unknown, not a fake deadline.
            "resetsAt": "",
        },
        "resetsAt": Value::Null,
        "resetSeconds": 86_400,
        "stale": true,
    })
}

fn load_disk() -> Option<Value> {
    let raw = std::fs::read_to_string(cache_path()).ok()?;
    let mut v: Value = serde_json::from_str(&raw).ok()?;
    // whatever was on disk describes a window that has probably closed
    v["stale"] = json!(true);
    // Fill a missing `agent` block from free defaults (pre-Agent-Mode caches).
    if !v["agent"].is_object() {
        v["agent"] = offline_default()["agent"].clone();
    }
    Some(v)
}

/// A fresh snapshot from the website: cache it, and take the team rules it carries.
fn save_disk(v: &Value) {
    crate::policy::remember(v);
    let p = cache_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, v.to_string());
}

/// Fetch account state. `None` when unsigned-in or the request failed.
fn fetch() -> Option<Value> {
    let token = crate::auth::id_token()?;
    let url = format!("{}/api/desktop/account", crate::hosted::base());
    let resp = ureq::get(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Authorization", &format!("Bearer {token}"))
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .call()
        .ok()?;
    if resp.status().as_u16() >= 400 {
        return None;
    }
    let mut v: Value = serde_json::from_str(&resp.into_body().read_to_string().ok()?).ok()?;
    if !v["tier"].is_string() {
        return None;
    }
    v["stale"] = json!(false);
    Some(v)
}

/// POST to the account route and keep the snapshot it answers with - a spent
/// allowance (429) carries one too - so the next reader need not fetch again.
fn post(body: Value) {
    let Some(token) = crate::auth::id_token() else {
        return;
    };
    let url = format!("{}/api/desktop/account", crate::hosted::base());
    let Ok(resp) = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/json")
        .header("Authorization", &format!("Bearer {token}"))
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .send_json(body)
    else {
        return;
    };
    let Some(mut v) = resp
        .into_body()
        .read_to_string()
        .ok()
        .and_then(|b| serde_json::from_str::<Value>(&b).ok())
        .filter(|v| v["tier"].is_string())
    else {
        return;
    };
    v["stale"] = json!(false);
    save_disk(&v);
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((now_ms(), v));
    }
}

/// The current snapshot, refetched when the cached one has aged out.
pub fn snapshot(force: bool) -> Value {
    let now = now_ms();
    if !force {
        if let Ok(guard) = CACHE.lock() {
            if let Some((at, v)) = guard.as_ref() {
                if now.saturating_sub(*at) < FRESH_MS {
                    return v.clone();
                }
            }
        }
    } else {
        // Forced refresh: mint a token first so Cognito attributes are current.
        crate::auth::refresh_id_token();
        if let Ok(mut at) = LAST_SYNC.lock() {
            *at = now;
        }
    }

    if let Some(fresh) = fetch() {
        save_disk(&fresh);
        if let Ok(mut guard) = CACHE.lock() {
            *guard = Some((now, fresh.clone()));
        }
        if force {
            publish(&fresh);
        }
        return fresh;
    }

    // Offline: serve last snapshot without re-stamping it fresh.
    if let Ok(guard) = CACHE.lock() {
        if let Some((_, v)) = guard.as_ref() {
            let mut stale = v.clone();
            stale["stale"] = json!(true);
            return stale;
        }
    }
    load_disk().unwrap_or_else(offline_default)
}

fn publish(snap: &Value) {
    emit(ACCOUNT_EVENT, snap.clone());
}

/// Emit a window event from anywhere in the backend (no-op before the app is up).
pub fn emit(event: &str, payload: Value) {
    if let Some(app) = APP.get() {
        let _ = app.emit(event, payload);
    }
}

/// Mint a token and refetch the plan, at most once a minute.
pub fn sync() -> Value {
    if crate::auth::id_token().is_none() {
        return snapshot(false);
    }
    let now = now_ms();
    if let Ok(mut at) = LAST_SYNC.lock() {
        if now.saturating_sub(*at) < SYNC_MS {
            return snapshot(false);
        }
        *at = now;
    }
    snapshot(true)
}

/// Keep the plan current while the app is open, including in the tray.
pub fn spawn_sync_loop(app: AppHandle) {
    let _ = APP.set(app);
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(3));
        loop {
            if crate::auth::id_token().is_some() {
                let _ = sync();
            }
            std::thread::sleep(Duration::from_secs(SYNC_MS / 1000));
        }
    });
}

fn is_pro(snap: &Value) -> bool {
    snap["tier"].as_str() == Some("pro")
}

/// Human-friendly "resets in …", from the snapshot's ISO reset time.
fn resets_in(snap: &Value) -> String {
    let Some(iso) = snap["resetsAt"].as_str() else {
        return "shortly".into();
    };
    // ponytail: chrono isn't a dependency and one ISO-8601 UTC shape is all the
    // API emits (`Date#toISOString`). Unexpected input uses vague wording.
    let ms = match iso_to_ms(iso) {
        Some(ms) => ms,
        None => return "shortly".into(),
    };
    let mins = ms.saturating_sub(now_ms()) / 60_000;
    match mins {
        0 => "in under a minute".into(),
        1 => "in a minute".into(),
        m if m < 60 => format!("in {m} minutes"),
        m if m < 120 => "in about an hour".into(),
        m => format!("in about {} hours", m / 60),
    }
}

/// Epoch ms from `YYYY-MM-DDTHH:MM:SS(.sss)Z`, the only shape the API sends.
fn iso_to_ms(iso: &str) -> Option<u64> {
    let b = iso.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
        return None;
    }
    let n = |a: usize, z: usize| iso.get(a..z)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, mi, s) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    // days since the epoch, via the standard civil-from-days algorithm
    let (y2, mo2) = if mo <= 2 { (y - 1, mo + 12) } else { (y, mo) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo2 - 3) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3_600 + mi * 60 + s;
    u64::try_from(secs * 1_000).ok()
}

/// The three metered operations, named as the API names them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Commit,
    Enhance,
    Wording,
}

impl Op {
    fn key(self) -> &'static str {
        match self {
            Op::Commit => "commit",
            Op::Enhance => "enhance",
            Op::Wording => "wording",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Op::Commit => "commit messages",
            Op::Enhance => "Smart Enhance calls",
            Op::Wording => "Quick Enhance calls",
        }
    }
}

/// `Ok(())` if one more `op` may run, on any model; `Err` once today's is spent.
pub fn check(op: Op) -> Result<(), String> {
    verdict(&snapshot(false), op)
}

/// Count one `op` a connected agent wrote against the same allowance the
/// hosted routes draw on. Off-thread: the user is not kept waiting on it.
pub fn record(op: Op) {
    std::thread::spawn(move || post(json!({ "spend": op.key() })));
}

/// Opening of every spent-allowance refusal, the website's and [`verdict`]'s.
const SPENT: &str = "You've used all ";

/// Is `err` a spent daily allowance? It covers every model, so trying the
/// next provider would only spend past it.
pub fn is_spent(err: &str) -> bool {
    err.contains(SPENT)
}

/// The decision, split from [`snapshot`] so it can be tested without a network.
fn verdict(snap: &Value, op: Op) -> Result<(), String> {
    // Stale (unreachable server): do not guess a local allowance.
    if snap["stale"].as_bool() == Some(true) {
        return Ok(());
    }
    if snap["remaining"][op.key()].as_u64() != Some(0) {
        return Ok(());
    }
    let tier = snap["tier"].as_str().unwrap_or("free");
    let limit = snap["limits"][op.key()].as_u64().unwrap_or(0);
    Err(format!(
        "{SPENT}{limit} of today's {} - OpenPrompt's and your own agent's alike. \
         They reset {}. {}",
        op.label(),
        resets_in(snap),
        match tier {
            "team" => "Ask your team owner for a larger allowance.",
            "pro" => "The Team plan has 5,000 a day per seat.",
            _ => "Upgrade to Pro for 1,000 a day.",
        }
    ))
}

/// Cap for existing projects (`None` = lock nothing). Stale snapshots must not lock.
pub fn lock_limit() -> Option<u64> {
    let snap = snapshot(false);
    if snap["stale"].as_bool() == Some(true) {
        return None;
    }
    snap["projects"]["limit"].as_u64()
}

/// Whether the hosted OpenPrompt agent is on this plan. Stale snapshots allow it.
pub fn openprompt_agent_allowed() -> bool {
    agent_allowed_in(&snapshot(false))
}

/// [`openprompt_agent_allowed`] from what is already known - the last snapshot
/// in memory, else on disk - without fetching one. For views that must answer
/// at once; the sync loop keeps that snapshot current.
pub fn openprompt_agent_allowed_cached() -> bool {
    let known = CACHE
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|(_, v)| v.clone()));
    agent_allowed_in(&known.or_else(load_disk).unwrap_or_else(offline_default))
}

fn agent_allowed_in(snap: &Value) -> bool {
    if snap["stale"].as_bool() == Some(true) {
        return true;
    }
    if is_pro(snap) || snap["tier"].as_str() == Some("team") {
        return true;
    }
    snap["agent"]["available"].as_bool() == Some(true)
        || snap["agent"]["limit"].as_u64().unwrap_or(0) > 0
}

/// Named agents a project may define, or `None` for unlimited. Stale allows.
pub fn team_agent_limit() -> Option<u64> {
    let snap = snapshot(false);
    if snap["stale"].as_bool() == Some(true) {
        return None;
    }
    // A number is the cap; null is unlimited (Pro, Team).
    snap["teamAgents"]["limit"].as_u64()
}

/// How many projects this plan allows, or `None` for unlimited (a team seat
/// its owner uncapped). Offline, the last known plan - or Free's.
pub fn project_limit() -> Option<u64> {
    snapshot(false)["projects"]["limit"].as_u64()
}

/// Tell the website how many projects exist (best-effort display).
pub fn report_projects(count: usize) {
    post(json!({ "projectCount": count }));
}

/// Drop the cache - after sign-out, or a sign-in as somebody else.
pub fn forget() {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
    if let Ok(mut at) = LAST_SYNC.lock() {
        *at = 0;
    }
    let _ = std::fs::remove_file(cache_path());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_parses_to_epoch_ms() {
        assert_eq!(iso_to_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(iso_to_ms("2000-01-01T00:00:00.000Z"), Some(946_684_800_000));
        assert_eq!(
            iso_to_ms("2024-02-29T13:45:07.000Z"),
            Some(1_709_214_307_000)
        );
        assert_eq!(iso_to_ms("2026-08-10T00:00:00Z"), Some(1_786_320_000_000));
        assert_eq!(iso_to_ms("tomorrow"), None);
        assert_eq!(iso_to_ms(""), None);
        assert_eq!(iso_to_ms("2026-08-10"), None);
    }

    #[test]
    fn offline_default_is_free_and_stale() {
        let d = offline_default();
        assert!(!is_pro(&d));
        assert_eq!(d["stale"], json!(true));
        assert_eq!(d["features"]["codebaseIndexing"], json!(true));
        assert_eq!(d["projects"]["limit"], json!(FREE_PROJECT_LIMIT));
        assert_eq!(d["agent"]["limit"], json!(FREE_AGENT_TOKENS));
        assert_eq!(d["agent"]["remaining"], json!(FREE_AGENT_TOKENS));
        assert_eq!(d["agent"]["tokens"], json!(0));
        assert_eq!(d["agent"]["available"], json!(false));
        assert_eq!(d["agent"]["resetSeconds"], json!(6 * 60 * 60));
        assert_ne!(d["agent"]["resetSeconds"], d["resetSeconds"]);
    }

    fn snap(tier: &str, commit: u64) -> Value {
        json!({
            "tier": tier,
            "limits": { "commit": 500, "enhance": 500, "wording": 500 },
            "remaining": { "commit": commit, "enhance": 5, "wording": 5 },
            "resetsAt": Value::Null,
            "stale": false,
        })
    }

    #[test]
    fn each_allowance_is_its_own() {
        assert!(verdict(&snap("free", 9), Op::Commit).is_ok());
        let err = verdict(&snap("free", 0), Op::Commit).unwrap_err();
        assert!(is_spent(&err), "{err}");
        // the website's refusal, as the hosted client reports it
        assert!(is_spent(
            "HTTP 429: You've used all 500 commit messages for today on the free plan."
        ));
        assert!(!is_spent(
            "HTTP 429: Too many requests. Please wait a moment and try again."
        ));
        assert!(err.contains("500 of today's commit messages"), "{err}");
        assert!(err.contains("your own agent"), "{err}");
        assert!(err.contains("Upgrade to Pro"), "{err}");
        // the other two are untouched by a spent commit allowance
        assert!(verdict(&snap("free", 0), Op::Enhance).is_ok());
        assert!(verdict(&snap("free", 0), Op::Wording).is_ok());
    }

    #[test]
    fn every_plan_is_metered_and_a_stale_snapshot_does_not_block() {
        let err = verdict(&snap("pro", 0), Op::Commit).unwrap_err();
        assert!(err.contains("Team plan"), "{err}");
        // an uncapped seat has no number to run out of
        let mut open = snap("team", 0);
        open["remaining"]["commit"] = Value::Null;
        assert!(verdict(&open, Op::Commit).is_ok());
        let mut stale = snap("free", 0);
        stale["stale"] = json!(true);
        assert!(verdict(&stale, Op::Commit).is_ok());
    }

    #[test]
    fn team_seat_is_metered_with_its_own_wording() {
        let err = verdict(&snap("team", 0), Op::Commit).unwrap_err();
        assert!(err.contains("team owner"), "{err}");
        assert!(
            !err.contains("Upgrade"),
            "a seat holder has no Pro upgrade to take: {err}"
        );
        assert!(verdict(&snap("team", 3), Op::Commit).is_ok());
    }

    #[test]
    fn pro_and_team_both_include_the_hosted_agent() {
        assert!(agent_allowed_in(&json!({ "tier": "pro", "stale": false })));
        assert!(agent_allowed_in(&json!({
            "tier": "team",
            "stale": false,
            "agent": { "available": false, "limit": 0 }
        })));
        assert!(!agent_allowed_in(&json!({
            "tier": "free",
            "stale": false,
            "agent": { "available": false, "limit": 0 }
        })));
    }
}
