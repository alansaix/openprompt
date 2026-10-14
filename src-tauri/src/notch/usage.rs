//! The notch's rings: one cell per agent, reading the same provider windows
//! the Agent Mode usage panel shows ([`crate::gateway::provider_windows`]).
//!
//! Each agent declares which window its ring shows, as the Codenotch
//! providers declare a headline: a window missing from a reply is a dash, not
//! a stand-in. A failed read keeps the last one, marked stale by its age.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;

use crate::store::now_ms;

/// Agents that can have a cell, top to bottom.
pub const AGENT_IDS: [&str; 5] = ["claude", "codex", "cursor", "antigravity", "copilot"];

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
    /// `{label, usedPercent, resetsAt, soft}` rows, as the gateway writes them.
    pub windows: Vec<Value>,
    /// Index of the window the ring shows.
    pub headline: Option<usize>,
    /// Index of the weekly window, for the optional second ring.
    pub weekly: Option<usize>,
    /// Tokens our own turns spent, for an agent with no provider windows
    /// (Copilot) - the Agent Usage card's `measured`.
    pub measured: Option<Value>,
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

/// The window an agent's ring shows.
pub fn headline(agent: &str, windows: &[Value]) -> Option<usize> {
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

/// The weekly window, where the agent reports one apart from its headline.
pub fn weekly(agent: &str, windows: &[Value]) -> Option<usize> {
    let find = |f: &dyn Fn(&Value) -> bool| windows.iter().position(f);
    match agent {
        "claude" => {
            find(&|w| id_is(w, "seven_day") || id_is(w, "weekly_all") || id_is(w, "weekly"))
                .or_else(|| find(&|w| label(w).starts_with("weekly · all")))
        }
        "codex" => find(&|w| label(w) == "weekly"),
        "antigravity" => tightest(
            windows
                .iter()
                .enumerate()
                .filter(|(_, w)| w["soft"] != true && label(w).contains("weekly")),
        ),
        _ => None,
    }
}

fn empty_note(agent: &str) -> &'static str {
    match agent {
        "copilot" => "Run Copilot once to see usage.",
        "claude" => "Sign in to Claude Code to see usage.",
        "codex" => "Run Codex once to see usage.",
        "cursor" => "Sign in to Cursor (the editor) to see usage.",
        "antigravity" => "Open Antigravity to read its quota.",
        _ => "Waiting for the first reading…",
    }
}

/// Agents that get a cell: the connected roster, as the usage panel shows it,
/// or what is installed when nothing is connected yet.
pub fn roster() -> Vec<&'static str> {
    let connected = crate::acp::available_agent_ids();
    let pool = if connected.is_empty() {
        crate::acp::installed_agent_ids()
    } else {
        connected
    };
    roster_of(&pool)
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
        crate::gateway::invalidate_usage_cache();
    }
    let now = now_ms();
    let fresh: Vec<(&'static str, Vec<Value>)> = roster()
        .into_iter()
        .map(|id| (id, crate::gateway::provider_windows(id)))
        .collect();
    let mut guard = READINGS.lock().unwrap_or_else(|e| e.into_inner());
    let readings = guard.get_or_insert_with(HashMap::new);
    // A sign-in failure must drop the previous ring. Keeping it is how Claude
    // sat on an old percentage while every other agent kept moving.
    let signed_out: Vec<&str> = fresh
        .iter()
        .filter(|(id, windows)| windows.is_empty() && crate::acp::auth_error_of(id).is_some())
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

/// The cells, in order, with their state from `sessions`.
pub fn cells(pick: &[String], sessions: &[super::sessions::Session]) -> Vec<Cell> {
    let now = now_ms();
    let guard = READINGS.lock().unwrap_or_else(|e| e.into_inner());
    let all: Vec<Cell> = roster()
        .into_iter()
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
                weekly: weekly(id, &windows),
                measured: if windows.is_empty() {
                    crate::gateway::relay_measured(id)
                } else {
                    None
                },
                note: if windows.is_empty() {
                    empty_note(id).into()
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
    let picked: Vec<Cell> = all
        .iter()
        .filter(|c| pick.contains(&c.id))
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

    fn w(label: &str, used: f64, soft: bool) -> Value {
        json!({ "label": label, "usedPercent": used, "soft": soft })
    }

    #[test]
    fn claude_means_the_session_even_when_the_week_is_fuller() {
        let ws = [
            w("current session", 10.0, false),
            w("weekly · all models", 60.0, false),
        ];
        assert_eq!(headline("claude", &ws), Some(0));
        assert_eq!(weekly("claude", &ws), Some(1));
    }

    #[test]
    fn claude_spend_is_the_ring_only_when_there_is_no_session() {
        let spend = [json!({"id":"spend","label":"spend limit","usedPercent":1.5})];
        assert_eq!(headline("claude", &spend), Some(0));
        let both = [
            json!({"id":"session","label":"current session","usedPercent":10.0}),
            json!({"id":"spend","label":"spend limit","usedPercent":80.0}),
        ];
        assert_eq!(headline("claude", &both), Some(0));
        let work =
            [json!({"id":"session@work","label":"work · current session","usedPercent":4.0})];
        assert_eq!(headline("claude", &work), Some(0));
    }

    #[test]
    fn claude_weekly_is_found_by_id_even_when_the_label_names_a_model() {
        let ws = [json!({"id":"weekly_all","label":"weekly · Fable","usedPercent":4.0})];
        assert_eq!(weekly("claude", &ws), Some(0));
    }

    #[test]
    fn a_missing_declared_window_is_a_dash_not_a_stand_in() {
        assert_eq!(
            headline("claude", &[w("weekly · all models", 60.0, false)]),
            None
        );
    }

    #[test]
    fn codex_means_its_first_window_and_cursor_its_included_usage() {
        let codex = [w("5-hour", 20.0, false), w("weekly", 90.0, false)];
        assert_eq!(headline("codex", &codex), Some(0));
        assert_eq!(weekly("codex", &codex), Some(1));
        let cursor = [
            json!({ "id": "auto", "label": "monthly · auto", "usedPercent": 30.0, "soft": false }),
            w("monthly · named models", 90.0, true),
        ];
        assert_eq!(headline("cursor", &cursor), Some(0));
        let enterprise =
            [json!({ "id": "included", "label": "monthly · included usage", "usedPercent": 15.0 })];
        assert_eq!(headline("cursor", &enterprise), Some(0));
        assert_eq!(weekly("cursor", &cursor), None);
    }

    #[test]
    fn antigravity_reads_the_tightest_lane_with_room() {
        let ws = [
            w("Gemini · 5-hour", 100.0, false),
            w("Gemini · weekly", 40.0, false),
            w("Claude/GPT · 5-hour", 90.0, true),
        ];
        assert_eq!(headline("antigravity", &ws), Some(1));
        assert_eq!(weekly("antigravity", &ws), Some(1));
        let spent = [
            w("Gemini · 5-hour", 100.0, false),
            w("Gemini · weekly", 100.0, false),
        ];
        assert_eq!(headline("antigravity", &spent), Some(0));
    }

    /// The notch carries relay-measured usage in the same shape as Agent Usage.
    #[test]
    fn a_cell_carries_measured_usage() {
        let m = json!({ "tokens5h": 1, "requests5h": 1, "tokens7d": 1, "requests7d": 1 });
        let cell = Cell {
            id: "copilot".into(),
            label: "Copilot".into(),
            status: "none".into(),
            windows: vec![],
            headline: None,
            weekly: None,
            measured: Some(m.clone()),
            fetched_at: 0,
            note: String::new(),
            state: "idle".into(),
        };
        assert_eq!(serde_json::to_value(&cell).unwrap()["measured"], m);
    }

    #[test]
    fn nothing_read_is_no_headline() {
        assert_eq!(headline("copilot", &[]), None);
        let free = [
            json!({"id": "completions", "usedPercent": 2.0, "soft": false}),
            json!({"id": "chat", "usedPercent": 16.0, "soft": false}),
        ];
        assert_eq!(headline("copilot", &free), Some(1));
        let paid = [
            json!({"id": "chat", "usedPercent": 0.0, "soft": true}),
            json!({"id": "premium_interactions", "usedPercent": 40.0, "soft": false}),
        ];
        assert_eq!(headline("copilot", &paid), Some(1));
    }

    #[test]
    fn only_connected_tools_get_a_ring() {
        assert_eq!(roster_of(&["copilot", "claude"]), vec!["claude", "copilot"]);
        assert_eq!(roster_of(&["claude", "unknown"]), vec!["claude"]);
        assert!(roster_of(&[]).is_empty());
    }
}
