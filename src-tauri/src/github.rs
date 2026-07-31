//! GitHub credentials for git push/fetch over HTTPS.
//!
//! Two ways in: the OAuth **device flow** (the user approves in a browser, no
//! token typed anywhere) and a pasted personal access token as the fallback.
//! Both end up as one token here.
//!
//! Device flow rather than the redirect flow on purpose: a desktop app can't
//! keep a client secret, and GitHub's redirect flow requires one. The device
//! flow needs only the public client ID.
//!
//! Stored separately from `store.json` so a settings export never leaks it.
//! Git network ops read this via [`token`] and inject it as an HTTP auth header.

use serde_json::{json, Value};

use crate::paths::app_data_dir;

fn path() -> std::path::PathBuf {
    app_data_dir().join("github.json")
}

fn read() -> Value {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({}))
}

fn write(v: &Value) -> Result<(), String> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    // Owner-only, set before the rename so the token is never briefly readable
    // by other accounts on a shared machine.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

/// Token for git HTTPS auth, if the user connected GitHub.
pub fn token() -> Option<String> {
    read()["token"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Public status for Settings / workspace banners (never includes the token).
pub fn status() -> Value {
    let v = read();
    let connected = v["token"]
        .as_str()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    json!({
        "connected": connected,
        "login": v["login"],
        "name": v["name"],
        "avatar": v["avatar"],
        // "oauth" | "token" — Settings says which one is in use
        "method": v["method"],
    })
}

/// Validate `token` against the GitHub API and persist login + token.
pub fn connect(token: &str, method: &str) -> Result<Value, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("Paste a GitHub personal access token".into());
    }
    let user = api_user(token)?.ok_or("GitHub rejected that token — check it hasn't expired and has the repo scope")?;
    write(&json!({
        "token": token,
        "login": user["login"],
        "name": user["name"],
        "avatar": user["avatar_url"],
        "method": method,
    }))?;
    Ok(status())
}

/// OAuth client ID: the one the UI passes (`VITE_GITHUB_CLIENT_ID`), else the
/// build/run environment. No secret is involved — device flow doesn't use one.
fn client_id(from_ui: Option<&str>) -> Result<String, String> {
    from_ui
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var("GITHUB_CLIENT_ID")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| option_env!("GITHUB_CLIENT_ID").map(str::to_string))
        .ok_or_else(|| {
            "No GitHub OAuth client ID configured. Set VITE_GITHUB_CLIENT_ID in .env \
             (an OAuth app with device flow enabled), or connect with a personal access token."
                .into()
        })
}

/// Step 1 of the device flow: ask GitHub for a code the user types in the
/// browser. The caller opens `verificationUri` and polls [`device_poll`].
pub fn device_authorize(ui_client_id: Option<&str>) -> Result<Value, String> {
    let id = client_id(ui_client_id)?;
    let v = post_json(
        "https://github.com/login/device/code",
        &json!({ "client_id": id, "scope": "repo read:user" }),
    )?;
    if let Some(e) = v["error"].as_str() {
        return Err(device_error(e, &v));
    }
    let device_code = v["device_code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("GitHub did not return a device code")?;
    Ok(json!({
        "clientId": id,
        "deviceCode": device_code,
        "userCode": v["user_code"].as_str().unwrap_or_default(),
        "verificationUri": v["verification_uri"].as_str().unwrap_or("https://github.com/login/device"),
        // seconds GitHub asks us to wait between polls
        "interval": v["interval"].as_u64().unwrap_or(5),
        "expiresIn": v["expires_in"].as_u64().unwrap_or(900),
    }))
}

/// Step 2: has the user approved yet? `pending` while they're still in the
/// browser, `connected` once the token is stored.
pub fn device_poll(ui_client_id: Option<&str>, device_code: &str) -> Result<Value, String> {
    let id = client_id(ui_client_id)?;
    let v = post_json(
        "https://github.com/login/oauth/access_token",
        &json!({
            "client_id": id,
            "device_code": device_code,
            "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
        }),
    )?;
    if let Some(token) = v["access_token"].as_str().filter(|s| !s.is_empty()) {
        return Ok(json!({ "status": "connected", "github": connect(token, "oauth")? }));
    }
    match v["error"].as_str().unwrap_or_default() {
        "authorization_pending" => Ok(json!({ "status": "pending" })),
        // GitHub asks for a slower poll; it also sends the new interval
        "slow_down" => {
            Ok(json!({ "status": "pending", "interval": v["interval"].as_u64().unwrap_or(10) }))
        }
        e => Err(device_error(e, &v)),
    }
}

fn device_error(code: &str, v: &Value) -> String {
    match code {
        "expired_token" => "The code expired before it was approved — start again.".into(),
        "access_denied" => "Authorization was cancelled in the browser.".into(),
        "unsupported_grant_type" | "incorrect_client_credentials" | "unauthorized_client" => {
            "This OAuth app can't use the device flow. Enable device flow in its GitHub settings."
                .into()
        }
        other => v["error_description"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("GitHub returned: {other}")),
    }
}

fn post_json(url: &str, body: &Value) -> Result<Value, String> {
    ureq::post(url)
        .config()
        // device-flow errors arrive as a JSON body, sometimes with a 4xx —
        // turning those into transport errors would hide the reason
        .http_status_as_error(false)
        .build()
        .header("Accept", "application/json")
        .header("User-Agent", "OpenPrompt")
        .send_json(body)
        .map_err(|e| format!("Couldn't reach GitHub: {e}"))?
        .into_body()
        .read_json::<Value>()
        .map_err(|e| format!("Unexpected GitHub response: {e}"))
}

pub fn disconnect() -> Result<Value, String> {
    let _ = std::fs::remove_file(path());
    Ok(status())
}

/// Forget a token GitHub no longer accepts — revoked from the browser, expired,
/// or its scopes pulled. Run at startup so Settings can't keep claiming an
/// account is connected when the next push is going to fail.
///
/// Only a definite rejection clears it: being offline is not being revoked.
pub fn revalidate() {
    let Some(token) = token() else { return };
    if let Ok(None) = api_user(&token) {
        let _ = disconnect();
    }
}

/// Who a token belongs to. `Ok(None)` means GitHub rejected it; `Err` means we
/// couldn't ask (offline, DNS, proxy) — the two must never be confused, or a
/// flaky network would sign the user out.
fn api_user(token: &str) -> Result<Option<Value>, String> {
    let res = ureq::get("https://api.github.com/user")
        .config()
        .http_status_as_error(false)
        .build()
        .header("Authorization", &format!("Bearer {token}"))
        .header("User-Agent", "OpenPrompt")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Couldn't reach GitHub: {e}"))?;
    let status = res.status().as_u16();
    if status == 401 || status == 403 {
        return Ok(None);
    }
    if status >= 400 {
        return Err(format!("GitHub API returned HTTP {status}"));
    }
    res.into_body()
        .read_json::<Value>()
        .map(Some)
        .map_err(|e| format!("GitHub API response: {e}"))
}

/// Base64 (standard) for `Authorization: Basic …` — no extra crate.
pub fn basic_auth_header(token: &str) -> String {
    let raw = format!("x-access-token:{token}");
    format!("AUTHORIZATION: basic {}", b64(raw.as_bytes()))
}

fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64_known() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(
            basic_auth_header("tok"),
            format!("AUTHORIZATION: basic {}", b64(b"x-access-token:tok"))
        );
    }
}
