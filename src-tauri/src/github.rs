//! GitHub OAuth device-flow / PAT token for HTTPS git. Stored outside `store.json`.

use serde_json::{json, Value};

use crate::paths::app_data_dir;

fn path() -> std::path::PathBuf {
    app_data_dir().join("github.json")
}

/// Sealed at rest - see `crate::secrets`; a plaintext file is upgraded on first read.
fn read() -> Value {
    crate::secrets::read_json(&path())
}

fn write(v: &Value) -> Result<(), String> {
    crate::secrets::write_json(&path(), v)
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
        // "oauth" | "token" - Settings says which one is in use
        "method": v["method"],
    })
}

/// Validate `token` against the GitHub API and persist login + token.
pub fn connect(token: &str, method: &str) -> Result<Value, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("Paste a GitHub personal access token".into());
    }
    let user = api_user(token)?
        .ok_or("GitHub rejected that token - check it hasn't expired and has the repo scope")?;
    write(&json!({
        "token": token,
        "login": user["login"],
        "name": user["name"],
        "avatar": user["avatar_url"],
        "method": method,
    }))?;
    Ok(status())
}

/// OAuth client ID from the UI, else `GITHUB_CLIENT_ID` (device flow; no secret).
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

/// Step 1: GitHub returns a user code; poll [`device_poll`] after they approve.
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

/// Step 2: `pending` until the user approves, then `connected`.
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
        "expired_token" => "The code expired before it was approved - start again.".into(),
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
        // Device-flow errors are JSON, even on 4xx — don't hide them as transport errors.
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

/// Forget a token GitHub no longer accepts - revoked from the browser, expired,
pub fn revalidate() {
    let Some(token) = token() else { return };
    if let Ok(None) = api_user(&token) {
        let _ = disconnect();
    }
}

/// Who a token belongs to.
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

// -- a team's access to the project's repositories ------------------------------
//
// A team project's private repositories are cloned by its members with their
// own GitHub. The owner's app adds each member who linked a GitHub login as a
// collaborator (`pithub_sync::share_repos`), and takes them off when they
// leave; a member's app accepts the invitation before it clones (`restore`).

/// One call to GitHub's REST API with the connected token: its status and JSON.
fn rest(method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
    let token = token().ok_or("Connect GitHub in Settings first.")?;
    let req = ureq::http::Request::builder()
        .method(method)
        .uri(format!("https://api.github.com{path}"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "OpenPrompt");
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .new_agent();
    let res = match body {
        Some(b) => agent.run(
            req.header("Content-Type", "application/json")
                .body(b.to_string())
                .map_err(|e| e.to_string())?,
        ),
        None => agent.run(req.body(()).map_err(|e| e.to_string())?),
    }
    .map_err(|e| format!("Couldn't reach GitHub: {e}"))?;
    let status = res.status().as_u16();
    let json = res.into_body().read_json::<Value>().unwrap_or(Value::Null);
    Ok((status, json))
}

/// GitHub's reason for a refusal, in words a project owner can act on.
fn refused(status: u16, v: &Value, repo: &str) -> String {
    match status {
        403 | 404 => {
            format!("your GitHub account can't manage {repo}'s collaborators - only its admins can")
        }
        _ => v["message"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("GitHub returned HTTP {status}")),
    }
}

/// Invite `login` to push to `repo` (`owner/name`). Already on it is done.
pub fn add_collaborator(repo: &str, login: &str) -> Result<(), String> {
    let (status, v) = rest(
        "PUT",
        &format!("/repos/{repo}/collaborators/{login}"),
        Some(&json!({ "permission": "push" })),
    )?;
    match status {
        201 | 204 => Ok(()),
        _ => Err(refused(status, &v, repo)),
    }
}

/// Take `login` off `repo`, with an invitation they have not accepted yet.
pub fn remove_collaborator(repo: &str, login: &str) -> Result<(), String> {
    let (status, invites) = rest(
        "GET",
        &format!("/repos/{repo}/invitations?per_page=100"),
        None,
    )?;
    if status == 200 {
        for i in invites.as_array().into_iter().flatten() {
            if i["invitee"]["login"]
                .as_str()
                .is_some_and(|l| l.eq_ignore_ascii_case(login))
            {
                rest(
                    "DELETE",
                    &format!("/repos/{repo}/invitations/{}", i["id"]),
                    None,
                )?;
            }
        }
    }
    let (status, v) = rest(
        "DELETE",
        &format!("/repos/{repo}/collaborators/{login}"),
        None,
    )?;
    match status {
        204 | 404 => Ok(()),
        _ => Err(refused(status, &v, repo)),
    }
}

/// Accept the GitHub invitations to any of `repos` (`owner/name`) waiting for
/// the connected account. Returns how many it accepted.
pub fn accept_invitations(repos: &[&str]) -> Result<usize, String> {
    let (status, invites) = rest("GET", "/user/repository_invitations?per_page=100", None)?;
    if status != 200 {
        return Ok(0);
    }
    let mut accepted = 0;
    for i in invites.as_array().into_iter().flatten() {
        let name = i["repository"]["full_name"].as_str().unwrap_or_default();
        if repos.iter().any(|r| r.eq_ignore_ascii_case(name)) {
            let (status, _) = rest(
                "PATCH",
                &format!("/user/repository_invitations/{}", i["id"]),
                None,
            )?;
            accepted += usize::from(status == 204);
        }
    }
    Ok(accepted)
}

/// Base64 (standard) for `Authorization: Basic …`.
pub fn basic_auth_header(token: &str) -> String {
    let raw = format!("x-access-token:{token}");
    format!("AUTHORIZATION: basic {}", b64(raw.as_bytes()))
}

fn b64(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}
