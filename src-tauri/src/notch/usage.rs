//! The notch's rings: one cell per AI tool, reading the same provider windows
//! ([`crate::limits::provider_windows`]).
//!
//! Each tool declares which window its ring shows, as the Codenotch
//! providers declare a headline: a window missing from a reply is a dash, not
//! a stand-in. A failed read keeps the last one, marked stale by its age.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::store::now_ms;

/// Tools that can have a cell, top to bottom. `claude-desktop` is the
/// Claude app's sign-in, which can be another account than Claude Code's.
pub const AGENT_IDS: [&str; 6] = [
    "claude",
    "claude-desktop",
    "codex",
    "cursor",
    "antigravity",
    "copilot",
];

/// A reading this old is shown dimmed with its age. Fifteen minutes, not five:
/// a healthy poll is a minute apart, and five made a live ring look stale.
pub const STALE_MS: u64 = 15 * 60_000;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    pub id: String,
    pub label: String,
    /// `ok`, `stale` (last reading kept), or `none` (nothing read yet).
    pub status: String,
    /// `{label, usedPercent, resetsAt, soft}` rows, as [`crate::limits`] writes them.
    pub windows: Vec<Value>,
    /// Index of the window the ring shows.
    pub headline: Option<usize>,
    pub fetched_at: u64,
    /// Why there is nothing to show, when there is nothing.
    pub note: String,
    /// attention | running | done | idle, from the sessions.
    pub state: String,
}

struct Reading {
    windows: Vec<Value>,
    fetched_at: u64,
}

static READINGS: Mutex<Option<HashMap<&'static str, Reading>>> = Mutex::new(None);

fn id_is(w: &Value, id: &str) -> bool {
    match w["id"].as_str() {
        Some(found) => found == id || found.strip_prefix(&format!("{id}@")).is_some(),
        None => false,
    }
}

fn used(w: &Value) -> f64 {
    w["usedPercent"].as_f64().unwrap_or(0.0)
}

fn label(w: &Value) -> String {
    w["label"].as_str().unwrap_or("").to_lowercase()
}

/// The tightest hard window, ties to the earlier one so the choice never flickers.
fn tightest<'a>(ws: impl Iterator<Item = (usize, &'a Value)>) -> Option<usize> {
    ws.fold(None::<(usize, f64)>, |best, (i, w)| match best {
        Some((_, u)) if used(w) <= u => best,
        _ => Some((i, used(w))),
    })
    .map(|(i, _)| i)
}

/// Both Claude sign-ins answer with the same windows.
fn same_agent(agent: &str) -> &str {
    if agent == "claude-desktop" {
        "claude"
    } else {
        agent
    }
}

/// The window an agent's ring shows.
pub fn headline(agent: &str, windows: &[Value]) -> Option<usize> {
    let agent = same_agent(agent);
    let find = |f: &dyn Fn(&Value) -> bool| windows.iter().position(f);
    match agent {
        // The session, by id. A missing session is a dash, not the weekly
        // window wearing its place — unless this seat has no session at all
        // and reports a spend limit instead.
        "claude" => find(&|w| id_is(w, "session"))
            .or_else(|| find(&|w| id_is(w, "spend")))
            .or_else(|| find(&|w| label(w) == "current session")),
        "cursor" => find(&|w| w["id"] == "auto")
            .or_else(|| find(&|w| w["id"] == "included"))
            .or_else(|| find(&|w| w["soft"] != true)),
        "antigravity" => {
            // The first model family; the tightest lane that still has room,
            // or the tightest of all once every one is spent.
            let hard = || {
                windows
                    .iter()
                    .enumerate()
                    .filter(|(_, w)| w["soft"] != true)
            };
            tightest(hard().filter(|(_, w)| used(w) < 100.0)).or_else(|| tightest(hard()))
        }
        // Free plans meter chat. Paid plans leave chat unlimited and meter
        // premium requests, so a soft chat window is not the ring.
        "copilot" => find(&|w| w["id"] == "chat" && w["soft"] != true)
            .or_else(|| find(&|w| w["id"] == "premium_interactions" && w["soft"] != true))
            .or_else(|| find(&|w| w["soft"] != true))
            .or_else(|| (!windows.is_empty()).then_some(0)),
        _ => (!windows.is_empty()).then_some(0),
    }
}

/// Tools that get a cell: the ones found on this machine.
pub fn roster() -> Vec<&'static str> {
    let mut pool = crate::tools::present_ids();
    // Not a CLI, but its sign-in has usage of its own - unless it is the
    // account Claude Code is signed in to, whose ring is already there: one
    // account, one ring, in the notch and in its settings alike.
    if crate::claude_desktop::signed_in() && !(pool.contains(&"claude") && desktop_is_claude_code())
    {
        pool.push("claude-desktop");
    }
    roster_of(&pool)
}

/// How long [`desktop_is_claude_code`] keeps its answer. `~/.claude.json` can
/// run to megabytes, and the roster is asked for on every repaint.
const ACCOUNT_TTL: Duration = Duration::from_secs(60);
static DESKTOP_IS_CODE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// The Claude app is signed in to an account Claude Code is signed in to, by
/// the account ids both keep. Usage is the account's, so its two readings are
/// the same numbers. Matching their windows ([`same_account`]) missed it
/// whenever one of the two had nothing to show yet.
fn desktop_is_claude_code() -> bool {
    let cached = *DESKTOP_IS_CODE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, same)) = cached {
        if at.elapsed() < ACCOUNT_TTL {
            return same;
        }
    }
    let same = crate::claude_desktop::account_uuid()
        .is_some_and(|app| crate::limits::claude_code_accounts().contains(&app));
    *DESKTOP_IS_CODE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), same));
    same
}

fn roster_of(pool: &[&str]) -> Vec<&'static str> {
    AGENT_IDS
        .iter()
        .copied()
        .filter(|id| pool.contains(id))
        .collect()
}

/// Read every agent's windows again. True when a ring could have moved.
pub fn poll(refresh: bool) -> bool {
    if refresh {
        crate::limits::invalidate_usage_cache();
    }
    let now = now_ms();
    let fresh: Vec<(&'static str, Vec<Value>)> = roster()
        .into_iter()
        .map(|id| (id, crate::limits::provider_windows(id)))
        .collect();
    let mut guard = READINGS.lock().unwrap_or_else(|e| e.into_inner());
    let readings = guard.get_or_insert_with(HashMap::new);
    // A sign-in failure must drop the previous ring. Keeping it is how Claude
    // sat on an old percentage while every other agent kept moving.
    let signed_out: Vec<&str> = fresh
        .iter()
        .filter(|(id, windows)| windows.is_empty() && crate::limits::sign_in_problem(id).is_some())
        .map(|(id, _)| *id)
        .collect();
    let mut changed = false;
    for (id, windows) in fresh {
        if windows.is_empty() {
            if signed_out.contains(&id) && readings.remove(id).is_some() {
                changed = true;
            }
            continue;
        }
        let same = readings.get(id).is_some_and(|r| r.windows == windows);
        if !same {
            changed = true;
        }
        readings.insert(
            id,
            Reading {
                windows,
                fetched_at: now,
            },
        );
    }
    changed
}

/// Two readings of one account: the same windows resetting at the same
/// moments. Percentages are not compared, they move between two fetches.
fn same_account(a: &[Value], b: &[Value]) -> bool {
    !a.is_empty()
        && a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x["id"] == y["id"] && x["resetsAt"] == y["resetsAt"])
}

/// The cells, in order, with their state from `sessions`.
pub fn cells(pick: &[String], sessions: &[super::sessions::Session]) -> Vec<Cell> {
    let now = now_ms();
    let guard = READINGS.lock().unwrap_or_else(|e| e.into_inner());
    let windows_of = |id: &str| {
        guard
            .as_ref()
            .and_then(|r| r.get(id))
            .map(|r| r.windows.as_slice())
            .unwrap_or(&[])
    };
    // One account signed in to both Claude Code and the app is one ring. The
    // roster leaves the app out when the account ids match; this catches the
    // same account where the app keeps no id.
    let desktop_dup = same_account(windows_of("claude"), windows_of("claude-desktop"));
    let all: Vec<Cell> = roster()
        .into_iter()
        .filter(|id| !(desktop_dup && *id == "claude-desktop"))
        .map(|id| {
            let reading = guard.as_ref().and_then(|r| r.get(id));
            let windows = reading.map(|r| r.windows.clone()).unwrap_or_default();
            let fetched_at = reading.map(|r| r.fetched_at).unwrap_or(0);
            let status = match reading {
                None => "none",
                Some(r) if now.saturating_sub(r.fetched_at) > STALE_MS => "stale",
                Some(_) => "ok",
            };
            Cell {
                id: id.into(),
                label: super::agent_label(id).into(),
                status: status.into(),
                headline: headline(id, &windows),
                note: if windows.is_empty() {
                    crate::limits::empty_note(id).into()
                } else {
                    String::new()
                },
                windows,
                fetched_at,
                state: super::sessions::state_of(id, sessions).into(),
            }
        })
        .collect();
    if pick.is_empty() {
        return all;
    }
    // A choice of the Claude app's ring, made while it had one, is Claude's
    // once the two are one ring.
    let desktop_shown = all.iter().any(|c| c.id == "claude-desktop");
    let picked: Vec<Cell> = all
        .iter()
        .filter(|c| {
            let was_desktop = pick.iter().any(|p| p == "claude-desktop");
            pick.contains(&c.id) || (c.id == "claude" && !desktop_shown && was_desktop)
        })
        .cloned()
        .collect();
    // A choice that matches nothing any more shows everything, never an empty pill.
    if picked.is_empty() {
        all
    } else {
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn claude_desktop_is_its_own_ring_unless_same_account() {
        let w =
            |id: &str, used: f64, at: u64| json!({"id": id, "usedPercent": used, "resetsAt": at});
        let code = vec![w("session", 10.0, 1), w("weekly_all", 5.0, 2)];
        let same = vec![w("session", 12.0, 1), w("weekly_all", 5.0, 2)];
        let other = vec![w("session", 40.0, 7), w("weekly_all", 30.0, 8)];
        assert!(same_account(&code, &same));
        assert!(!same_account(&code, &other));
        assert!(!same_account(&[], &[]));
        assert_eq!(headline("claude-desktop", &other), Some(0));
    }
}
