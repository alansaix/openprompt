//! Plan and quota, as this app sees them.
//!
//! The website is the authority: one `GET /api/desktop/account` answers with the
//! tier, what the account has spent this window, and when the window resets (see
//! `lib/quota.ts` there). This module caches that answer and enforces it locally
//! so a spent allowance fails in a millisecond with the reason, instead of after
//! a round trip with an HTTP code — and so the UI can grey out what the free
//! plan doesn't include without asking first.
//!
//! Local enforcement is a courtesy, not the gate. Every metered route re-checks
//! server-side, so a stale or edited cache buys nothing: the worst it can do is
//! let a call through that the server then refuses.
//!
//! The last snapshot is written to disk. Offline, the app still knows which plan
//! it's on, which is the difference between a correctly-greyed Pro feature and a
//! UI that forgets what the user is paying for whenever the network drops.

use std::sync::Mutex;

use serde_json::{json, Value};

use crate::store::now_ms;

/// How long a cached snapshot is trusted. Short enough that flipping the tier on
/// the website shows up in the app while the user is still looking at it, long
/// enough that a burst of Enhance calls doesn't fetch it four times.
const FRESH_MS: u64 = 30_000;

/// What free accounts get when the server has never been reached. Deliberately
/// the *free* limits: an unreachable server must not hand out Pro.
const FREE_PROJECT_LIMIT: u64 = 5;

static CACHE: Mutex<Option<(u64, Value)>> = Mutex::new(None);

fn cache_path() -> std::path::PathBuf {
    crate::paths::app_data_dir().join("account.json")
}

/// The free-plan shape, used before the first successful fetch and whenever the
/// server can't be reached. `stale: true` is what the UI keys off to say
/// "showing the last known plan" rather than presenting guesses as fact.
fn offline_default() -> Value {
    json!({
        "tier": "free",
        "used": { "commit": 0, "enhance": 0, "wording": 0, "model": 0 },
        "limits": { "commit": 10, "enhance": 10, "wording": 20, "model": 30 },
        "remaining": { "commit": 10, "enhance": 10, "wording": 20, "model": 30 },
        "projects": { "count": 0, "limit": FREE_PROJECT_LIMIT },
        "features": { "promptContext": true, "codebaseIndexing": false },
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
    Some(v)
}

fn save_disk(v: &Value) {
    let p = cache_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, v.to_string());
}

/// Fetch the account state from the website. `None` when not signed in or the
/// request failed — callers fall back to the last known snapshot.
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

/// The current snapshot, refetched when the cached one has aged out.
///
/// Never fails: an unreachable server yields the last known snapshot (or the
/// free defaults), marked `stale`. A plan screen that shows nothing because the
/// network blinked is worse than one showing yesterday's numbers with a note.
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
    }

    if let Some(fresh) = fetch() {
        save_disk(&fresh);
        if let Ok(mut guard) = CACHE.lock() {
            *guard = Some((now, fresh.clone()));
        }
        return fresh;
    }

    // Offline: serve the last snapshot but don't re-stamp it as fresh, so the
    // next call tries the network again rather than sitting on a stale answer
    // for the rest of the session.
    if let Ok(guard) = CACHE.lock() {
        if let Some((_, v)) = guard.as_ref() {
            let mut stale = v.clone();
            stale["stale"] = json!(true);
            return stale;
        }
    }
    load_disk().unwrap_or_else(offline_default)
}

pub fn is_pro(snap: &Value) -> bool {
    snap["tier"].as_str() == Some("pro")
}

/// Human-friendly "resets in …", from the snapshot's ISO reset time.
fn resets_in(snap: &Value) -> String {
    let Some(iso) = snap["resetsAt"].as_str() else {
        return "shortly".into();
    };
    // ponytail: chrono isn't a dependency and one ISO-8601 UTC shape is all the
    // API emits (`Date#toISOString`). Parse the digits; anything unexpected
    // falls through to the vague-but-true wording rather than a wrong number.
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

/// The four metered operations, named as the API names them.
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
            Op::Enhance => "Smart Enhance",
            Op::Wording => "Fix Wording",
        }
    }
}

/// `Ok(())` when `op` may run, `Err(message)` when the free plan's allowance for
/// it — or for hosted calls overall — is spent.
///
/// The umbrella `model` cap is checked first: "you're out of hosted calls
/// entirely" and "you're out of Smart Enhance" call for different reactions, and
/// naming the wrong one sends the user looking in the wrong place.
pub fn check(op: Op) -> Result<(), String> {
    verdict(&snapshot(false), op)
}

/// Which allowance has run out, if any — the umbrella before the per-feature one.
fn spent_message(snap: &Value, op: Op) -> Option<String> {
    let spent = |key: &str| snap["remaining"][key].as_u64() == Some(0);
    if spent("model") {
        Some("hosted model calls".into())
    } else if spent(op.key()) {
        Some(op.label().into())
    } else {
        None
    }
}

/// The decision, split from [`snapshot`] so it can be tested without a network.
fn verdict(snap: &Value, op: Op) -> Result<(), String> {
    if is_pro(snap) {
        return Ok(());
    }
    // An unreachable server leaves `stale` set. Enforcing a guessed allowance
    // offline would block work the account may well be entitled to, and the
    // server refuses anything it shouldn't have allowed anyway.
    if snap["stale"].as_bool() == Some(true) {
        return Ok(());
    }
    match spent_message(snap, op) {
        None => Ok(()),
        Some(what) => Err(format!(
            "You've used all of this period's {what} on the free plan. Quota resets {}. \
             Connect a coding agent in Settings to keep working — what your own agent does \
             locally is never metered — or upgrade to Pro for unlimited use.",
            resets_in(snap)
        )),
    }
}

/// Codebase indexing is Pro. Prompt-history context stays free: it is local work
/// on the user's own machine and costs the hosted account nothing.
pub fn check_codebase_indexing() -> Result<(), String> {
    let snap = snapshot(false);
    if is_pro(&snap) || snap["features"]["codebaseIndexing"].as_bool() == Some(true) {
        return Ok(());
    }
    Err("Indexing a codebase into project context is a Pro feature. \
         Your prompt history is still indexed and still steers Enhance on the free plan."
        .into())
}

/// How many projects this plan allows, or `None` for unlimited.
pub fn project_limit() -> Option<u64> {
    let snap = snapshot(false);
    if is_pro(&snap) {
        return None;
    }
    // A number is the cap; anything else (server said `null` for unlimited, or
    // never answered) falls back to the free cap — the safe reading either way,
    // since a free account that got no answer must not get unlimited projects.
    Some(
        snap["projects"]["limit"]
            .as_u64()
            .unwrap_or(FREE_PROJECT_LIMIT),
    )
}

/// Tell the website how many projects exist, so it can show "3 of 5" with the
/// app closed. Best-effort: this is display, and a failed report costs nothing.
pub fn report_projects(count: usize) {
    let Some(token) = crate::auth::id_token() else {
        return;
    };
    let url = format!("{}/api/desktop/account", crate::hosted::base());
    let sent = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/json")
        .header("Authorization", &format!("Bearer {token}"))
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .send_json(json!({ "projectCount": count }));
    // The response is the updated snapshot — take it rather than making the
    // next reader fetch again.
    if let Ok(resp) = sent {
        if resp.status().as_u16() < 400 {
            if let Ok(body) = resp.into_body().read_to_string() {
                if let Ok(mut v) = serde_json::from_str::<Value>(&body) {
                    if v["tier"].is_string() {
                        v["stale"] = json!(false);
                        save_disk(&v);
                        if let Ok(mut guard) = CACHE.lock() {
                            *guard = Some((now_ms(), v));
                        }
                    }
                }
            }
        }
    }
}

/// Drop the cache — after sign-out, or a sign-in as somebody else.
pub fn forget() {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
    let _ = std::fs::remove_file(cache_path());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reset clock is read off the wire, so a wrong parse shows the user a
    /// wrong deadline. Check it against dates with known epoch values.
    #[test]
    fn iso_parses_to_epoch_ms() {
        assert_eq!(iso_to_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(iso_to_ms("2000-01-01T00:00:00.000Z"), Some(946_684_800_000));
        // leap day, and a time component that exercises all three fields
        assert_eq!(iso_to_ms("2024-02-29T13:45:07.000Z"), Some(1_709_214_307_000));
        // no fractional part — `resetsAt` always has one, but the parser must
        // not depend on it
        assert_eq!(iso_to_ms("2026-08-10T00:00:00Z"), Some(1_786_320_000_000));
        // garbage must be rejected, not turned into a confident wrong answer
        assert_eq!(iso_to_ms("tomorrow"), None);
        assert_eq!(iso_to_ms(""), None);
        assert_eq!(iso_to_ms("2026-08-10"), None);
    }

    /// Free defaults must never read as Pro, or an offline app hands out paid
    /// features it can't confirm the account has.
    #[test]
    fn offline_default_is_free_and_stale() {
        let d = offline_default();
        assert!(!is_pro(&d));
        assert_eq!(d["stale"], json!(true));
        assert_eq!(d["features"]["codebaseIndexing"], json!(false));
        assert_eq!(d["projects"]["limit"], json!(FREE_PROJECT_LIMIT));
    }

    /// A spent allowance must name the limit that ran out — the umbrella cap
    /// before the per-feature one, since it's the one that blocks everything.
    #[test]
    fn spent_quota_names_the_right_limit() {
        let base = |model: u64, commit: u64| {
            json!({
                "tier": "free",
                "remaining": { "commit": commit, "enhance": 5, "wording": 5, "model": model },
                "resetsAt": Value::Null,
                "stale": false,
            })
        };
        // both fine
        assert!(spent_message(&base(9, 9), Op::Commit).is_none());
        // per-feature only
        let msg = spent_message(&base(9, 0), Op::Commit).unwrap();
        assert!(msg.contains("commit messages"), "{msg}");
        // umbrella wins even when the feature has units left
        let msg = spent_message(&base(0, 9), Op::Commit).unwrap();
        assert!(msg.contains("hosted model calls"), "{msg}");
    }

    /// The check must stay open when the server was unreachable: a guessed
    /// allowance would block work the account may be entitled to.
    #[test]
    fn stale_snapshot_does_not_block() {
        let stale = json!({
            "tier": "free",
            "remaining": { "commit": 0, "enhance": 0, "wording": 0, "model": 0 },
            "resetsAt": Value::Null,
            "stale": true,
        });
        assert!(verdict(&stale, Op::Commit).is_ok());
        // …and Pro is never blocked either
        let pro = json!({ "tier": "pro", "remaining": {}, "stale": false });
        assert!(verdict(&pro, Op::Enhance).is_ok());
    }
}
