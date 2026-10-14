//! Per-agent usage, plans, and limit-aware routing for Agent Mode.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::store::now_ms;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const WEEK_MS: u64 = 7 * DAY_MS;

/// How long a limit error keeps an agent out of preferred routing.
const COOLDOWN_MS: u64 = 30 * 60 * 1000;

/// Consecutive failures before an agent is treated as down rather than unlucky.
const ERROR_STREAK: usize = 2;

/// How long a broken agent sits out. Shorter than a quota cooldown - it is a
/// guess that something is wrong, not a provider telling us so.
const ERROR_COOLDOWN_MS: u64 = 5 * 60 * 1000;

// ---- pipeline call log (our own traffic through the agents) ----

fn log_path() -> PathBuf {
    crate::paths::app_data_dir().join("agent-usage.json")
}

/// In-memory copy of the log, written through on every record.
static LOG: Mutex<Option<Value>> = Mutex::new(None);

/// A snapshot with the time it was taken, so a reader can judge staleness.
type Cached<T> = (u64, Option<T>);

/// One measured Claude window: `(start, input, output)`.
type Window = (u64, u64, u64);

/// Windows measured from one transcript, with when they were measured.
type Measured = (u64, Vec<Window>);

/// Cached live provider snapshots ([`live_cached`]) and Codex rate limits.
static LIVE_SNAPS: Mutex<Option<HashMap<&'static str, Cached<Value>>>> = Mutex::new(None);
static CODEX_RL_SNAP: Mutex<Option<Cached<Value>>> = Mutex::new(None);
static CLAUDE_MEASURED: Mutex<Option<HashMap<PathBuf, Measured>>> = Mutex::new(None);

/// Drop cached provider snapshots so the next [`usage`] call re-reads quotas.
///
/// Every cache lock here is taken poisoned-or-not: one panic in a provider
/// fetch would otherwise wedge Refresh for the rest of the process.
pub fn invalidate_usage_cache() {
    *LIVE_SNAPS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *CODEX_RL_SNAP.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *CLAUDE_MEASURED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn with_log<R>(f: impl FnOnce(&mut Value) -> R) -> R {
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(
            std::fs::read_to_string(log_path())
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| json!({})),
        );
    }
    f(guard.as_mut().unwrap())
}

fn save_log(log: &Value) {
    let p = log_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(body) = serde_json::to_string(log) {
        let _ = std::fs::write(p, body);
    }
}

/// Record one pipeline call: `"ok"`, `"limit"`, or `"error"`.
pub fn record(agent_id: &str, outcome: &str) {
    let now = now_ms();
    with_log(|log| {
        let entry = &mut log[agent_id];
        if !entry.is_object() {
            *entry = json!({ "calls": [] });
        }
        if let Some(calls) = entry["calls"].as_array_mut() {
            calls.push(json!([now, outcome]));
            calls.retain(|c| c[0].as_u64().unwrap_or(0) > now.saturating_sub(WEEK_MS));
        }
        if outcome == "limit" {
            entry["cooldownUntil"] = json!(now + COOLDOWN_MS);
        } else if outcome == "error" && trailing_errors(entry) >= ERROR_STREAK {
            // An agent that fails every time was still being picked first on every
            // run, so each run opened by burning an attempt on it.
            entry["cooldownUntil"] = json!(now + ERROR_COOLDOWN_MS);
        }
        save_log(log);
    });
}

/// Agents whose provider reports no quota: their usage is what our own turns
/// through the connected CLI spent, measured from this log.
const RELAY_MEASURED: [&str; 1] = ["copilot"];

/// Record the tokens one of our turns spent on an agent.
pub fn record_tokens(agent_id: &str, tokens: u64) {
    if tokens == 0 || !RELAY_MEASURED.contains(&agent_id) {
        return;
    }
    with_log(|log| {
        push_tokens(&mut log[agent_id], now_ms(), tokens);
        save_log(log);
    });
}

/// Append one turn's tokens to an agent's log entry, keeping a week.
fn push_tokens(entry: &mut Value, now: u64, tokens: u64) {
    if !entry.is_object() {
        *entry = json!({ "calls": [] });
    }
    if !entry["tokens"].is_array() {
        entry["tokens"] = json!([]);
    }
    if let Some(rows) = entry["tokens"].as_array_mut() {
        rows.push(json!([now, tokens]));
        rows.retain(|r| r[0].as_u64().unwrap_or(0) > now.saturating_sub(WEEK_MS));
    }
}

/// Our turns through a relay-measured agent, in the Claude `measured` shape.
/// `None` for every other agent, or before the first turn.
pub fn relay_measured(agent_id: &str) -> Option<Value> {
    if !RELAY_MEASURED.contains(&agent_id) {
        return None;
    }
    let now = now_ms();
    with_log(|log| measured_of(&log[agent_id]["tokens"], now))
}

fn measured_of(rows: &Value, now: u64) -> Option<Value> {
    let rows = rows.as_array()?;
    let since = |ms: u64| {
        rows.iter()
            .filter(|r| r[0].as_u64().unwrap_or(0) > now.saturating_sub(ms))
            .fold((0u64, 0u64), |(t, n), r| {
                (t + r[1].as_u64().unwrap_or(0), n + 1)
            })
    };
    let (t5, r5) = since(5 * 60 * 60 * 1000);
    let (t7, r7) = since(WEEK_MS);
    (r7 > 0).then(|| {
        json!({
            "tokens5h": t5, "requests5h": r5,
            "tokens7d": t7, "requests7d": r7,
            "source": "chats",
        })
    })
}

/// How many calls in a row this agent has failed. Any success resets it.
fn trailing_errors(entry: &Value) -> usize {
    entry["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .take_while(|c| c[1].as_str() == Some("error"))
        .count()
}

/// Provider window this full counts as quota over for routing.
const EXHAUSTED_PCT: f64 = 95.0;

/// Agents the provider already says are out of budget.
pub fn exhausted() -> Vec<String> {
    crate::acp::AGENTS
        .iter()
        .filter(|a| windows_exhausted_until(&provider_windows(a.id)).is_some())
        .map(|a| a.id.to_string())
        .collect()
}

/// Agents to steer around (cooldown or quota over).
pub fn cooling() -> Vec<String> {
    let now = now_ms();
    let mut out: Vec<String> = with_log(|log| {
        log.as_object()
            .into_iter()
            .flatten()
            .filter(|(_, e)| e["cooldownUntil"].as_u64().is_some_and(|t| t > now))
            .map(|(id, _)| id.clone())
            .collect()
    });
    for id in exhausted() {
        if !out.iter().any(|x| x == &id) {
            out.push(id);
        }
    }
    out
}

/// When provider windows say quota over, until the latest reset.
fn windows_exhausted_until(windows: &[Value]) -> Option<u64> {
    windows
        .iter()
        .filter(|w| w["soft"] != true)
        .filter(|w| w["usedPercent"].as_f64().unwrap_or(0.0) >= EXHAUSTED_PCT)
        .map(|w| {
            w["resetsAt"]
                .as_u64()
                .unwrap_or_else(|| now_ms() + COOLDOWN_MS)
        })
        .max()
}

/// Provider-reported limit windows for one agent (cached) - the notch's rings.
pub fn provider_windows(agent_id: &str) -> Vec<Value> {
    match agent_id {
        "codex" => codex_rate_limits_cached()
            .map(|rl| codex_windows(&rl))
            .unwrap_or_default(),
        "claude" => claude_cached_windows(),
        "cursor" => live_cached("cursor", cursor_live_fetch)
            .map(|v| cursor_windows(&v))
            .unwrap_or_default(),
        "antigravity" => live_cached("antigravity", antigravity_live_fetch)
            .map(|v| antigravity_windows(&v))
            .unwrap_or_default(),
        "copilot" => copilot_quota_windows(),
        _ => vec![],
    }
}

/// Copilot CLI's quota cache. The comment header is not JSON.
fn strip_leading_comments(text: &str) -> &str {
    let mut rest = text;
    loop {
        let trimmed = rest.trim_start();
        if let Some(after) = trimmed.strip_prefix("//") {
            rest = after.split_once('\n').map(|(_, tail)| tail).unwrap_or("");
        } else {
            return trimmed;
        }
    }
}

/// `~/Library/Caches/copilot` on macOS, `%LOCALAPPDATA%\copilot` on Windows,
/// `~/.cache/copilot` elsewhere — the directory the Copilot CLI names itself.
fn copilot_cache_file() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        crate::paths::home_dir()
            .join("Library")
            .join("Caches")
            .join("copilot")
            .join("copilot-user-cache.json")
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| crate::paths::home_dir().join("AppData").join("Local"))
            .join("copilot")
            .join("copilot-user-cache.json")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        crate::paths::home_dir()
            .join(".cache")
            .join("copilot")
            .join("copilot-user-cache.json")
    }
}

fn copilot_signed_in_login() -> Option<String> {
    let path = crate::paths::home_dir()
        .join(".copilot")
        .join("config.json");
    let text = std::fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(strip_leading_comments(&text)).ok()?;
    v["lastLoggedInUser"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The user record Copilot last fetched: the signed-in login when the cache
/// has it, otherwise the newest entry.
fn copilot_response_from_cache(text: &str, login: Option<&str>) -> Option<Value> {
    let v: Value = serde_json::from_str(strip_leading_comments(text)).ok()?;
    let entries = v["copilotUserCache"].as_object()?;
    let mut matched: Option<(&str, &Value)> = None;
    let mut newest: Option<(&str, &Value)> = None;
    for ent in entries.values() {
        let resp = ent.get("response")?;
        if !resp.is_object() {
            continue;
        }
        let at = ent["retrievedAt"].as_str().unwrap_or("");
        if login.is_some_and(|name| resp["login"].as_str() == Some(name))
            && matched.is_none_or(|(prev, _)| at >= prev)
        {
            matched = Some((at, resp));
        }
        if newest.is_none_or(|(prev, _)| at >= prev) {
            newest = Some((at, resp));
        }
    }
    matched.or(newest).map(|(_, resp)| resp.clone())
}

fn copilot_user() -> Option<Value> {
    let text = std::fs::read_to_string(copilot_cache_file()).ok()?;
    copilot_response_from_cache(&text, copilot_signed_in_login().as_deref())
}

/// Gauge rows from Copilot's `quota_snapshots`. `percent_remaining` becomes
/// used, matching the other rings. A snapshot with no allowance (entitlement
/// 0, not unlimited) is skipped — free plans report premium that way, and
/// treating it as 100% used would light the ring for a quota the plan does
/// not have.
fn copilot_windows(user: &Value) -> Vec<Value> {
    let resets = user["quota_reset_date_utc"]
        .as_str()
        .and_then(iso_ms)
        .or_else(|| user["quota_reset_date"].as_str().and_then(iso_ms));
    let snaps = &user["quota_snapshots"];
    let mut out = Vec::new();
    for (id, label) in [
        ("chat", "chat"),
        ("completions", "completions"),
        ("premium_interactions", "premium requests"),
    ] {
        let snap = &snaps[id];
        if !snap.is_object() {
            continue;
        }
        let unlimited = snap["unlimited"] == true;
        let entitlement = snap["entitlement"].as_f64().unwrap_or(0.0);
        if !unlimited && entitlement <= 0.0 {
            continue;
        }
        let remaining = snap["percent_remaining"].as_f64().unwrap_or(100.0);
        out.push(json!({
            "id": id,
            "label": label,
            "usedPercent": (100.0 - remaining).clamp(0.0, 100.0),
            "resetsAt": resets,
            // An unlimited pool is not a budget the agent can run out of.
            "soft": unlimited,
        }));
    }
    out
}

fn copilot_quota_windows() -> Vec<Value> {
    copilot_user()
        .map(|u| copilot_windows(&u))
        .unwrap_or_default()
}

fn copilot_plan_name(user: &Value) -> Option<String> {
    let sku = user["access_type_sku"].as_str().unwrap_or("");
    if sku.contains("free") {
        return Some("Free".into());
    }
    user["copilot_plan"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(title_case)
}

// ---- provider files: plans and rate-limit windows ----

/// Newest Codex rollout files, most recent first.
fn newest_rollouts(limit: usize) -> Vec<PathBuf> {
    let root = crate::paths::home_dir().join(".codex").join("sessions");
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|f| f.starts_with("rollout-") && f.ends_with(".jsonl"))
            {
                if let Ok(m) = ent.metadata() {
                    files.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), p));
                }
            }
        }
    }
    // newest first
    files.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    files.into_iter().take(limit).map(|(_, p)| p).collect()
}

/// [`codex_rate_limits`] behind a 60s cache.
fn codex_rate_limits_cached() -> Option<Value> {
    let now = now_ms();
    let mut guard = CODEX_RL_SNAP.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, rl)) = guard.as_ref() {
        if now.saturating_sub(*at) < 60_000 {
            return rl.clone();
        }
    }
    let rl = codex_rate_limits();
    *guard = Some((now, rl.clone()));
    rl
}

/// Last `rate_limits` object in the newest Codex rollout.
fn codex_rate_limits() -> Option<Value> {
    for path in newest_rollouts(3) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines().rev() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if v["type"].as_str() != Some("event_msg")
                || v["payload"]["type"].as_str() != Some("token_count")
            {
                continue;
            }
            let rl = &v["payload"]["rate_limits"];
            if rl.is_object() {
                return Some(rl.clone());
            }
        }
    }
    None
}

/// "300 minutes" → "5-hour window", "10080" → "weekly window".
fn window_label(minutes: u64) -> String {
    if minutes >= 10_080 {
        "weekly".into()
    } else if minutes >= 1_440 {
        "daily".into()
    } else {
        format!("{}-hour", minutes.div_ceil(60))
    }
}

/// Codex `rate_limits` windows as the gauge rows the UI renders.
fn codex_windows(rl: &Value) -> Vec<Value> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|k| {
            let w = &rl[*k];
            let used = w["used_percent"].as_f64()?;
            let minutes = w["window_minutes"].as_u64().unwrap_or(0);
            let resets = w["resets_at"]
                .as_u64()
                .map(|s| s * 1000) // epoch seconds → ms
                .or_else(|| w["resets_in_seconds"].as_u64().map(|s| now_ms() + s * 1000));
            Some(json!({
                "label": window_label(minutes),
                "usedPercent": used,
                "resetsAt": resets,
            }))
        })
        .collect()
}

/// "plus" → "Plus" - plan ids are lowercase in every provider file.
fn title_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Codex plan: the fresh `rate_limits.plan_type` when a session reported one,
fn codex_plan(rl: Option<&Value>) -> Option<String> {
    if let Some(p) = rl.and_then(|r| r["plan_type"].as_str()) {
        return Some(title_case(p));
    }
    let auth = crate::paths::home_dir().join(".codex").join("auth.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(auth).ok()?).ok()?;
    let jwt = v["tokens"]["id_token"].as_str()?;
    let payload = jwt.split('.').nth(1)?;
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims["https://api.openai.com/auth"]["chatgpt_plan_type"]
        .as_str()
        .map(title_case)
}

/// Claude plan from `~/.claude.json` `organizationType`, prefix stripped.
fn claude_plan() -> Option<String> {
    let p = crate::paths::home_dir().join(".claude.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
    let t = v["oauthAccount"]["organizationType"].as_str()?;
    Some(title_case(t.strip_prefix("claude_").unwrap_or(t)))
}

// ---- live provider usage (each tool's own usage source, user's own sign-in) ----

/// One cache for all live snapshots. A miss is remembered too, for a minute:
/// a signed-out CLI or a closed IDE otherwise costs a fresh timeout on every
/// [`usage`] call, and three of those in a row is what makes the panel hang
/// with no bars. Refresh clears this, so a retry is always one click away.
fn live_cached(key: &'static str, fetch: fn() -> Option<Value>) -> Option<Value> {
    let now = now_ms();
    {
        let mut guard = LIVE_SNAPS.lock().unwrap_or_else(|e| e.into_inner());
        let snaps = guard.get_or_insert_with(HashMap::new);
        if let Some((at, v)) = snaps.get(key) {
            let ttl = if v.is_some() { 300_000 } else { 60_000 };
            if now.saturating_sub(*at) < ttl {
                return v.clone();
            }
        }
    }
    let v = fetch();
    let mut guard = LIVE_SNAPS.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(HashMap::new)
        .insert(key, (now, v.clone()));
    v
}

/// The status is what tells a signed-out account (401) from an outage.
fn http_get_status(url: &str, headers: &[(&str, &str)]) -> (Option<u16>, Option<Value>) {
    let mut req = ureq::get(url)
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(6)))
        .http_status_as_error(false)
        .build()
        .header("User-Agent", "OpenPrompt");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let Ok(mut resp) = req.call() else {
        return (None, None);
    };
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_json::<Value>().ok();
    (Some(status), body.filter(|_| status < 400))
}

// -- Claude: the endpoint behind the /usage screen --

/// Claude Code's public OAuth client and the token endpoint it refreshes against.
const CLAUDE_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLAUDE_OAUTH_CLIENT: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const CLAUDE_OAUTH_BETA: &str = "oauth-2025-04-20";
/// Refresh this long before the access token's own expiry, so a poll never
/// sends a token that dies mid-request.
const CLAUDE_REFRESH_SKEW_MS: u64 = 120_000;
/// A refresh token Anthropic has rejected stays rejected. Asking again every
/// minute does not sign Claude Code back in.
const CLAUDE_DEAD_GRANT_MS: u64 = 10 * 60_000;

/// Until when a rejected Claude refresh token should not be tried again.
static CLAUDE_GRANT_DEAD_UNTIL: Mutex<u64> = Mutex::new(0);

/// Where the blob we just read lives, so a refresh is written back to the
/// same place Claude Code will read on its next start.
#[derive(Clone, Copy)]
enum ClaudeStore {
    /// macOS only: elsewhere Claude Code keeps the blob in a file.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Keychain,
    File,
}

struct LoadedClaude {
    store: ClaudeStore,
    blob: Value,
    /// The credentials file this blob was read from, when it lives in a file.
    file: PathBuf,
}

enum ClaudeRefresh {
    Ready(String),
    /// The refresh token itself was rejected. `/login` is the only fix.
    Dead,
    /// Network or a transient HTTP error. Not evidence of being signed out.
    Later,
}

/// Parse Claude Code's OAuth blob (file or keychain JSON) for a bearer token.
#[cfg(test)]
fn oauth_token_from_credentials(raw: &str) -> Option<String> {
    let v: Value = serde_json::from_str(raw).ok()?;
    v["claudeAiOauth"]["accessToken"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn credentials_file() -> std::path::PathBuf {
    crate::paths::home_dir()
        .join(".claude")
        .join(".credentials.json")
}

fn read_credentials_at(path: &std::path::Path) -> Result<Option<Value>, ()> {
    match std::fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(v) if v.get("claudeAiOauth").is_some() => Ok(Some(v)),
            _ => Ok(None),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// `.credentials.json` is what the CLI writes. `credentials.json` is the same
/// blob under the other name some installs use.
fn read_credentials_dir(dir: &std::path::Path) -> Result<Option<(PathBuf, Value)>, ()> {
    let mut failed = false;
    for name in [".credentials.json", "credentials.json"] {
        let path = dir.join(name);
        match read_credentials_at(&path) {
            Ok(Some(blob)) => return Ok(Some((path, blob))),
            Ok(None) => {}
            Err(()) => failed = true,
        }
    }
    if failed {
        Err(())
    } else {
        Ok(None)
    }
}

/// Claude Code's OAuth blob: login keychain on macOS (item
/// `Claude Code-credentials`), else `~/.claude/.credentials.json`.
/// `Ok(None)` nobody is signed in. `Err` the store could not be read, which
/// is not evidence of being signed out.
fn load_claude_blob() -> Result<Option<LoadedClaude>, ()> {
    #[cfg(target_os = "macos")]
    {
        match keychain_credentials() {
            Ok(Some(raw)) => {
                if let Ok(blob) = serde_json::from_str::<Value>(&raw) {
                    if blob.get("claudeAiOauth").is_some() {
                        return Ok(Some(LoadedClaude {
                            store: ClaudeStore::Keychain,
                            blob,
                            file: credentials_file(),
                        }));
                    }
                }
            }
            Ok(None) => {}
            Err(()) => {
                return match read_credentials_dir(&crate::paths::home_dir().join(".claude")) {
                    Ok(Some((file, blob))) => Ok(Some(LoadedClaude {
                        store: ClaudeStore::File,
                        blob,
                        file,
                    })),
                    Ok(None) => Err(()),
                    Err(()) => Err(()),
                };
            }
        }
    }
    match read_credentials_dir(&crate::paths::home_dir().join(".claude")) {
        Ok(Some((file, blob))) => Ok(Some(LoadedClaude {
            store: ClaudeStore::File,
            blob,
            file,
        })),
        Ok(None) => Ok(None),
        Err(()) => Err(()),
    }
}

/// An access token that is still inside its expiry, skew included.
/// A blob with no `expiresAt` is used as-is until a usage call rejects it.
fn json_epoch_ms(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_i64().filter(|n| *n > 0).map(|n| n as u64))
        .or_else(|| v.as_f64().filter(|n| *n > 0.0).map(|n| n as u64))
        .unwrap_or(0)
}

fn claude_access_fresh(oauth: &Value, now: u64) -> Option<String> {
    let token = oauth["accessToken"].as_str().filter(|t| !t.is_empty())?;
    let exp = json_epoch_ms(&oauth["expiresAt"]);
    if exp == 0 || exp > now.saturating_add(CLAUDE_REFRESH_SKEW_MS) {
        Some(token.to_string())
    } else {
        None
    }
}

fn json_u64(v: &Value, key: &str) -> Option<u64> {
    let n = v.get(key)?;
    n.as_u64().or_else(|| n.as_f64().map(|f| f as u64))
}

/// Fold a token-endpoint response into Claude Code's `claudeAiOauth` object.
fn apply_oauth_refresh(oauth: &mut Value, tokens: &Value, now: u64) -> Option<String> {
    let access = tokens["access_token"].as_str().filter(|s| !s.is_empty())?;
    oauth["accessToken"] = json!(access);
    if let Some(refresh) = tokens["refresh_token"].as_str().filter(|s| !s.is_empty()) {
        oauth["refreshToken"] = json!(refresh);
    }
    if let Some(secs) = json_u64(tokens, "expires_in") {
        oauth["expiresAt"] = json!(now.saturating_add(secs.saturating_mul(1000)));
    }
    if let Some(secs) = json_u64(tokens, "refresh_token_expires_in") {
        oauth["refreshTokenExpiresAt"] = json!(now.saturating_add(secs.saturating_mul(1000)));
    }
    Some(access.to_string())
}

fn oauth_refresh_rejected(status: u16, body: &Value) -> bool {
    matches!(status, 400 | 401) && body["error"].as_str() == Some("invalid_grant")
}

fn http_post_json(url: &str, headers: &[(&str, &str)], body: &Value) -> (Option<u16>, Value) {
    let payload = body.to_string();
    let mut req = ureq::post(url)
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(8)))
        .http_status_as_error(false)
        .build()
        .header("User-Agent", "OpenPrompt")
        .header("Content-Type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let Ok(resp) = req.send(payload.as_bytes()) else {
        return (None, Value::Null);
    };
    let status = resp.status().as_u16();
    let raw = resp.into_body().read_to_string().unwrap_or_default();
    let parsed = serde_json::from_str(&raw).unwrap_or(Value::Null);
    (Some(status), parsed)
}

/// Mint a new access token from the stored refresh token and write it back
/// into `blob`. Does not log the tokens.
fn refresh_claude_blob(blob: &mut Value) -> ClaudeRefresh {
    let now = now_ms();
    {
        let until = CLAUDE_GRANT_DEAD_UNTIL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *until > now {
            return ClaudeRefresh::Dead;
        }
    }
    let Some(refresh) = blob["claudeAiOauth"]["refreshToken"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        return ClaudeRefresh::Dead;
    };
    let (status, body) = http_post_json(
        CLAUDE_TOKEN_URL,
        &[("anthropic-beta", CLAUDE_OAUTH_BETA)],
        &json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh,
            "client_id": CLAUDE_OAUTH_CLIENT,
        }),
    );
    let Some(status) = status else {
        return ClaudeRefresh::Later;
    };
    if oauth_refresh_rejected(status, &body) {
        *CLAUDE_GRANT_DEAD_UNTIL
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = now.saturating_add(CLAUDE_DEAD_GRANT_MS);
        crate::paths::log_line("claude: stored sign-in was rejected; run claude and /login");
        return ClaudeRefresh::Dead;
    }
    if status >= 400 {
        return ClaudeRefresh::Later;
    }
    let mut oauth = blob["claudeAiOauth"].clone();
    let Some(access) = apply_oauth_refresh(&mut oauth, &body, now) else {
        return ClaudeRefresh::Later;
    };
    blob["claudeAiOauth"] = oauth;
    ClaudeRefresh::Ready(access)
}

fn save_claude_blob(store: ClaudeStore, file: &std::path::Path, blob: &Value) -> bool {
    let Ok(text) = serde_json::to_string(blob) else {
        return false;
    };
    let saved = match store {
        ClaudeStore::Keychain => save_keychain(&text),
        ClaudeStore::File => save_credentials_file(file, &text),
    };
    if !saved {
        // One retry: a rotated refresh token that never lands leaves the
        // next `claude` start with the old, now-dead grant.
        return match store {
            ClaudeStore::Keychain => save_keychain(&text),
            ClaudeStore::File => save_credentials_file(file, &text),
        };
    }
    true
}

fn save_credentials_file(path: &std::path::Path, text: &str) -> bool {
    let Some(dir) = path.parent() else {
        return false;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).is_ok()
}

#[cfg(target_os = "macos")]
fn save_keychain(text: &str) -> bool {
    let account = keychain_account().unwrap_or_else(|| std::env::var("USER").unwrap_or_default());
    if account.is_empty() {
        return false;
    }
    std::process::Command::new("security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            "Claude Code-credentials",
            "-a",
            &account,
            "-w",
            text,
        ])
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(not(target_os = "macos"))]
fn save_keychain(_text: &str) -> bool {
    false
}

/// Account name on the Claude Code keychain item (`"acct"<blob>="…"`).
#[cfg(any(target_os = "macos", test))]
fn keychain_account_from(text: &str) -> Option<String> {
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("\"acct\"") else {
            continue;
        };
        let Some(i) = rest.find("=\"") else {
            continue;
        };
        let v = &rest[i + 2..];
        let Some(end) = v.find('"') else {
            continue;
        };
        if end > 0 {
            return Some(v[..end].to_string());
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn keychain_account() -> Option<String> {
    let out = std::process::Command::new("security")
        .args(["find-generic-password", "-s", "Claude Code-credentials"])
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    keychain_account_from(&text)
}

fn clear_dead_grant() {
    *CLAUDE_GRANT_DEAD_UNTIL
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = 0;
}

/// A bearer token Claude Code would send, refreshing first when the stored
/// access token is expired. The new tokens are written back so the next
/// `claude` start sees them too. An expired token is never sent: the usage
/// endpoint answers it with 429, which reads as a rate limit rather than a
/// sign-in that needs renewing.
fn claude_bearer(
    store: ClaudeStore,
    file: &std::path::Path,
    blob: &mut Value,
    dir: &std::path::Path,
) -> Result<String, ClaudeRefresh> {
    let now = now_ms();
    if let Some(token) = claude_access_fresh(&blob["claudeAiOauth"], now) {
        clear_dead_grant();
        return Ok(token);
    }
    match refresh_claude_blob(blob) {
        ClaudeRefresh::Ready(token) => {
            if !save_claude_blob(store, file, blob) {
                crate::paths::log_line("claude: refreshed sign-in could not be saved");
            }
            clear_dead_grant();
            Ok(token)
        }
        ClaudeRefresh::Later => {
            if renew_claude_cli(dir) {
                if let Ok(Some(reloaded)) = load_claude_dir(dir) {
                    *blob = reloaded.blob;
                    if let Some(token) = claude_access_fresh(&blob["claudeAiOauth"], now_ms()) {
                        clear_dead_grant();
                        return Ok(token);
                    }
                }
            }
            Err(ClaudeRefresh::Later)
        }
        other => Err(other),
    }
}

/// Claude Code's login-keychain item. `Ok(None)` only when the item is absent;
/// a denied or failed `security` call is `Err`.
#[cfg(target_os = "macos")]
fn keychain_credentials() -> Result<Option<String>, ()> {
    let out = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            "Claude Code-credentials",
            "-w",
        ])
        .output()
        .map_err(|_| ())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return if err.contains("could not be found") {
            Ok(None)
        } else {
            Err(())
        };
    }
    let s = String::from_utf8(out.stdout).map_err(|_| ())?;
    let s = s.trim();
    Ok((!s.is_empty()).then(|| s.to_string()))
}

/// What to tell the user when Claude Code has no usable sign-in. Claude Code
/// itself says "OAuth session expired and could not be refreshed" at run time;
/// this is found *before* the run, from the same token the usage screen uses.
pub const CLAUDE_SIGN_IN: &str =
    "Claude Code's sign-in has expired. Run `claude` in a terminal and `/login`, then Refresh.";

fn claude_usage(token: &str) -> (Option<u16>, Option<Value>) {
    http_get_status(
        "https://api.anthropic.com/api/oauth/usage",
        &[
            ("Authorization", &format!("Bearer {token}")),
            ("anthropic-beta", CLAUDE_OAUTH_BETA),
        ],
    )
}

fn note_claude_usage(status: Option<u16>, body: Option<Value>) -> Option<Value> {
    match status {
        // 403 is access denied, not proof the sign-in is gone.
        Some(401) => {
            crate::acp::note_auth_error("claude", Some(CLAUDE_SIGN_IN));
        }
        Some(s) if s < 400 => {
            crate::acp::note_auth_error("claude", None);
        }
        _ => {}
    }
    body
}

/// Endpoint behind Claude Code's `/usage` screen. An expired access token is
/// refreshed with the stored refresh token and written back to the same
/// keychain item or credentials file Claude Code reads, so the CLI is not
/// left holding a dead grant. A rejected refresh token is the same "run
/// `/login`" state the CLI shows. A good answer clears that note.
fn claude_live_fetch() -> Option<Value> {
    // The Claude app's Usage screen is this sign-in. Claude Code's own
    // credential file can be a different account and sit at 0% while the
    // app shows a real session.
    if let Some(token) = crate::claude_desktop::access_token() {
        let (status, body) = claude_usage(&token);
        if matches!(status, Some(s) if s < 400) {
            if let Some(body) = body {
                if !claude_windows(&body).is_empty() {
                    crate::acp::note_auth_error("claude", None);
                    return Some(body);
                }
            }
        }
    }
    let dirs = claude_profile_dirs();
    if dirs.len() <= 1 {
        let dir = dirs
            .first()
            .cloned()
            .unwrap_or_else(|| crate::paths::home_dir().join(".claude"));
        return fetch_claude_or_cli(&dir);
    }
    let mut windows = Vec::new();
    for dir in &dirs {
        let Some(body) = fetch_claude_or_cli(dir) else {
            continue;
        };
        let mut part = claude_windows(&body);
        if let Some(slug) = claude_profile_slug(dir) {
            for w in &mut part {
                if let Some(id) = w["id"].as_str().map(str::to_string) {
                    w["id"] = json!(format!("{id}@{slug}"));
                }
                if let Some(label) = w["label"].as_str() {
                    w["label"] = json!(format!("{slug} · {label}"));
                }
            }
        }
        windows.extend(part);
    }
    (!windows.is_empty()).then(|| json!({ "openpromptProfiles": true, "windows": windows }))
}

fn fetch_claude_or_cli(dir: &std::path::Path) -> Option<Value> {
    let body = fetch_claude_dir(dir);
    if body.as_ref().is_some_and(|v| !claude_windows(v).is_empty()) {
        return body;
    }
    // A known signed-out account, or a secondary profile, does not get a
    // `claude /usage` process. That command is the fallback when the endpoint
    // for the default account answered nothing.
    if claude_profile_slug(dir).is_some() || crate::acp::auth_error_of("claude").is_some() {
        return body;
    }
    claude_cli_body(dir).or(body)
}

fn fetch_claude_dir(dir: &std::path::Path) -> Option<Value> {
    let LoadedClaude {
        store,
        file,
        mut blob,
    } = match load_claude_dir(dir) {
        Ok(Some(loaded)) => loaded,
        Ok(None) => {
            if claude_profile_slug(dir).is_none() {
                crate::acp::note_auth_error(
                    "claude",
                    Some("Claude Code isn't signed in. Run `claude` in a terminal and `/login`, then Refresh."),
                );
            }
            return None;
        }
        // unreadable is unknown, not signed out: say nothing
        Err(()) => return None,
    };
    let token = match claude_bearer(store, &file, &mut blob, dir) {
        Ok(token) => token,
        Err(ClaudeRefresh::Dead) => {
            if claude_profile_slug(dir).is_none() {
                crate::acp::note_auth_error("claude", Some(CLAUDE_SIGN_IN));
            }
            return None;
        }
        Err(_) => return None,
    };
    let (mut status, mut body) = claude_usage(&token);
    // A token that still looked fresh was refused. One refresh, then stop.
    // 403 is not a dead sign-in, so it is not refreshed away.
    if matches!(status, Some(401)) {
        match refresh_claude_blob(&mut blob) {
            ClaudeRefresh::Ready(next) => {
                if !save_claude_blob(store, &file, &blob) {
                    crate::paths::log_line("claude: refreshed sign-in could not be saved");
                }
                let again = claude_usage(&next);
                status = again.0;
                body = again.1;
            }
            ClaudeRefresh::Dead => {
                if claude_profile_slug(dir).is_none() {
                    crate::acp::note_auth_error("claude", Some(CLAUDE_SIGN_IN));
                }
                return None;
            }
            ClaudeRefresh::Later => return None,
        }
    }
    note_claude_usage(status, body)
}

/// Last time a `claude -p` renewal was started, so a token that will not
/// renew is not launched on every poll.
static CLAUDE_RENEW_AT: Mutex<u64> = Mutex::new(0);

fn claude_cli_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    }
}

fn claude_desktop_owned(path: &std::path::Path) -> bool {
    let s = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    s.contains("\\anthropicclaude\\")
        || s.contains("\\windowsapps\\")
        || s.contains("\\claude\\claude-code\\")
}

fn claude_in_dir(dir: &std::path::Path) -> Option<PathBuf> {
    for name in claude_cli_names() {
        let path = dir.join(name);
        if path.is_file() && !claude_desktop_owned(&path) {
            return Some(path);
        }
    }
    let nested = dir
        .join("node_modules")
        .join("@anthropic-ai")
        .join("claude-code")
        .join("bin")
        .join(if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        });
    (nested.is_file() && !claude_desktop_owned(&nested)).then_some(nested)
}

/// The standalone Claude Code binary. The desktop app's copy keeps its token
/// somewhere else, so renewing with it would not update `~/.claude`.
fn claude_cli() -> Option<PathBuf> {
    let home = crate::paths::home_dir();
    let mut dirs = vec![
        home.join(".local").join("bin"),
        home.join(".claude").join("local"),
        home.join(".bun").join("bin"),
        home.join(".volta").join("bin"),
        home.join(".npm-global").join("bin"),
    ];
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("pnpm"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/usr/bin"));
    }
    let nvm = home.join(".nvm").join("versions").join("node");
    if let Ok(rd) = std::fs::read_dir(&nvm) {
        let mut versions: Vec<_> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for version in versions.into_iter().rev().take(8) {
            dirs.push(version.join("bin"));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.into_iter().find_map(|dir| claude_in_dir(&dir))
}

fn scrub_claude_env(cmd: &mut std::process::Command) {
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name == "CLAUDECODE" || name.starts_with("CLAUDE_CODE_") {
            cmd.env_remove(key);
        }
    }
}

fn usage_scratch() -> PathBuf {
    let path = crate::paths::app_data_dir().join("usage-scratch");
    let _ = std::fs::create_dir_all(&path);
    path
}

fn wait_child(child: &mut std::process::Child, timeout: std::time::Duration) -> bool {
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(_) => return false,
        }
    }
}

/// `claude -p` starts up, which is where an aged token is renewed, then exits
/// for want of a prompt. Only near expiry, and at most once every ten minutes.
fn renew_claude_cli(dir: &std::path::Path) -> bool {
    let now = now_ms();
    {
        let mut at = CLAUDE_RENEW_AT.lock().unwrap_or_else(|e| e.into_inner());
        if now.saturating_sub(*at) < 10 * 60_000 {
            return false;
        }
        *at = now;
    }
    let Some(cli) = claude_cli() else {
        return false;
    };
    let before = read_credentials_dir(dir)
        .ok()
        .flatten()
        .and_then(|(_, blob)| {
            let exp = json_epoch_ms(&blob["claudeAiOauth"]["expiresAt"]);
            (exp > 0).then_some(exp)
        });
    let mut cmd = crate::proc::command(&cli);
    cmd.arg("-p");
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    cmd.current_dir(usage_scratch());
    scrub_claude_env(&mut cmd);
    if claude_profile_slug(dir).is_some() {
        cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let _ = wait_child(&mut child, std::time::Duration::from_secs(30));
    let after = read_credentials_dir(dir)
        .ok()
        .flatten()
        .and_then(|(_, blob)| {
            let exp = json_epoch_ms(&blob["claudeAiOauth"]["expiresAt"]);
            (exp > 0).then_some(exp)
        });
    matches!((after, before), (Some(a), Some(b)) if a > b)
}

fn claude_cli_body(dir: &std::path::Path) -> Option<Value> {
    let cli = claude_cli()?;
    let mut cmd = crate::proc::command(&cli);
    cmd.args([
        "--print",
        "--no-session-persistence",
        "--strict-mcp-config",
        "/usage",
    ]);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::null());
    cmd.current_dir(usage_scratch());
    scrub_claude_env(&mut cmd);
    if claude_profile_slug(dir).is_some() {
        cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    let mut child = cmd.spawn().ok()?;
    let _ = wait_child(&mut child, std::time::Duration::from_secs(20));
    let mut text = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        use std::io::Read;
        let _ = stdout.read_to_string(&mut text);
    }
    let body = claude_usage_text_as_api(&text);
    (!claude_windows(&body).is_empty()).then_some(body)
}

/// `claude /usage` text, in the same shape as the OAuth usage response.
fn claude_usage_text_as_api(text: &str) -> Value {
    let mut limits = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Current ") else {
            continue;
        };
        let (kind, after) = if let Some(after) = rest.strip_prefix("session:") {
            ("session".to_string(), after.trim())
        } else if let Some(after) = rest.strip_prefix("week (") {
            let Some((name, after)) = after.split_once("):") else {
                continue;
            };
            (claude_week_kind(name.trim()), after.trim())
        } else {
            continue;
        };
        let Some(percent) = leading_percent(after) else {
            continue;
        };
        limits.push(json!({ "kind": kind, "percent": percent }));
    }
    json!({ "limits": limits })
}

fn claude_week_kind(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    if name == "all models" {
        return "weekly_all".into();
    }
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("weekly_{slug}")
}

fn leading_percent(text: &str) -> Option<f64> {
    let text = text.trim();
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    if end == 0 || !text[end..].starts_with('%') {
        return None;
    }
    text[..end].parse().ok()
}

/// `~/.claude` plus every `~/.claude-<slug>` that already holds a sign-in.
fn claude_profile_dirs() -> Vec<PathBuf> {
    let home = crate::paths::home_dir();
    let mut extra = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&home) {
        for ent in rd.flatten() {
            let path = ent.path();
            if claude_profile_slug(&path).is_none() || !path.is_dir() {
                continue;
            }
            if read_credentials_dir(&path).ok().flatten().is_none() {
                continue;
            }
            extra.push(path);
        }
    }
    extra.sort();
    let mut out = vec![home.join(".claude")];
    out.extend(extra);
    out
}

fn claude_profile_slug(dir: &std::path::Path) -> Option<String> {
    let name = dir.file_name()?.to_str()?;
    let slug = name.strip_prefix(".claude-")?;
    (!slug.is_empty()).then(|| slug.to_string())
}

fn load_claude_dir(dir: &std::path::Path) -> Result<Option<LoadedClaude>, ()> {
    if claude_profile_slug(dir).is_none() {
        return load_claude_blob();
    }
    match read_credentials_dir(dir) {
        Ok(Some((file, blob))) => Ok(Some(LoadedClaude {
            store: ClaudeStore::File,
            blob,
            file,
        })),
        Ok(None) => Ok(None),
        Err(()) => Err(()),
    }
}

fn claude_cached_windows() -> Vec<Value> {
    live_cached("claude", claude_live_fetch)
        .map(|v| {
            if v.get("openpromptProfiles").and_then(|b| b.as_bool()) == Some(true) {
                v["windows"].as_array().cloned().unwrap_or_default()
            } else {
                claude_windows(&v)
            }
        })
        .unwrap_or_default()
}

fn claude_reset(v: &Value) -> Option<u64> {
    let r = v.get("resets_at")?;
    if let Some(s) = r.as_str() {
        return iso_ms(s);
    }
    let n = json_epoch_ms(r);
    if n == 0 {
        return None;
    }
    // Seconds and milliseconds both show up. A 2026 timestamp in seconds is
    // ~1.7e9; in milliseconds it is ~1.7e12.
    Some(if n > 10_000_000_000 {
        n
    } else {
        n.saturating_mul(1000)
    })
}

fn claude_limit_label(kind: &str, lim: &Value) -> String {
    if let Some(name) = lim["scope"]["model"]["displayName"].as_str() {
        let name = name.trim();
        if !name.is_empty() {
            return if kind == "session" {
                "current session".into()
            } else if kind.starts_with("weekly") {
                format!("weekly · {name}")
            } else {
                name.into()
            };
        }
    }
    match kind {
        "session" => "current session".into(),
        "weekly_all" => "weekly · all models".into(),
        "weekly_opus" => "weekly · Opus".into(),
        "weekly_sonnet" => "weekly · Sonnet".into(),
        "weekly_scoped" | "scoped" => "weekly · scoped".into(),
        other => other.replace('_', " "),
    }
}

fn claude_soft(kind: &str) -> bool {
    matches!(
        kind,
        "weekly_opus" | "weekly_sonnet" | "weekly_scoped" | "scoped"
    )
}

/// The gauge rows out of a Claude usage response.
///
/// `limits` is the shape Claude Code's `/usage` screen uses. Named
/// `five_hour` / `seven_day` windows fill a gap when a kind is missing —
/// a window that just reset drops out of `limits` while `five_hour` still
/// carries it. The array is preferred when both are present, so a 42%
/// session is not replaced by a 9% named window.
fn claude_windows(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let push = |out: &mut Vec<Value>,
                seen: &mut Vec<String>,
                id: &str,
                label: &str,
                used: f64,
                resets: Option<u64>,
                soft: bool| {
        if seen.iter().any(|s| s == id) {
            return;
        }
        seen.push(id.into());
        out.push(json!({
            "id": id,
            "label": label,
            "usedPercent": used,
            "resetsAt": resets,
            "soft": soft,
        }));
    };

    if let Some(limits) = v["limits"].as_array() {
        for lim in limits {
            let Some(kind) = lim["kind"].as_str().filter(|k| !k.is_empty()) else {
                continue;
            };
            let Some(percent) = lim["percent"].as_f64() else {
                continue;
            };
            let label = claude_limit_label(kind, lim);
            push(
                &mut out,
                &mut seen,
                kind,
                &label,
                percent,
                claude_reset(lim),
                claude_soft(kind),
            );
        }
    }

    // Named windows fill a kind `limits` dropped. Deduping by id alone showed
    // "weekly · all models" twice: `limits` says `weekly_all` and `seven_day`
    // is the same window under another name.
    let named: [(&str, &str, &str, bool, &[&str]); 4] = [
        (
            "five_hour",
            "session",
            "current session",
            false,
            &["session", "five_hour"],
        ),
        (
            "seven_day",
            "weekly_all",
            "weekly · all models",
            false,
            &["seven_day", "weekly_all", "weekly"],
        ),
        (
            "seven_day_opus",
            "weekly_opus",
            "weekly · Opus",
            true,
            &["seven_day_opus", "weekly_opus"],
        ),
        (
            "seven_day_sonnet",
            "weekly_sonnet",
            "weekly · Sonnet",
            true,
            &["seven_day_sonnet", "weekly_sonnet"],
        ),
    ];
    for (key, id, label, soft, alias) in named {
        let w = &v[key];
        if !w.is_object() {
            continue;
        }
        let Some(used) = w.get("utilization").and_then(Value::as_f64) else {
            continue;
        };
        let resets = claude_reset(w);
        let dup = out.iter().any(|existing| {
            alias.contains(&existing["id"].as_str().unwrap_or(""))
                || existing["label"].as_str() == Some(label)
                || (resets.is_some()
                    && existing["resetsAt"].as_u64().map(|r| r / 1000) == resets.map(|r| r / 1000)
                    && (existing["usedPercent"].as_f64().unwrap_or(-1.0) - used).abs() < 0.5)
        });
        if dup {
            continue;
        }
        push(&mut out, &mut seen, id, label, used, resets, soft);
    }
    if let Some(spend) = claude_spend_window(v) {
        push(
            &mut out,
            &mut seen,
            "spend",
            spend["label"].as_str().unwrap_or("spend limit"),
            spend["usedPercent"].as_f64().unwrap_or(0.0),
            spend["resetsAt"].as_u64(),
            false,
        );
    }
    out.sort_by_key(|w| match w["id"].as_str() {
        Some("session") => 0,
        Some(id) if id.starts_with("session@") => 0,
        Some("spend") => 2,
        Some(id) if id.starts_with("spend@") => 2,
        _ => 1,
    });
    out
}

/// A credit seat reports no session window. Its usage is `spend`: used and
/// limit in minor units. `spend.percent` is rounded to a whole percent, so
/// $2.97 of $200 would read as 1% instead of 1.485%.
fn claude_spend_window(v: &Value) -> Option<Value> {
    let spend = v.get("spend")?;
    if spend.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let minor = |key: &str| {
        spend
            .get(key)
            .and_then(|m| m.get("amount_minor"))
            .and_then(Value::as_f64)
    };
    let used = minor("used")?;
    let limit = minor("limit")?;
    if !(limit > 0.0) {
        return None;
    }
    let money = |key: &str, amount: f64| {
        let block = spend.get(key);
        let exp = block
            .and_then(|m| m.get("exponent"))
            .and_then(Value::as_i64)
            .unwrap_or(2)
            .clamp(0, 6);
        let currency = block
            .and_then(|m| m.get("currency"))
            .and_then(Value::as_str)
            .unwrap_or("");
        format!(
            "{:.*} {currency}",
            exp as usize,
            amount / 10f64.powi(exp as i32)
        )
        .trim_end()
        .to_string()
    };
    let resets = if v["extra_usage"]["monthly_limit"].as_f64().is_some() {
        Some(utc_month_end_ms(now_ms()))
    } else {
        None
    };
    Some(json!({
        "label": format!("spend limit ({} / {})", money("used", used), money("limit", limit)),
        "usedPercent": (used / limit * 100.0).clamp(0.0, 100.0),
        "resetsAt": resets,
    }))
}

fn utc_month_end_ms(now: u64) -> u64 {
    let secs = (now / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    let start = days_from_civil(ny, nm, 1);
    (start as u64).saturating_mul(86_400_000)
}

/// Days since Unix epoch for a UTC civil date. Howard Hinnant's algorithm.
fn days_from_civil(y: i64, m: u64, d: u64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

// -- Cursor: the dashboard's usage-summary endpoint --

fn cursor_state_db() -> PathBuf {
    #[cfg(target_os = "macos")]
    return crate::paths::home_dir()
        .join("Library/Application Support/Cursor/User/globalStorage/state.vscdb");
    #[cfg(target_os = "windows")]
    return PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("Cursor/User/globalStorage/state.vscdb");
    #[cfg(all(unix, not(target_os = "macos")))]
    return crate::paths::home_dir().join(".config/Cursor/User/globalStorage/state.vscdb");
}

/// Cursor dashboard cookie: `WorkosCursorSessionToken={accountID}::{accessToken}`.
///
/// The pair is required — a token-only cookie is 401. `accountID` is the
/// WorkOS / Auth0 subject (`auth0|user_123`), kept whole. `::` is literal;
/// encoding it as `%3A%3A` is not the cookie Cursor's dashboard sends.
fn cursor_cookie(account_id: &str, token: &str) -> String {
    format!("WorkosCursorSessionToken={account_id}::{token}")
}

/// JWT `sub` claim, which is the same WorkOS id the editor caches as
/// `cursorAuth/stripeMembershipAuthId`. Recent Cursor builds omit that row;
/// the subject is the fallback rather than truncating at `|`.
fn cursor_account_from_token(token: &str) -> Option<String> {
    let token = token.trim().trim_matches('"');
    let payload = token.split('.').nth(1)?;
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims["sub"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn cursor_unquote(s: &str) -> String {
    s.trim().trim_matches('"').to_string()
}

fn cursor_item(conn: &rusqlite::Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM ItemTable WHERE key = ?1", [key], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .map(|s| cursor_unquote(&s))
    .filter(|s| !s.is_empty())
}

/// What to tell the user when cursor-agent has no usable sign-in.
pub const CURSOR_SIGN_IN: &str =
    "Cursor isn't signed in. Run `cursor-agent login` in a terminal, then Refresh.";

/// Cursor's usage summary, read the way [`claude_live_fetch`] reads Claude's: a
/// 401 here is the same reason every Cursor prompt would fail, so it is recorded
/// on the binding and shown before anyone starts a run. A good answer clears it.
fn cursor_live_fetch() -> Option<Value> {
    let db = rusqlite::Connection::open_with_flags(
        cursor_state_db(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    );
    // No state db at all means Cursor was never installed here, which is not
    // the same as being signed out - say nothing.
    let conn = db.ok()?;
    let token = cursor_item(&conn, "cursorAuth/accessToken");
    // Editor's cached WorkOS id first; JWT `sub` when that row is missing.
    let account = cursor_item(&conn, "cursorAuth/stripeMembershipAuthId")
        .or_else(|| token.as_deref().and_then(cursor_account_from_token));
    let Some((token, account)) = token.zip(account) else {
        // The db is there and the session is not: signed out.
        crate::acp::note_auth_error("cursor", Some(CURSOR_SIGN_IN));
        return None;
    };
    let cookie = cursor_cookie(&account, &token);
    let (status, body) = http_get_status(
        "https://cursor.com/api/usage-summary",
        &[("Cookie", &cookie)],
    );
    match status {
        Some(401 | 403) => {
            crate::acp::note_auth_error("cursor", Some(CURSOR_SIGN_IN));
        }
        Some(s) if s < 400 => {
            crate::acp::note_auth_error("cursor", None);
        }
        // Offline or a 5xx is unknown, not signed out.
        _ => {}
    }
    body
}

/// "pro_plus" → "Pro+", "free_trial" → "Free trial", "ultra" → "Ultra".
fn cursor_plan(v: &Value) -> Option<String> {
    let m = v["membershipType"].as_str()?;
    Some(match m {
        "pro_plus" => "Pro+".into(),
        other => title_case(&other.replace('_', " ")),
    })
}

/// A dollar-denominated Cursor bucket (on-demand, enterprise overall).
fn cursor_spend_window(
    bucket: &Value,
    id: &str,
    label: &str,
    resets: Option<u64>,
    soft: bool,
) -> Option<Value> {
    if bucket["enabled"].as_bool() != Some(true) {
        return None;
    }
    let limit = bucket["limit"].as_f64().filter(|n| *n > 0.0)?;
    let used = bucket["used"].as_f64()?;
    Some(json!({
        "id": id,
        "label": label,
        "usedPercent": (used / limit * 100.0).clamp(0.0, 100.0),
        "resetsAt": resets,
        "soft": soft,
        "used": used as u64,
        "limit": limit as u64,
    }))
}

/// Cursor meters Auto (Cursor Models) and API separately. The ring follows
/// Auto — `totalPercentUsed` is a blend of the two and is not a dashboard row.
fn cursor_windows(v: &Value) -> Vec<Value> {
    let resets = v["billingCycleEnd"].as_str().and_then(iso_ms);
    let usage = &v["individualUsage"];
    let plan = &usage["plan"];
    let mut out = Vec::new();
    if let Some(pct) = plan["autoPercentUsed"].as_f64() {
        out.push(json!({
            "id": "auto",
            "label": "monthly · auto",
            "usedPercent": pct,
            "resetsAt": resets,
            "soft": false,
        }));
    }
    if let Some(pct) = plan["apiPercentUsed"].as_f64() {
        if pct > 0.0 {
            out.push(json!({
                "id": "api",
                "label": "monthly · named models",
                "usedPercent": pct,
                "resetsAt": resets,
                "soft": true,
            }));
        }
    }
    if let Some(w) = cursor_spend_window(
        &usage["onDemand"],
        "on_demand",
        "monthly · on demand",
        resets,
        false,
    ) {
        out.push(w);
    }
    // Enterprise / team: no Auto percentages, a hard `overall` ceiling.
    if out.is_empty() {
        if let Some(w) = cursor_spend_window(
            &usage["overall"],
            "included",
            "monthly · included usage",
            resets,
            false,
        ) {
            out.push(w);
        }
    }
    if let Some(w) = cursor_spend_window(
        &v["teamUsage"]["onDemand"],
        "team_on_demand",
        "monthly · team on demand",
        resets,
        true,
    ) {
        if w["usedPercent"].as_f64().unwrap_or(0.0) > 0.0 {
            out.push(w);
        }
    }
    out
}

// -- Antigravity: the IDE's own language server, on loopback --

/// Antigravity language server process, for the loopback quota API.
#[cfg(unix)]
fn antigravity_server() -> Option<(String, Vec<u16>)> {
    let out = std::process::Command::new("ps")
        .args(["-axww", "-o", "pid=,command="])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if !(line.contains("language_server")
            && line.contains("antigravity")
            && line.contains("--csrf_token"))
        {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(pid) = words.first().and_then(|w| w.parse::<u32>().ok()) else {
            continue;
        };
        let mut csrf = None;
        for (i, w) in words.iter().enumerate() {
            if let Some(v) = w.strip_prefix("--csrf_token=") {
                csrf = Some(v.to_string());
            } else if *w == "--csrf_token" {
                csrf = words.get(i + 1).map(|s| s.to_string());
            }
        }
        let (Some(csrf), ports) = (csrf, listening_ports(pid)) else {
            continue;
        };
        if !ports.is_empty() {
            return Some((csrf, ports));
        }
    }
    None
}

#[cfg(not(unix))]
fn antigravity_server() -> Option<(String, Vec<u16>)> {
    None
}

/// Loopback ports `pid` listens on (lsof, else `ss`).
#[cfg(unix)]
fn listening_ports(pid: u32) -> Vec<u16> {
    let parse = |text: &str, needle: &str| -> Vec<u16> {
        let mut ports = Vec::new();
        for line in text.lines() {
            if !needle.is_empty() && !line.contains(needle) {
                continue;
            }
            if let Some(idx) = line.find("127.0.0.1:") {
                let digits: String = line[idx + 10..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                if let Ok(p) = digits.parse::<u16>() {
                    if !ports.contains(&p) {
                        ports.push(p);
                    }
                }
            }
        }
        ports
    };
    let lsof = std::process::Command::new("lsof")
        .args(["-aPn", "-iTCP", "-sTCP:LISTEN", "-p", &pid.to_string()])
        .output();
    if let Ok(out) = lsof {
        let ports = parse(&String::from_utf8_lossy(&out.stdout), "");
        if !ports.is_empty() {
            return ports;
        }
    }
    let ss = std::process::Command::new("ss").args(["-lptn"]).output();
    match ss {
        Ok(out) => parse(&String::from_utf8_lossy(&out.stdout), &format!("pid={pid}")),
        Err(_) => vec![],
    }
}

/// POST to the language server.
fn antigravity_call(port: u16, csrf: &str, method: &str) -> Option<Value> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .disable_verification(true)
                .build(),
        )
        .build()
        .new_agent();
    agent
        .post(&format!(
            "https://127.0.0.1:{port}/exa.language_server_pb.LanguageServerService/{method}"
        ))
        .header("Content-Type", "application/json")
        .header("X-Codeium-Csrf-Token", csrf)
        .send("{}")
        .ok()?
        .body_mut()
        .read_json::<Value>()
        .ok()
}

/// Antigravity quota summary + plan from the running IDE.
fn antigravity_live_fetch() -> Option<Value> {
    let (csrf, ports) = antigravity_server()?;
    for port in ports {
        let Some(q) = antigravity_call(port, &csrf, "RetrieveUserQuotaSummary") else {
            continue;
        };
        let groups = if q["response"]["groups"].is_array() {
            q["response"]["groups"].clone()
        } else {
            q["groups"].clone()
        };
        if !groups.is_array() {
            continue;
        }
        let plan = antigravity_call(port, &csrf, "GetUserStatus").and_then(|s| {
            s["userStatus"]["planStatus"]["planInfo"]["planName"]
                .as_str()
                .map(str::to_string)
        });
        return Some(json!({ "groups": groups, "plan": plan }));
    }
    None
}

/// "Gemini Models" / "Claude and GPT models" → "Gemini" / "Claude/GPT".
fn antigravity_group(name: &str) -> String {
    let base = name
        .trim_end_matches(" Models")
        .trim_end_matches(" models")
        .replace(" and ", "/");
    if base.is_empty() {
        "models".into()
    } else {
        base
    }
}

/// Antigravity reports what remains. The language server uses a top-level
/// `remainingFraction`; protobuf-json wraps it as
/// `{remaining:{case:"remainingFraction",value}}` or
/// `{remaining:{remainingFraction}}`. A missing field is not 100% remaining.
fn remaining_fraction(b: &Value) -> Option<f64> {
    b["remainingFraction"]
        .as_f64()
        .or_else(|| b["remaining"]["remainingFraction"].as_f64())
        .or_else(|| match b["remaining"]["case"].as_str() {
            Some("remainingFraction") => b["remaining"]["value"].as_f64(),
            _ => None,
        })
        .filter(|f| (0.0..=1.0).contains(f))
}

/// Gauge rows from the quota summary (5-hour and weekly).
fn antigravity_windows(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for (gi, g) in v["groups"].as_array().into_iter().flatten().enumerate() {
        let group = antigravity_group(g["displayName"].as_str().unwrap_or(""));
        let mut buckets: Vec<&Value> = g["buckets"].as_array().into_iter().flatten().collect();
        // Weekly first from the provider; show the short window on top.
        buckets.sort_by_key(|b| b["window"].as_str() == Some("weekly"));
        for b in buckets {
            let Some(remaining) = remaining_fraction(b) else {
                continue;
            };
            let window = match b["window"].as_str() {
                Some("5h") | Some("session") | Some("hourly") => "5-hour".to_string(),
                Some(w) if !w.is_empty() => w.to_string(),
                _ => {
                    let blob = format!(
                        "{} {}",
                        b["bucketId"].as_str().unwrap_or(""),
                        b["displayName"].as_str().unwrap_or("")
                    )
                    .to_lowercase();
                    if blob.contains("weekly") {
                        "weekly".into()
                    } else if blob.contains("5h")
                        || blob.contains("5-hour")
                        || blob.contains("session")
                        || blob.contains("hourly")
                    {
                        "5-hour".into()
                    } else {
                        continue;
                    }
                }
            };
            out.push(json!({
                "label": format!("{group} · {window}"),
                "usedPercent": (1.0 - remaining) * 100.0,
                "resetsAt": b["resetTime"].as_str().and_then(iso_ms),
                "soft": gi > 0,
            }));
        }
    }
    out
}

// ---- measured Claude usage (actual tokens, from its own session logs) ----

/// Epoch ms from an ISO-8601 timestamp, honoring a numeric zone offset.
fn iso_ms(ts: &str) -> Option<u64> {
    if ts.len() < 19 {
        return None;
    }
    let num = |r: std::ops::Range<usize>| ts.get(r)?.parse::<u64>().ok();
    let (y, mo, d) = (num(0..4)? as i64, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let offset = iso_offset_ms(ts);
    let y = y - i64::from(mo <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let utc = u64::try_from(days)
        .ok()?
        .checked_mul(86_400_000)?
        .checked_add(h * 3_600_000 + mi * 60_000 + s * 1000)?;
    // The clock digits are in the offset's zone. `+05:30` means UTC is earlier.
    if offset >= 0 {
        utc.checked_sub(offset as u64)
    } else {
        utc.checked_add((-offset) as u64)
    }
}

fn iso_offset_ms(ts: &str) -> i64 {
    let bytes = ts.as_bytes();
    let mut i = 19.min(bytes.len());
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i >= bytes.len() || bytes[i] == b'Z' || bytes[i] == b'z' {
        return 0;
    }
    let sign = match bytes[i] {
        b'+' => 1i64,
        b'-' => -1,
        _ => return 0,
    };
    let rest = &ts[i + 1..];
    let (hour, minute) = if let Some((hour, minute)) = rest.split_once(':') {
        (hour, minute)
    } else if rest.len() >= 4 {
        (&rest[..2], &rest[2..4])
    } else {
        return 0;
    };
    let Ok(hour) = hour.parse::<i64>() else {
        return 0;
    };
    let Ok(minute) = minute.parse::<i64>() else {
        return 0;
    };
    sign * (hour * 3_600_000 + minute * 60_000)
}

/// (hour bucket → tokens, requests) for one Claude transcript.
fn claude_file_hours(path: &PathBuf) -> Vec<(u64, u64, u64)> {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(path) else {
        return vec![];
    };
    let mut hours: HashMap<u64, (u64, u64)> = HashMap::new();
    for line in std::io::BufReader::new(file).lines() {
        let Ok(line) = line else {
            continue;
        };
        // Skip the JSON parse unless the turn actually has a usage record.
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let usage = &v["message"]["usage"];
        if !usage.is_object() {
            continue;
        }
        let Some(ts) = v["timestamp"].as_str().and_then(iso_ms) else {
            continue;
        };
        let tokens: u64 = [
            "input_tokens",
            "output_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ]
        .iter()
        .map(|k| usage[*k].as_u64().unwrap_or(0))
        .sum();
        let e = hours.entry(ts / 3_600_000 * 3_600_000).or_insert((0, 0));
        e.0 += tokens;
        e.1 += 1;
    }
    hours.into_iter().map(|(h, (t, r))| (h, t, r)).collect()
}

/// Claude usage summed into the current 5-hour and 7-day windows.
fn claude_measured() -> Option<Value> {
    let now = now_ms();
    let root = crate::paths::home_dir().join(".claude").join("projects");
    let mut guard = CLAUDE_MEASURED.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);

    let (mut t5, mut r5, mut t7, mut r7) = (0u64, 0u64, 0u64, 0u64);
    let mut any = false;
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(meta) = ent.metadata() else { continue };
            // untouched for a week → contributes nothing to either window
            let stale = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|e| e.as_millis() as u64 > WEEK_MS);
            if stale {
                cache.remove(&p);
                continue;
            }
            let len = meta.len();
            if cache.get(&p).map(|(l, _)| *l != len).unwrap_or(true) {
                let h = claude_file_hours(&p);
                cache.insert(p.clone(), (len, h));
            }
            let Some((_, hours)) = cache.get(&p) else {
                continue;
            };
            for (hour, tokens, reqs) in hours {
                if *hour + 3_600_000 <= now.saturating_sub(WEEK_MS) {
                    continue;
                }
                any = true;
                t7 += tokens;
                r7 += reqs;
                if *hour + 3_600_000 > now.saturating_sub(5 * 60 * 60 * 1000) {
                    t5 += tokens;
                    r5 += reqs;
                }
            }
        }
    }
    any.then(|| {
        json!({
            "tokens5h": t5, "requests5h": r5,
            "tokens7d": t7, "requests7d": r7,
        })
    })
}

/// Captured prompts by this source in the last 24h / 7d.
fn prompt_counts(conn: &rusqlite::Connection, source: &str) -> (u64, u64) {
    let now = now_ms();
    let count = |since: u64| -> u64 {
        conn.query_row(
            "SELECT COUNT(*) FROM prompts WHERE source = ?1 AND at > ?2",
            rusqlite::params![source, since as i64],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0) as u64
    };
    (count(now - DAY_MS), count(now - WEEK_MS))
}

/// What kind of limit each provider meters.
fn limit_kinds(agent_id: &str) -> &'static str {
    match agent_id {
        "claude" => "5-hour + weekly windows",
        "codex" => "5-hour + weekly windows",
        "cursor" => "monthly included-usage quota",
        "antigravity" => "5-hour + weekly model-pool quotas",
        _ => "provider quota",
    }
}

/// One row per **connected** agent: plan, provider windows, activity, cooldown.
pub fn usage() -> Value {
    // Only the Settings roster — disconnected CLIs stay out of the Usage panel.
    let connected = crate::acp::available_agent_ids();
    let installed = crate::acp::installed_agent_ids();
    let conn = crate::db::open().ok();
    let now = now_ms();
    let codex_rl = codex_rate_limits_cached();

    let rows: Vec<Value> = crate::acp::AGENTS
        .iter()
        .filter(|a| connected.contains(&a.id))
        .map(|a| {
            let (p24, p7) = conn
                .as_ref()
                .map(|c| prompt_counts(c, a.id))
                .unwrap_or((0, 0));
            let (calls24, calls7, limits7, cooldown) = with_log(|log| {
                let calls = log[a.id]["calls"].as_array().cloned().unwrap_or_default();
                let since = |ms: u64| {
                    calls
                        .iter()
                        .filter(move |c| c[0].as_u64().unwrap_or(0) > now.saturating_sub(ms))
                };
                (
                    since(DAY_MS).count(),
                    since(WEEK_MS).count(),
                    since(WEEK_MS).filter(|c| c[1] == "limit").count(),
                    log[a.id]["cooldownUntil"].as_u64().filter(|t| *t > now),
                )
            });
            let (plan, windows, measured) = match a.id {
                "codex" => (
                    codex_plan(codex_rl.as_ref()),
                    codex_rl.as_ref().map(codex_windows).unwrap_or_default(),
                    Value::Null,
                ),
                "claude" => {
                    let windows = claude_cached_windows();
                    // Unreachable endpoint → fall back to tokens from session logs.
                    let measured = if windows.is_empty() {
                        claude_measured().unwrap_or(Value::Null)
                    } else {
                        Value::Null
                    };
                    (claude_plan(), windows, measured)
                }
                "cursor" => {
                    let live = live_cached("cursor", cursor_live_fetch);
                    (
                        live.as_ref().and_then(cursor_plan),
                        live.as_ref().map(cursor_windows).unwrap_or_default(),
                        Value::Null,
                    )
                }
                "antigravity" => {
                    let live = live_cached("antigravity", antigravity_live_fetch);
                    (
                        live.as_ref()
                            .and_then(|v| v["plan"].as_str().map(str::to_string)),
                        live.as_ref().map(antigravity_windows).unwrap_or_default(),
                        Value::Null,
                    )
                }
                "copilot" => {
                    let user = copilot_user();
                    let windows = user.as_ref().map(copilot_windows).unwrap_or_default();
                    // No quota file yet: tokens from turns run through OpenPrompt.
                    let measured = if windows.is_empty() {
                        relay_measured(a.id).unwrap_or(Value::Null)
                    } else {
                        Value::Null
                    };
                    (user.as_ref().and_then(copilot_plan_name), windows, measured)
                }
                _ => (None, vec![], relay_measured(a.id).unwrap_or(Value::Null)),
            };
            // provider-reported "quota over" - the proactive switch signal
            let exhausted = windows_exhausted_until(&windows);
            // What would make a run on this agent fail before it starts: a
            // sign-in the agent itself reported as gone. Shown ahead of the
            // run, not after it.
            let problem = crate::acp::problem_of(a.id);
            json!({
                "id": a.id,
                "label": a.label,
                "problem": problem,
                "installed": installed.contains(&a.id),
                // subscription tier as the provider (or its local files) names it
                "plan": plan,
                "limitKinds": limit_kinds(a.id),
                // provider-reported gauges - every agent has a live source now
                "windows": windows,
                    // Claude session-log usage when the live endpoint is unreachable.
                "measured": measured,
                "prompts24h": p24,
                "prompts7d": p7,
                "pipelineCalls24h": calls24,
                "pipelineCalls7d": calls7,
                "limitHits7d": limits7,
                "cooldownUntil": cooldown,
                "exhaustedUntil": exhausted,
            })
        })
        .collect();
    Value::Array(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cool an agent after errors so an unreachable one is not always first.
    #[test]
    fn a_streak_of_errors_cools_an_agent_down() {
        let calls = |outcomes: &[&str]| json!({ "calls": outcomes.iter().map(|o| json!([1, o])).collect::<Vec<_>>() });
        assert_eq!(trailing_errors(&calls(&[])), 0);
        assert_eq!(trailing_errors(&calls(&["ok"])), 0);
        assert_eq!(trailing_errors(&calls(&["error"])), 1);
        assert_eq!(trailing_errors(&calls(&["error", "error"])), 2);
        // a success in between resets the streak, so a flaky agent stays in play
        assert_eq!(trailing_errors(&calls(&["error", "ok", "error"])), 1);
        assert_eq!(trailing_errors(&calls(&["error", "error", "ok"])), 0);
        // a limit is its own, longer cooldown - not part of the error streak
        assert_eq!(trailing_errors(&calls(&["error", "limit"])), 0);

        assert!(
            trailing_errors(&calls(&["error"])) < ERROR_STREAK,
            "one error must not cool"
        );
        assert!(trailing_errors(&calls(&["error", "error"])) >= ERROR_STREAK);
        assert!(
            ERROR_COOLDOWN_MS < COOLDOWN_MS,
            "a guess must expire sooner than a quota"
        );
    }

    /// Window gauges from a Codex `rate_limits` snapshot.
    #[test]
    fn codex_rate_limit_snapshot_becomes_gauges() {
        let rl = json!({
            "limit_id": "codex",
            "primary": { "used_percent": 55.0, "window_minutes": 300, "resets_at": 1_784_793_140 },
            "secondary": { "used_percent": 12.5, "window_minutes": 10_080, "resets_in_seconds": 489_405 },
            "plan_type": "plus",
        });
        let w = codex_windows(&rl);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["label"], "5-hour");
        assert_eq!(w[0]["usedPercent"], 55.0);
        assert_eq!(w[0]["resetsAt"], 1_784_793_140_000u64);
        assert_eq!(w[1]["label"], "weekly");
        assert!(w[1]["resetsAt"].as_u64().unwrap() > now_ms());
        // the fresh snapshot names the plan, no JWT needed
        assert_eq!(codex_plan(Some(&rl)).as_deref(), Some("Plus"));

        // a snapshot with no secondary window renders one gauge, not a panic
        let single = json!({ "primary": { "used_percent": 10.0, "window_minutes": 60 } });
        let w = codex_windows(&single);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0]["label"], "1-hour");
        assert!(w[0]["resetsAt"].is_null());
    }

    /// Quota-over is read from the provider's own windows.
    #[test]
    fn exhausted_window_is_detected_before_a_call_fails() {
        let rl = |pct: f64| {
            codex_windows(&json!({
                "primary": { "used_percent": pct, "window_minutes": 300, "resets_at": 4_000_000_000u64 },
                "secondary": { "used_percent": 20.0, "window_minutes": 10_080, "resets_at": 4_100_000_000u64 },
            }))
        };
        assert_eq!(windows_exhausted_until(&rl(50.0)), None);
        assert_eq!(windows_exhausted_until(&rl(94.9)), None);
        // ≥ 95% on any window counts as over - its reset bounds the cooldown
        assert_eq!(
            windows_exhausted_until(&rl(100.0)),
            Some(4_000_000_000_000u64)
        );
        // an exhausted window with no reset time still cools, just bounded
        let no_reset =
            codex_windows(&json!({ "primary": { "used_percent": 99.0, "window_minutes": 300 } }));
        let until = windows_exhausted_until(&no_reset).unwrap();
        assert!(until > now_ms() && until <= now_ms() + COOLDOWN_MS);
        // a soft window (per-model / named-model pool) never exhausts the agent
        let soft = vec![json!({ "label": "weekly · Opus", "usedPercent": 100.0, "soft": true })];
        assert_eq!(windows_exhausted_until(&soft), None);
    }

    /// OAuth blob parsing skips empty tokens.
    #[test]
    fn oauth_token_from_credentials_skips_empty() {
        let blob = json!({ "claudeAiOauth": { "accessToken": "tok_abc" } });
        assert_eq!(
            oauth_token_from_credentials(&blob.to_string()),
            Some("tok_abc".into())
        );
        let empty = json!({ "claudeAiOauth": { "accessToken": "" } });
        assert_eq!(oauth_token_from_credentials(&empty.to_string()), None);
        assert_eq!(oauth_token_from_credentials("not json"), None);
    }

    #[test]
    fn refresh_response_replaces_the_access_token_and_keeps_the_blob() {
        let mut oauth = json!({
            "accessToken": "old",
            "refreshToken": "r1",
            "expiresAt": 1,
            "subscriptionType": "pro",
        });
        let tokens = json!({
            "access_token": "new",
            "expires_in": 3600,
            "refresh_token": "r2",
            "refresh_token_expires_in": 100,
        });
        let access = apply_oauth_refresh(&mut oauth, &tokens, 1_000_000).unwrap();
        assert_eq!(access, "new");
        assert_eq!(oauth["accessToken"], "new");
        assert_eq!(oauth["refreshToken"], "r2");
        assert_eq!(oauth["expiresAt"], 1_000_000 + 3_600_000);
        assert_eq!(oauth["refreshTokenExpiresAt"], 1_000_000 + 100_000);
        assert_eq!(oauth["subscriptionType"], "pro");
        // A refresh that does not rotate the refresh token keeps the old one.
        let tokens = json!({ "access_token": "newer", "expires_in": 10 });
        apply_oauth_refresh(&mut oauth, &tokens, 2_000_000).unwrap();
        assert_eq!(oauth["refreshToken"], "r2");
    }

    #[test]
    fn only_a_rejected_refresh_grant_is_dead() {
        assert!(oauth_refresh_rejected(
            400,
            &json!({"error": "invalid_grant"})
        ));
        assert!(oauth_refresh_rejected(
            401,
            &json!({"error": "invalid_grant"})
        ));
        assert!(!oauth_refresh_rejected(
            400,
            &json!({"error": "invalid_request"})
        ));
        assert!(!oauth_refresh_rejected(
            500,
            &json!({"error": "invalid_grant"})
        ));
        assert!(!oauth_refresh_rejected(200, &json!({})));
    }

    #[test]
    fn an_unexpired_access_token_is_used_as_is() {
        let oauth = json!({ "accessToken": "tok", "expiresAt": 10_000_000_u64 });
        assert_eq!(claude_access_fresh(&oauth, 1_000), Some("tok".into()));
        // Inside the skew window it is due for a refresh.
        assert_eq!(claude_access_fresh(&oauth, 10_000_000 - 60_000), None);
        let open = json!({"accessToken": "tok"});
        assert_eq!(claude_access_fresh(&open, 9_000_000), Some("tok".into()));
    }

    #[test]
    fn keychain_account_is_the_acct_blob() {
        let text = "    \"svce\"<blob>=\"Claude Code-credentials\"\n    \"acct\"<blob>=\"shan\"\n";
        assert_eq!(keychain_account_from(text).as_deref(), Some("shan"));
        assert_eq!(keychain_account_from("no account here"), None);
    }

    /// Claude usage endpoint becomes gauge rows.
    #[test]
    fn claude_usage_endpoint_becomes_gauges() {
        let v = json!({
            "five_hour": { "utilization": 9.0, "resets_at": "2026-08-05T22:59:59.397944+00:00" },
            "seven_day": { "utilization": 2.0, "resets_at": "2026-08-11T08:59:59.397970+00:00" },
            "seven_day_opus": null,
            "seven_day_sonnet": null,
            "extra_usage": { "is_enabled": true, "utilization": 57.85 },
        });
        let w = claude_windows(&v);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["label"], "current session");
        assert_eq!(w[0]["usedPercent"], 9.0);
        assert!(w[0]["resetsAt"].as_u64().unwrap() > 1_700_000_000_000);
        assert_eq!(w[1]["label"], "weekly · all models");

        // Per-model buckets are soft: a dry Sonnet does not exhaust the agent.
        let v = json!({
            "five_hour": { "utilization": 50.0 },
            "seven_day_sonnet": { "utilization": 97.0, "resets_at": "2026-08-11T00:00:00Z" },
        });
        let w = claude_windows(&v);
        assert_eq!(w.len(), 2);
        assert_eq!(windows_exhausted_until(&w), None);
    }

    /// `limits` is the shape Claude Code's /usage screen uses. Named
    /// `five_hour` / `seven_day` only fill a gap — they must not replace a
    /// session the array already reported (42% vs 9% is the live mismatch).
    #[test]
    fn claude_limits_array_is_preferred_over_named_windows() {
        let v = json!({
            "limits": [
                { "kind": "session", "percent": 42.0, "resets_at": "2026-08-05T22:59:59Z" },
                { "kind": "weekly_all", "percent": 11.0, "resets_at": "2026-08-11T08:59:59Z" }
            ],
            "five_hour": { "utilization": 9.0, "resets_at": "2026-08-05T22:59:59Z" },
            "seven_day": { "utilization": 2.0, "resets_at": "2026-08-11T08:59:59Z" },
        });
        let w = claude_windows(&v);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["label"], "current session");
        assert_eq!(w[0]["usedPercent"], 42.0);
        assert_eq!(w[1]["label"], "weekly · all models");
        assert_eq!(w[1]["usedPercent"], 11.0);

        // The session drops out of `limits` the moment it resets. `five_hour`
        // still carries it, and it must not be replaced by the weekly window.
        let reset = json!({
            "limits": [{ "kind": "weekly_all", "percent": 11.0, "resets_at": "2026-08-11T08:59:59Z" }],
            "five_hour": { "utilization": 0.0, "resets_at": "2026-08-05T22:59:59Z" },
        });
        let w = claude_windows(&reset);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["id"], "session");
        assert_eq!(w[0]["usedPercent"], 0.0);
        assert_eq!(w[1]["id"], "weekly_all");
        assert_eq!(w[1]["usedPercent"], 11.0);

        // A whole-number 0 is still the session, not an empty reading, and the
        // named window is not a second copy of the same limit.
        let zero = json!({
            "limits": [
                { "kind": "session", "percent": 0, "resets_at": "2026-10-14T09:29:59.888579+00:00" },
                { "kind": "weekly_all", "percent": 0, "resets_at": "2026-10-20T08:59:59.888599+00:00" }
            ],
            "five_hour": { "utilization": 0.0, "resets_at": "2026-10-14T09:29:59.888579+00:00" },
            "seven_day": { "utilization": 0.0, "resets_at": "2026-10-20T08:59:59.888599+00:00" },
            "spend": { "enabled": false, "limit": null }
        });
        let w = claude_windows(&zero);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["id"], "session");
        assert_eq!(w[0]["usedPercent"], 0.0);
        assert_eq!(w[1]["id"], "weekly_all");

        // limits-only still fills the gauges — otherwise the UI falls back to
        // summing transcript tokens, which is not what the IDE shows.
        let only = json!({
            "limits": [{ "kind": "session", "percent": 42.0, "resets_at": "2099-01-01T00:00:00Z" }]
        });
        let w = claude_windows(&only);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0]["usedPercent"], 42.0);
    }

    /// A credit seat has no session. The ring is the spend limit, from the
    /// two amounts rather than the rounded `percent`.
    #[test]
    fn an_enterprise_seat_is_its_spend_limit() {
        let v = json!({
            "limits": [],
            "five_hour": null,
            "seven_day": null,
            "extra_usage": { "monthly_limit": 200 },
            "spend": {
                "enabled": true,
                "used": { "amount_minor": 297, "currency": "USD", "exponent": 2 },
                "limit": { "amount_minor": 20000, "currency": "USD", "exponent": 2 }
            }
        });
        let w = claude_windows(&v);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0]["id"], "spend");
        assert!((w[0]["usedPercent"].as_f64().unwrap() - 1.485).abs() < 0.01);
        assert!(w[0]["label"].as_str().unwrap().contains("2.97"));
        assert!(w[0]["resetsAt"].as_u64().is_some());
    }

    #[test]
    fn claude_usage_text_keeps_the_printed_percents() {
        let text = "\
Current session: 38% used · resets Oct 14, 2:59pm (Asia/Colombo)
Current week (all models): 4% used · resets Oct 20, 2:29pm (Asia/Colombo)
Current week (Opus): 12% used
";
        let w = claude_windows(&claude_usage_text_as_api(text));
        assert_eq!(w.len(), 3);
        assert_eq!(w[0]["id"], "session");
        assert_eq!(w[0]["usedPercent"], 38.0);
        assert_eq!(w[1]["id"], "weekly_all");
        assert_eq!(w[1]["usedPercent"], 4.0);
        assert_eq!(w[2]["id"], "weekly_opus");
        assert_eq!(w[2]["usedPercent"], 12.0);
    }

    /// Cursor usage-summary becomes plan + Auto / API pools.
    ///
    /// The ring follows Auto (`autoPercentUsed`) — Cursor Models — the same
    /// bar Plan & Usage draws. `totalPercentUsed` is a blend and is not a row:
    /// a Pro+ account at 0.6% Auto / 49% API used to print 6.5% because the
    /// gauge followed the blend.
    #[test]
    fn cursor_summary_becomes_gauges_and_plan() {
        let v = json!({
            "billingCycleStart": "2026-08-05T14:45:16.000Z",
            "billingCycleEnd": "2026-09-05T14:45:16.000Z",
            "membershipType": "pro_plus",
            "isUnlimited": false,
            "individualUsage": {
                "plan": {
                    "enabled": true, "used": 5892, "limit": 7000,
                    "autoPercentUsed": 0.6075,
                    "apiPercentUsed": 49.145,
                    "totalPercentUsed": 6.4747
                },
                "onDemand": { "enabled": true, "used": 0, "limit": 500 }
            }
        });
        assert_eq!(cursor_plan(&v).as_deref(), Some("Pro+"));
        let w = cursor_windows(&v);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0]["id"], "auto");
        assert_eq!(w[0]["label"], "monthly · auto");
        assert!((w[0]["usedPercent"].as_f64().unwrap() - 0.6075).abs() < 0.001);
        assert!(w[0]["resetsAt"].as_u64().unwrap() > 1_700_000_000_000);
        // the named-model pool is soft - it can run dry while auto usage works
        assert_eq!(w[1]["id"], "api");
        assert_eq!(w[1]["label"], "monthly · named models");
        assert_eq!(w[1]["soft"], true);
        assert_eq!(w[2]["id"], "on_demand");
        assert_eq!(w[2]["usedPercent"], 0.0);
        // the blend is never a row
        assert!(w.iter().all(|row| row["id"] != "included"));

        // the dashboard cookie is WorkOS id + token; `::` is literal, and the
        // JWT `sub` is kept whole (`auth0|user_123`, not the tail after `|`)
        use base64::Engine;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(b"{\"sub\":\"auth0|user_123\",\"type\":\"session\"}");
        let token = format!("h.{payload}.sig");
        assert_eq!(
            cursor_cookie("auth0|user_123", &token),
            format!("WorkosCursorSessionToken=auth0|user_123::{token}")
        );
        assert_eq!(
            cursor_account_from_token(&token).as_deref(),
            Some("auth0|user_123")
        );
    }

    /// Enterprise / team plans omit Auto percentages and meter `overall`.
    #[test]
    fn cursor_enterprise_overall_is_the_included_window() {
        let v = json!({
            "billingCycleEnd": "2026-10-01T00:00:00.000Z",
            "membershipType": "enterprise",
            "individualUsage": {
                "overall": { "enabled": true, "used": 6907, "limit": 45000, "remaining": 38093 }
            },
            "teamUsage": {
                "onDemand": { "enabled": true, "used": 250000, "limit": 1000000 }
            }
        });
        let w = cursor_windows(&v);
        assert_eq!(w[0]["id"], "included");
        assert_eq!(w[0]["label"], "monthly · included usage");
        assert!((w[0]["usedPercent"].as_f64().unwrap() - (6907.0 / 45000.0 * 100.0)).abs() < 0.01);
        assert_eq!(w[1]["id"], "team_on_demand");
        assert!((w[1]["usedPercent"].as_f64().unwrap() - 25.0).abs() < 0.01);
    }

    /// Antigravity quota summary becomes gauge rows.
    #[test]
    fn antigravity_quota_summary_becomes_gauges() {
        let v = json!({
            "plan": "Pro",
            "groups": [
                { "displayName": "Gemini Models", "buckets": [
                    { "bucketId": "gemini-weekly", "window": "weekly",
                      "remainingFraction": 0.8213, "resetTime": "2026-08-09T15:58:37Z" },
                    { "bucketId": "gemini-5h", "window": "5h",
                      "remainingFraction": 0.9964, "resetTime": "2026-08-05T23:33:20Z" }
                ]},
                { "displayName": "Claude and GPT models", "buckets": [
                    { "bucketId": "3p-weekly", "window": "weekly",
                      "remainingFraction": 0.01, "resetTime": "2026-08-09T15:58:37Z" }
                ]}
            ]
        });
        let w = antigravity_windows(&v);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0]["label"], "Gemini · 5-hour"); // short window first
        assert!((w[0]["usedPercent"].as_f64().unwrap() - 0.36).abs() < 0.01);
        assert_eq!(w[1]["label"], "Gemini · weekly");
        assert_eq!(w[2]["label"], "Claude/GPT · weekly");
        assert_eq!(w[2]["soft"], true);
        // A 99% third-party pool does not exhaust the agent; Gemini still has budget.
        assert_eq!(windows_exhausted_until(&w), None);

        // protobuf-json oneof: remaining is nested, not a top-level fraction.
        // Missing that used to read as 0% used (remaining defaulted to 1).
        let nested = json!({
            "groups": [{
                "displayName": "Gemini Models",
                "buckets": [
                    { "bucketId": "gemini-5h", "window": "5h",
                      "remaining": { "case": "remainingFraction", "value": 0.86 },
                      "resetTime": "2026-08-05T23:33:20Z" },
                    { "bucketId": "gemini-weekly", "window": "weekly",
                      "remaining": { "remainingFraction": 0.55 },
                      "resetTime": "2026-08-09T15:58:37Z" }
                ]
            }]
        });
        let w = antigravity_windows(&nested);
        assert_eq!(w.len(), 2);
        assert!((w[0]["usedPercent"].as_f64().unwrap() - 14.0).abs() < 0.01);
        assert!((w[1]["usedPercent"].as_f64().unwrap() - 45.0).abs() < 0.01);
    }

    /// Measured Claude window from real transcript shapes.
    #[test]
    fn claude_usage_measured_from_transcript_lines() {
        let dir = std::env::temp_dir().join(format!("claude-usage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("session.jsonl");
        let turn = |ts: &str, input: u64, cached: u64| {
            format!(
                "{{\"type\":\"assistant\",\"timestamp\":\"{ts}\",\"message\":{{\"usage\":{{\
                 \"input_tokens\":{input},\"output_tokens\":100,\
                 \"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":{cached}}}}}}}"
            )
        };
        // one fresh turn, one 6 days old (in 7d, out of 5h), one prompt line
        let now = now_ms();
        let iso = |at: u64| {
            // round-trip through the same parser domain: build from epoch
            let days = at / 86_400_000;
            let rem = at % 86_400_000;
            // civil-from-days (inverse of iso_ms) - good enough for a test
            let z = days as i64 + 719_468;
            let era = z.div_euclid(146_097);
            let doe = (z - era * 146_097) as u64;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let y = yoe as i64 + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            let y = if m <= 2 { y + 1 } else { y };
            format!(
                "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z",
                rem / 3_600_000,
                rem % 3_600_000 / 60_000,
                rem % 60_000 / 1000
            )
        };
        let body = [
            turn(&iso(now - 60_000), 1000, 400),
            turn(&iso(now - 6 * 24 * 60 * 60 * 1000), 2000, 0),
            "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}".into(),
        ]
        .join("\n");
        std::fs::write(&p, body).unwrap();

        // the parser round-trips its own timestamps
        assert_eq!(iso_ms(&iso(now)).unwrap() / 1000, now / 1000);
        assert_eq!(iso_ms("2026-01-01T00:00:00.000Z"), Some(1_767_225_600_000));
        assert_eq!(
            iso_ms("2026-01-01T05:30:00+05:30"),
            iso_ms("2026-01-01T00:00:00Z")
        );
        assert_eq!(iso_ms("not a time"), None);

        let hours = claude_file_hours(&p);
        let total: u64 = hours.iter().map(|(_, t, _)| t).sum();
        assert_eq!(total, (1000 + 100 + 400) + (2000 + 100)); // usage turns only
        let reqs: u64 = hours.iter().map(|(_, _, r)| r).sum();
        assert_eq!(reqs, 2);
        // fresh turn is in the 5h window, the 6-day-old one is not
        let recent: u64 = hours
            .iter()
            .filter(|(h, _, _)| h + 3_600_000 > now - 5 * 60 * 60 * 1000)
            .map(|(_, t, _)| t)
            .sum();
        assert_eq!(recent, 1500);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hits live sources with the developer's own sign-ins. Ignored by default.
    #[test]
    #[ignore]
    fn real_live_usage() {
        for id in ["claude", "codex", "cursor", "antigravity"] {
            println!("{id}: {:#?}", provider_windows(id));
        }
    }

    /// Reads the developer's own ~/.claude - ignored by default.
    #[test]
    #[ignore]
    fn real_claude_usage_measured() {
        let start = std::time::Instant::now();
        println!("measured: {:#?}", claude_measured());
        println!("cold pass took {:?}", start.elapsed());
        let start = std::time::Instant::now();
        let _ = claude_measured();
        println!("warm pass took {:?}", start.elapsed());
    }

    #[test]
    fn window_labels_follow_the_window() {
        assert_eq!(window_label(300), "5-hour");
        assert_eq!(window_label(299), "5-hour"); // ceil, not floor
        assert_eq!(window_label(1_440), "daily");
        assert_eq!(window_label(10_080), "weekly");
        assert_eq!(window_label(43_200), "weekly"); // anything longer reads weekly+
    }

    /// Copilot's own quota comes from the CLI cache. Relay tokens are only the
    /// fallback before that file exists.
    #[test]
    fn copilot_cache_becomes_chat_and_completion_gauges() {
        let cache = r#"// Disposable cache, safe to delete.
{
  "copilotUserCache": {
    "old": {
      "retrievedAt": "2026-09-18T19:20:07.547Z",
      "response": {
        "login": "other",
        "copilot_plan": "individual",
        "access_type_sku": "free_limited_copilot",
        "quota_reset_date_utc": "2026-10-01T00:00:00.000Z",
        "quota_snapshots": {
          "chat": { "entitlement": 200, "percent_remaining": 10.0, "unlimited": false }
        }
      }
    },
    "current": {
      "retrievedAt": "2026-09-22T18:20:47.910Z",
      "response": {
        "login": "alansaix",
        "copilot_plan": "individual",
        "access_type_sku": "free_limited_copilot",
        "quota_reset_date_utc": "2026-10-01T00:00:00.000Z",
        "quota_snapshots": {
          "chat": { "entitlement": 200, "percent_remaining": 84.3, "unlimited": false },
          "completions": { "entitlement": 2000, "percent_remaining": 97.6, "unlimited": false },
          "premium_interactions": { "entitlement": 0, "percent_remaining": 0, "unlimited": false }
        }
      }
    }
  }
}"#;
        let user = copilot_response_from_cache(cache, Some("alansaix")).unwrap();
        assert_eq!(user["login"], "alansaix");
        assert_eq!(copilot_plan_name(&user).as_deref(), Some("Free"));
        let w = copilot_windows(&user);
        assert_eq!(w.len(), 2, "a zero premium allowance is not a full ring");
        assert_eq!(w[0]["id"], "chat");
        assert!((w[0]["usedPercent"].as_f64().unwrap() - 15.7).abs() < 0.01);
        assert_eq!(w[1]["id"], "completions");
        assert!((w[1]["usedPercent"].as_f64().unwrap() - 2.4).abs() < 0.01);
        assert!(w[0]["resetsAt"].as_u64().unwrap() > 1_700_000_000_000);
        assert_eq!(w[0]["soft"], false);
        assert_eq!(w[1]["soft"], false);

        // No signed-in login: the newest entry, not the older account.
        let newest = copilot_response_from_cache(cache, None).unwrap();
        assert_eq!(newest["login"], "alansaix");
    }

    /// Copilot reports no quota file yet: its usage is our relay turns.
    #[test]
    fn relay_turns_become_measured_usage() {
        let now = 30 * DAY_MS;
        let mut entry = json!({ "calls": [[now, "ok"]] });
        assert!(
            measured_of(&entry["tokens"], now).is_none(),
            "nothing before the first turn"
        );
        push_tokens(&mut entry, now - 8 * DAY_MS, 999); // older than a week: dropped
        push_tokens(&mut entry, now - DAY_MS, 300); // this week, not this 5 hours
        push_tokens(&mut entry, now - 60_000, 1_200);
        push_tokens(&mut entry, now, 34);
        assert_eq!(
            entry["calls"].as_array().map(Vec::len),
            Some(1),
            "call log kept"
        );
        let m = measured_of(&entry["tokens"], now).unwrap();
        assert_eq!(
            (m["tokens5h"].as_u64(), m["requests5h"].as_u64()),
            (Some(1_234), Some(2))
        );
        assert_eq!(
            (m["tokens7d"].as_u64(), m["requests7d"].as_u64()),
            (Some(1_534), Some(3))
        );
        assert_eq!(m["source"], "chats");
        // agents with a live provider source keep their own gauges
        for id in ["claude", "codex", "cursor", "antigravity"] {
            assert!(relay_measured(id).is_none(), "{id} is not relay-measured");
        }
    }

    /// A limit outcome starts the cooldown; log is bounded to a week.
    #[test]
    fn limit_hits_put_an_agent_on_cooldown() {
        let id = format!("test-agent-{}", std::process::id());
        record(&id, "ok");
        assert!(!cooling().contains(&id));
        record(&id, "limit");
        assert!(cooling().contains(&id));
        // clean up the shared log
        with_log(|log| {
            log.as_object_mut().map(|o| o.remove(&id));
            save_log(log);
        });
        assert!(!cooling().contains(&id));
    }
}
