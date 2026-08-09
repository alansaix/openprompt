//! Per-agent usage, plans and limit-aware routing — the observability and
//! resiliency slice of an agent gateway (the idea agentgateway.dev applies to
//! fleet traffic), scaled down to one desktop app. Every pipeline call is
//! recorded, a limit error puts the agent on cooldown so routing steers
//! around it while it recovers, and the Agent Mode view renders what each
//! provider reports about the user's plan and rate-limit windows.
//!
//! Where the numbers come from, per agent — always the user's own sign-in,
//! read the same way each tool's own usage screen (and the community usage
//! monitors) read it. Nothing is sent anywhere except the provider that
//! issued the credential:
//! - **Codex** — the newest `~/.codex/sessions/**` rollout embeds `token_count`
//!   events carrying the provider's own `rate_limits` snapshot (used %, window
//!   length, reset time, plan); the plan is also a claim in the `auth.json`
//!   id-token JWT, which works even before the first session.
//! - **Claude** — live used-% per window from Anthropic's usage endpoint (the
//!   same data the `/usage` screen renders), authenticated with the OAuth
//!   token Claude Code keeps in `~/.claude/.credentials.json` or the macOS
//!   keychain. When that's unavailable (API-key sign-in, offline), actual
//!   tokens measured from the `~/.claude/projects/**` session logs are shown
//!   instead.
//! - **Cursor** — the dashboard's `usage-summary` endpoint, authenticated
//!   with the session token the IDE keeps in its local `state.vscdb`:
//!   monthly included-usage and named-model pools, plan tier, cycle reset.
//! - **Antigravity** — the IDE's own language server serves a quota summary
//!   on 127.0.0.1 (per-pool 5-hour and weekly buckets, plan tier); its port
//!   and CSRF token come from the process table, so this works whenever the
//!   IDE is running.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::store::now_ms;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const WEEK_MS: u64 = 7 * DAY_MS;

/// How long a limit error keeps an agent out of preferred routing. Codex
/// reports exact reset times but the other CLIs word their limits as prose,
/// so one modest pause beats guessing per provider — and routing still uses
/// a cooling agent when it is the only one left.
const COOLDOWN_MS: u64 = 30 * 60 * 1000;

// ---- pipeline call log (our own traffic through the agents) ----

fn log_path() -> PathBuf {
    crate::paths::app_data_dir().join("agent-usage.json")
}

/// In-memory copy of the log, written through on every record.
static LOG: Mutex<Option<Value>> = Mutex::new(None);

/// Cached live provider snapshots ([`live_cached`]) and Codex rate limits.
static LIVE_SNAPS: Mutex<Option<HashMap<&'static str, (u64, Option<Value>)>>> = Mutex::new(None);
static CODEX_RL_SNAP: Mutex<Option<(u64, Option<Value>)>> = Mutex::new(None);
static CLAUDE_MEASURED: Mutex<Option<HashMap<PathBuf, (u64, Vec<(u64, u64, u64)>)>>> =
    Mutex::new(None);

/// Drop cached provider snapshots so the next [`usage`] call re-reads quotas.
pub fn invalidate_usage_cache() {
    *LIVE_SNAPS.lock().unwrap() = None;
    *CODEX_RL_SNAP.lock().unwrap() = None;
    *CLAUDE_MEASURED.lock().unwrap() = None;
}

fn with_log<R>(f: impl FnOnce(&mut Value) -> R) -> R {
    let mut guard = LOG.lock().unwrap();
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

/// Record one pipeline call's outcome for `agent_id`: `"ok"`, `"limit"` or
/// `"error"`. A limit starts the cooldown clock.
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
        }
        save_log(log);
    });
}

/// A provider window this full counts as "quota over" for routing — the
/// point of switching *before* the call fails, not after.
const EXHAUSTED_PCT: f64 = 95.0;

/// Agents the provider already says are out of budget (≥95% of a hard
/// window). Routing hard-skips these — calling Claude at 100% session only
/// wastes a round-trip and shows up as a useless "Claude: error" chip.
pub fn exhausted() -> Vec<String> {
    crate::acp::AGENTS
        .iter()
        .filter(|a| windows_exhausted_until(&provider_windows(a.id)).is_some())
        .map(|a| a.id.to_string())
        .collect()
}

/// Agents to steer around: a recorded limit-error cooldown, or a
/// provider-reported exhausted window. Prefer non-cooling candidates; only
/// fall back to a cooling (error-cooldown) agent when nothing else is left —
/// never to an [`exhausted`] one (see [`crate::agents::pick_agent`]).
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

/// When a set of provider windows says "quota over", until when — the latest
/// reset among the windows at ≥ [`EXHAUSTED_PCT`], or one cooldown period
/// when the provider didn't say. None while there's budget left. Windows
/// flagged `soft` (a per-model or named-model pool) never exhaust the whole
/// agent — other models keep working when one pool runs dry.
fn windows_exhausted_until(windows: &[Value]) -> Option<u64> {
    windows
        .iter()
        .filter(|w| w["soft"] != true)
        .filter(|w| w["usedPercent"].as_f64().unwrap_or(0.0) >= EXHAUSTED_PCT)
        .map(|w| w["resetsAt"].as_u64().unwrap_or_else(|| now_ms() + COOLDOWN_MS))
        .max()
}

/// The provider-reported limit windows for one agent, from its live source
/// (all cached, so this is safe inside the routing loop).
fn provider_windows(agent_id: &str) -> Vec<Value> {
    match agent_id {
        "codex" => codex_rate_limits_cached()
            .map(|rl| codex_windows(&rl))
            .unwrap_or_default(),
        "claude" => live_cached("claude", claude_live_fetch)
            .map(|v| claude_windows(&v))
            .unwrap_or_default(),
        "cursor" => live_cached("cursor", cursor_live_fetch)
            .map(|v| cursor_windows(&v))
            .unwrap_or_default(),
        "antigravity" => live_cached("antigravity", antigravity_live_fetch)
            .map(|v| antigravity_windows(&v))
            .unwrap_or_default(),
        _ => vec![],
    }
}

// ---- provider files: plans and rate-limit windows ----

/// Newest Codex rollout files, most recent first.
fn newest_rollouts(limit: usize) -> Vec<PathBuf> {
    let root = crate::paths::home_dir().join(".codex").join("sessions");
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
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
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().take(limit).map(|(_, p)| p).collect()
}

/// [`codex_rate_limits`] behind a 60 s cache — `cooling()` runs inside the
/// routing loop and must not re-read megabytes of session log per pick.
fn codex_rate_limits_cached() -> Option<Value> {
    let now = now_ms();
    let mut guard = CODEX_RL_SNAP.lock().unwrap();
    if let Some((at, rl)) = guard.as_ref() {
        if now.saturating_sub(*at) < 60_000 {
            return rl.clone();
        }
    }
    let rl = codex_rate_limits();
    *guard = Some((now, rl.clone()));
    rl
}

/// The provider's own limit snapshot: the last `rate_limits` object in the
/// newest sessions. Codex attaches it to `token_count` events, so the last
/// one in the freshest file is the current state.
fn codex_rate_limits() -> Option<Value> {
    for path in newest_rollouts(3) {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for line in text.lines().rev() {
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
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

/// The primary/secondary windows out of a Codex `rate_limits` snapshot, as
/// the gauge rows the UI renders.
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

/// "plus" → "Plus" — plan ids are lowercase in every provider file.
fn title_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Codex plan: the fresh `rate_limits.plan_type` when a session reported one,
/// else the `chatgpt_plan_type` claim in the auth.json id-token — decoded
/// offline, the way `codex login status` itself reads it.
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

/// Claude plan from `~/.claude.json`: `organizationType` is `claude_pro`,
/// `claude_max`, `claude_enterprise`… — strip the prefix and show the tier.
fn claude_plan() -> Option<String> {
    let p = crate::paths::home_dir().join(".claude.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?;
    let t = v["oauthAccount"]["organizationType"].as_str()?;
    Some(title_case(t.strip_prefix("claude_").unwrap_or(t)))
}

// ---- live provider usage (each tool's own usage source, user's own sign-in) ----

/// One cache for all live snapshots. Only successful fetches are cached (5
/// minutes) — Anthropic's usage endpoint 429s when polled too often. Failed
/// fetches are not cached so a reload or refresh retries immediately instead
/// of showing empty gauges for a minute after one bad call.
fn live_cached(key: &'static str, fetch: fn() -> Option<Value>) -> Option<Value> {
    let now = now_ms();
    {
        let mut guard = LIVE_SNAPS.lock().unwrap();
        let snaps = guard.get_or_insert_with(HashMap::new);
        if let Some((at, v)) = snaps.get(key) {
            if v.is_some() && now.saturating_sub(*at) < 300_000 {
                return v.clone();
            }
        }
    }
    let v = fetch();
    if v.is_some() {
        let mut guard = LIVE_SNAPS.lock().unwrap();
        guard
            .get_or_insert_with(HashMap::new)
            .insert(key, (now, v.clone()));
    }
    v
}

fn http_get(url: &str, headers: &[(&str, &str)]) -> Option<Value> {
    let mut req = ureq::get(url)
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(6)))
        .build()
        .header("User-Agent", "OpenPrompt");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.call().ok()?.body_mut().read_json::<Value>().ok()
}

// -- Claude: the endpoint behind the /usage screen --

/// Parse Claude Code's OAuth blob (file or keychain JSON) for a bearer token.
fn oauth_token_from_credentials(raw: &str) -> Option<String> {
    let v: Value = serde_json::from_str(raw).ok()?;
    v["claudeAiOauth"]["accessToken"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// Claude Code's OAuth credentials: login keychain on macOS (item
/// "Claude Code-credentials"), else `~/.claude/.credentials.json`. A stale
/// file must not block a fresh keychain token — reconnect writes keychain first.
fn claude_oauth_token() -> Option<String> {
    #[cfg(target_os = "macos")]
    if let Some(raw) = keychain_credentials() {
        if let Some(token) = oauth_token_from_credentials(&raw) {
            return Some(token);
        }
    }
    let path = crate::paths::home_dir().join(".claude").join(".credentials.json");
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| oauth_token_from_credentials(&raw))
}

#[cfg(target_os = "macos")]
fn keychain_credentials() -> Option<String> {
    let out = std::process::Command::new("security")
        .args(["find-generic-password", "-s", "Claude Code-credentials", "-w"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

#[cfg(not(target_os = "macos"))]
fn keychain_credentials() -> Option<String> {
    None
}

/// The undocumented endpoint Claude Code's own `/usage` screen calls —
/// per-window `utilization` (0–100) and `resets_at`. Subscription sign-ins
/// only; API-key users get a 401 and fall back to measured tokens.
fn claude_live_fetch() -> Option<Value> {
    let token = claude_oauth_token()?;
    http_get(
        "https://api.anthropic.com/api/oauth/usage",
        &[
            ("Authorization", &format!("Bearer {token}")),
            ("anthropic-beta", "oauth-2025-04-20"),
        ],
    )
}

/// The gauge rows out of a Claude usage response. Per-model weekly buckets
/// (Opus/Sonnet, on plans that have them) are `soft`: one model's pool
/// running dry doesn't exhaust the agent.
fn claude_windows(v: &Value) -> Vec<Value> {
    [
        ("five_hour", "current session", false),
        ("seven_day", "weekly · all models", false),
        ("seven_day_opus", "weekly · Opus", true),
        ("seven_day_sonnet", "weekly · Sonnet", true),
    ]
    .iter()
    .filter_map(|(key, label, soft)| {
        let w = v[*key].as_object()?;
        let used = w.get("utilization")?.as_f64()?;
        let resets = w.get("resets_at").and_then(|r| {
            r.as_str()
                .and_then(iso_ms)
                .or_else(|| r.as_u64().map(|s| s * 1000))
        });
        Some(json!({
            "label": label,
            "usedPercent": used,
            "resetsAt": resets,
            "soft": soft,
        }))
    })
    .collect()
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

/// The dashboard cookie, derived from the session JWT the IDE keeps in its
/// state database: `WorkosCursorSessionToken=<user id>%3A%3A<jwt>`, where
/// the user id is the tail of the JWT's `sub` claim ("auth0|user_x" → "user_x").
fn cursor_cookie_from_token(token: &str) -> Option<String> {
    let token = token.trim().trim_matches('"');
    let payload = token.split('.').nth(1)?;
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    let sub = claims["sub"].as_str()?;
    let id = sub.rsplit('|').next().unwrap_or(sub);
    Some(format!("WorkosCursorSessionToken={id}%3A%3A{token}"))
}

fn cursor_live_fetch() -> Option<Value> {
    let conn = rusqlite::Connection::open_with_flags(
        cursor_state_db(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let token: String = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = 'cursorAuth/accessToken'",
            [],
            |r| r.get(0),
        )
        .ok()?;
    let cookie = cursor_cookie_from_token(&token)?;
    http_get("https://cursor.com/api/usage-summary", &[("Cookie", &cookie)])
}

/// "pro_plus" → "Pro+", "free_trial" → "Free trial", "ultra" → "Ultra".
fn cursor_plan(v: &Value) -> Option<String> {
    let m = v["membershipType"].as_str()?;
    Some(match m {
        "pro_plus" => "Pro+".into(),
        other => title_case(&other.replace('_', " ")),
    })
}

/// Cursor meters two monthly pools inside one billing cycle: everything
/// included in the plan, and the named-model (API) sub-pool. The sub-pool is
/// `soft` — running it dry still leaves auto-model usage working.
fn cursor_windows(v: &Value) -> Vec<Value> {
    let resets = v["billingCycleEnd"].as_str().and_then(iso_ms);
    let plan = &v["individualUsage"]["plan"];
    [
        ("totalPercentUsed", "monthly · included usage", false),
        ("apiPercentUsed", "monthly · named models", true),
    ]
    .iter()
    .filter_map(|(key, label, soft)| {
        let pct = plan[*key].as_f64()?;
        Some(json!({
            "label": label,
            "usedPercent": pct,
            "resetsAt": resets,
            "soft": soft,
        }))
    })
    .collect()
}

// -- Antigravity: the IDE's own language server, on loopback --

/// The Antigravity language server announces itself in the process table
/// with its CSRF token as an argument; its HTTPS port is dynamic, so it's
/// read from the socket list. Both are what the IDE's own UI uses.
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

/// Loopback ports `pid` listens on — lsof (macOS, most Linux) with an
/// `ss` fallback (Linux without lsof).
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
        Ok(out) => parse(
            &String::from_utf8_lossy(&out.stdout),
            &format!("pid={pid}"),
        ),
        Err(_) => vec![],
    }
}

/// POST to the language server. It serves HTTPS with a self-signed loopback
/// certificate, so verification is off — the peer is 127.0.0.1 and the
/// request is authenticated by the CSRF token from its own process args.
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

/// Quota summary + plan name from the running IDE, normalized to
/// `{ "groups": [...], "plan": "Pro" }`.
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

/// Gauge rows out of the quota summary: each model pool's 5-hour and weekly
/// buckets. The first pool (Gemini, the default models) gates the agent;
/// the third-party pools are `soft`.
fn antigravity_windows(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for (gi, g) in v["groups"].as_array().into_iter().flatten().enumerate() {
        let group = antigravity_group(g["displayName"].as_str().unwrap_or(""));
        let mut buckets: Vec<&Value> = g["buckets"].as_array().into_iter().flatten().collect();
        // the provider lists weekly first; show the short window on top,
        // like every other agent's card
        buckets.sort_by_key(|b| b["window"].as_str() == Some("weekly"));
        for b in buckets {
            let remaining = b["remainingFraction"].as_f64().unwrap_or(1.0);
            let window = match b["window"].as_str() {
                Some("5h") => "5-hour".to_string(),
                Some(w) => w.to_string(),
                None => continue,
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

/// Epoch ms from an ISO-8601 UTC timestamp ("2026-08-05T19:22:33.123Z") —
/// the only shape Claude Code writes. Hand-rolled (days-from-civil) rather
/// than pulling in chrono for one field.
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
    let y = y - i64::from(mo <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    u64::try_from(days).ok()?.checked_mul(86_400_000)?
        .checked_add(h * 3_600_000 + mi * 60_000 + s * 1000)
}

/// (hour bucket → tokens, requests) for one Claude transcript. Every
/// assistant turn logs its exact `message.usage`; all four counters are
/// summed, since input, output and cache traffic all draw on the plan.
fn claude_file_hours(path: &PathBuf) -> Vec<(u64, u64, u64)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return vec![];
    };
    let mut hours: HashMap<u64, (u64, u64)> = HashMap::new();
    for line in text.lines() {
        // cheap pre-filter: the expensive JSON parse only runs on turns
        // that actually carry a usage record
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let usage = &v["message"]["usage"];
        if !usage.is_object() {
            continue;
        }
        let Some(ts) = v["timestamp"].as_str().and_then(iso_ms) else { continue };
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

/// Actual Claude usage summed into the current 5-hour and 7-day windows,
/// measured from `~/.claude/projects/**` (subagent transcripts included —
/// they draw on the same quota). Per-file cache keyed by length: transcripts
/// are append-only, so only files that grew are re-read.
fn claude_measured() -> Option<Value> {
    let now = now_ms();
    let root = crate::paths::home_dir().join(".claude").join("projects");
    let mut guard = CLAUDE_MEASURED.lock().unwrap();
    let cache = guard.get_or_insert_with(HashMap::new);

    let (mut t5, mut r5, mut t7, mut r7) = (0u64, 0u64, 0u64, 0u64);
    let mut any = false;
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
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
            let Some((_, hours)) = cache.get(&p) else { continue };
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

/// Captured prompts by this source in the last 24h / 7d — real activity, from
/// the same prompts table Git Mode fills.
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

/// What kind of limit each provider meters — shown so "why did it stop" has
/// an answer even when the number itself isn't published locally.
fn limit_kinds(agent_id: &str) -> &'static str {
    match agent_id {
        "claude" => "5-hour + weekly windows",
        "codex" => "5-hour + weekly windows",
        "cursor" => "monthly included-usage quota",
        "antigravity" => "5-hour + weekly model-pool quotas",
        _ => "provider quota",
    }
}

/// One row per agent in the AGENTS table: plan, provider windows when a file
/// on disk reports them, our own activity counts, and the cooldown state the
/// router consults. This is what the Agent Mode usage panel renders.
pub fn usage() -> Value {
    // Usage gauges cover every installed CLI; the pipeline roster is the
    // connected subset (`available_agent_ids`). Dim a row only when the CLI
    // itself isn't on the machine.
    let available = crate::acp::installed_agent_ids();
    let conn = crate::db::open().ok();
    let now = now_ms();
    let codex_rl = codex_rate_limits_cached();

    let rows: Vec<Value> = crate::acp::AGENTS
        .iter()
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
                    let windows = live_cached("claude", claude_live_fetch)
                        .map(|v| claude_windows(&v))
                        .unwrap_or_default();
                    // endpoint unreachable (API-key sign-in, offline) →
                    // fall back to tokens measured from the session logs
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
                _ => (None, vec![], Value::Null),
            };
            // provider-reported "quota over" — the proactive switch signal
            let exhausted = windows_exhausted_until(&windows);
            json!({
                "id": a.id,
                "label": a.label,
                "installed": available.contains(&a.id),
                // subscription tier as the provider (or its local files) names it
                "plan": plan,
                "limitKinds": limit_kinds(a.id),
                // provider-reported gauges — every agent has a live source now
                "windows": windows,
                // actual usage measured from Claude's own session logs, shown
                // only when its live endpoint isn't reachable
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

    /// The window gauges come straight out of a Codex `rate_limits` snapshot —
    /// shape copied from a real token_count event (primary = 5h, secondary =
    /// weekly), including the older `resets_in_seconds` spelling.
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

    /// "Quota over" is read out of the provider's own windows, so the
    /// switch to another agent happens before a call ever fails — and the
    /// reset time bounds how long routing steers around it.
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
        // ≥ 95% on any window counts as over — its reset bounds the cooldown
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

    /// OAuth blob parsing skips empty tokens so callers can fall through to
    /// another credential source (keychain vs file).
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

    /// Claude's usage endpoint (the one behind its own /usage screen) becomes
    /// gauge rows — shape copied from a real response, nulls and all.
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

        // per-model buckets appear on plans that have them, but are soft:
        // Sonnet running dry doesn't exhaust the whole agent
        let v = json!({
            "five_hour": { "utilization": 50.0 },
            "seven_day_sonnet": { "utilization": 97.0, "resets_at": "2026-08-11T00:00:00Z" },
        });
        let w = claude_windows(&v);
        assert_eq!(w.len(), 2);
        assert_eq!(windows_exhausted_until(&w), None);
    }

    /// Cursor's usage-summary response (shape captured live from the
    /// dashboard endpoint) becomes plan + two monthly pools.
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
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["label"], "monthly · included usage");
        assert!((w[0]["usedPercent"].as_f64().unwrap() - 6.4747).abs() < 0.001);
        assert!(w[0]["resetsAt"].as_u64().unwrap() > 1_700_000_000_000);
        // the named-model pool is soft — it can run dry while auto usage works
        assert_eq!(w[1]["label"], "monthly · named models");
        assert_eq!(w[1]["soft"], true);

        // the dashboard cookie derives from the JWT's sub claim
        use base64::Engine;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(b"{\"sub\":\"auth0|user_123\",\"type\":\"session\"}");
        let token = format!("h.{payload}.sig");
        assert_eq!(
            cursor_cookie_from_token(&token).unwrap(),
            format!("WorkosCursorSessionToken=user_123%3A%3A{token}")
        );
    }

    /// Antigravity's quota summary (shape captured live from the language
    /// server) becomes per-pool gauges — 5-hour on top, weekly under it,
    /// third-party pools soft.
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
        // the third-party pool at 99% used doesn't exhaust the agent —
        // Gemini (the default pool) still has budget
        assert_eq!(windows_exhausted_until(&w), None);
    }

    /// The measured Claude window is built from real transcript shapes: an
    /// assistant turn's `message.usage` (all four counters draw on the plan)
    /// bucketed by its ISO timestamp. Old turns fall out of both windows.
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
            // civil-from-days (inverse of iso_ms) — good enough for a test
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

    /// Hits the real live sources with the developer's own sign-ins —
    /// ignored by default. `cargo test -- --ignored real_live --nocapture`
    /// to eyeball every agent's gauges against what each tool's own usage
    /// screen shows.
    #[test]
    #[ignore]
    fn real_live_usage() {
        for id in ["claude", "codex", "cursor", "antigravity"] {
            println!("{id}: {:#?}", provider_windows(id));
        }
    }

    /// Reads the developer's own ~/.claude — ignored by default.
    /// `cargo test -- --ignored real_claude --nocapture` to eyeball the
    /// measured windows against what `/usage` shows in the CLI.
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

    /// A limit outcome starts the cooldown; recording is bounded to a week so
    /// the log can't grow forever. Uses the real file path, so entries are
    /// namespaced under a test-only agent id and cleaned out after.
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
