//! OpenPrompt account: Cognito hosted-UI + PKCE (Google IdP). Tokens in `~/.openprompt/auth.json`.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::paths::app_data_dir;

/// Fixed loopback port. Registered once as a callback URL on the Cognito app client and in Google Cloud Console, so it can't be ephemeral.
const REDIRECT_PORT: u16 = 17890;
const REDIRECT_URI: &str = "http://localhost:17890";

/// How long to wait for the user to finish in the browser before giving the
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

/// Refresh this far before expiry rather than at it, so a token can't die mid-request.
const EXPIRY_SKEW_SECS: u64 = 120;

fn path() -> std::path::PathBuf {
    app_data_dir().join("auth.json")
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
    // Owner-only, set before the rename so the refresh token is never briefly readable by other accounts on a shared machine.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// -- base64url + PKCE ---------------------------------------------------------

fn b64url(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

/// 32 bytes from the OS CSPRNG, base64url'd. Used for both the PKCE verifier and the CSRF `state`.
fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("No secure randomness available: {e}"))?;
    Ok(b64url(&bytes))
}

fn s256_challenge(verifier: &str) -> String {
    use sha2::{Digest, Sha256};
    b64url(&Sha256::digest(verifier.as_bytes()))
}

fn urlencode(s: &str) -> String {
    // Only the characters that actually appear in these values: tokens are base64url, scopes are alphanumeric, the redirect is a known literal.
    let mut out = String::with_capacity(s.len() + 8);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// -- hosted auth config -------------------------------------------------------

/// Which Cognito to talk to.
struct AuthConfig {
    domain: String,
    client_id: String,
    identity_provider: String,
    scopes: Vec<String>,
}

fn fetch_config() -> Result<AuthConfig, String> {
    let url = format!("{}/api/desktop/auth-config", crate::hosted::base());
    let resp = ureq::get(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .call()
        .map_err(|e| format!("Couldn't reach {url}: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Bad response from server (HTTP {status}): {e}"))?;
    let v: Value = serde_json::from_str(&raw)
        .map_err(|_| format!("HTTP {status}: the sign-in service returned a non-JSON reply."))?;
    if let Some(e) = v["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(format!("HTTP {status}: {e}"));
    }
    let domain = v["domain"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("The sign-in service didn't say which Cognito domain to use.")?;
    let client_id = v["clientId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("The sign-in service didn't return an app client ID.")?;
    let scopes = v["scopes"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| ["openid", "email", "profile"].map(str::to_string).to_vec());
    Ok(AuthConfig {
        domain: domain.trim_end_matches('/').to_string(),
        client_id: client_id.to_string(),
        identity_provider: v["identityProvider"]
            .as_str()
            .unwrap_or("Google")
            .to_string(),
        scopes,
    })
}

/// The domain/client the stored session was minted with, so a refresh works without another config round trip (and keeps working if the site is down).
fn saved_config() -> Option<(String, String)> {
    let v = read();
    let domain = v["domain"].as_str().filter(|s| !s.is_empty())?.to_string();
    let client_id = v["clientId"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_string();
    Some((domain, client_id))
}

// -- the loopback listener ----------------------------------------------------

/// One query parameter out of a redirect request line.
fn query_param(request_line: &str, key: &str) -> Option<String> {
    let target = request_line.split_whitespace().nth(1)?;
    let query = target.split_once('?')?.1;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&String::from_utf8_lossy(&bytes[i + 1..i + 3]), 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn respond(stream: &mut std::net::TcpStream, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.flush();
}

/// Page the external browser lands on.
const DONE_PAGE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Signed in · OpenPrompt</title>
  <style>
    :root {
      color-scheme: light dark;
      --bg: #fafafa;
      --fg: #171717;
      --muted: #737373;
      --ring: #e5e5e5;
    }
    @media (prefers-color-scheme: dark) {
      :root {
        --bg: #0a0a0a;
        --fg: #fafafa;
        --muted: #a3a3a3;
        --ring: #262626;
      }
    }
    * { box-sizing: border-box; }
    html, body { height: 100%; margin: 0; }
    body {
      font-family: ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto, Helvetica, Arial, sans-serif;
      background:
        radial-gradient(ellipse at 50% 0%, rgba(35, 115, 252, 0.14), transparent 55%),
        radial-gradient(ellipse at 80% 100%, rgba(169, 36, 255, 0.08), transparent 45%),
        var(--bg);
      color: var(--fg);
      display: grid;
      place-items: center;
      padding: 24px;
    }
    main {
      width: min(100%, 22rem);
      text-align: center;
      animation: in 420ms ease-out both;
    }
    @keyframes in {
      from { opacity: 0; transform: translateY(8px); }
      to { opacity: 1; transform: none; }
    }
    .logo {
      width: 48px; height: 48px; margin: 0 auto 16px;
      border-radius: 999px; overflow: hidden;
      border: 1px solid var(--ring);
    }
    .logo svg { display: block; width: 100%; height: 100%; }
    h1 { margin: 0 0 8px; font-size: 1.5rem; font-weight: 600; letter-spacing: -0.02em; }
    p { margin: 0; font-size: 0.875rem; line-height: 1.6; color: var(--muted); }
  </style>
</head>
<body>
  <main>
    <div class="logo" aria-hidden="true">
      <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 385.57">
        <defs>
          <radialGradient id="g" cx="203.55" cy="202.04" r="215.15" gradientUnits="userSpaceOnUse">
            <stop offset="0" stop-color="#e553dc"/>
            <stop offset="1" stop-color="#7230f9"/>
          </radialGradient>
        </defs>
        <g fill="url(#g)">
          <polygon points="21.86 131.55 76.83 131.55 0 185.51 7.68 210.29 119.76 131.55 154.94 106.85 32.23 105.94 21.86 131.55"/>
          <polygon points="161.8 113.06 10.23 218.51 18.18 244.15 180.27 130.28 196.21 119.09 175.44 103.47 161.8 113.06"/>
          <polygon points="45.82 72.37 35.82 97.06 166.89 97.06 134.02 72.37 45.82 72.37"/>
          <polygon points="90.39 253.08 65.63 329.29 86.03 346.43 103.02 294.15 130.6 383.89 156.53 384.24 116.29 253.31 103.67 212.22 90.39 253.08"/>
          <polygon points="106.66 191.19 111.7 207.64 166.02 384.24 191.85 384.24 133.78 195.38 127.93 176.25 106.66 191.19"/>
          <polygon points="64.69 220.67 37.17 305.37 57.57 322.52 98.32 197.05 64.69 220.67"/>
          <polygon points="222.8 318.8 287.62 365.89 310.23 351.79 265.75 319.48 359.63 320.98 367.97 296.42 231.02 294.25 188.04 293.55 222.8 318.8"/>
          <polygon points="170.39 284.25 186.15 284.49 371.04 287.4 379.38 262.87 181.34 259.69 162.76 259.4 170.39 284.25"/>
          <polygon points="185.86 334.59 256.06 385.57 278.66 371.48 173.79 295.28 185.86 334.59"/>
          <polygon points="305.4 197.78 291.46 238.43 326.22 213.18 391.33 165.87 384.61 140.23 340.13 172.54 370.57 83.72 349.8 68.2 305.4 197.78"/>
          <polygon points="257.18 234.34 251.17 251.98 277.15 252.38 282.27 237.43 342.15 62.49 321.4 46.97 257.18 234.34"/>
          <polygon points="288.64 252.56 329.75 253.21 400 202.17 393.7 176.25 288.64 252.56"/>
          <polygon points="127.12 14.96 236.64 97.23 271 123.05 232.96 5.98 206.39 4.1 223.37 56.4 148.31 0 127.12 14.96"/>
          <polygon points="98.17 35.41 256.53 154.38 271.84 165.87 280.25 141.31 267.19 131.48 119.34 20.45 98.17 35.41"/>
          <polygon points="283.83 130.88 297.17 92 270.07 8.61 243.48 6.73 283.83 130.88"/>
        </g>
      </svg>
    </div>
    <h1>You're signed in</h1>
    <p>Authentication complete. You can close this tab and return to OpenPrompt.</p>
  </main>
</body>
</html>"##;

/// Block until the browser comes back, and return the authorization code.
fn await_code(listener: TcpListener, state: &str) -> Result<String, String> {
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Couldn't watch for the browser redirect: {e}"))?;
    let deadline = Instant::now() + SIGN_IN_TIMEOUT;

    loop {
        if Instant::now() > deadline {
            return Err("Sign-in timed out. Try again.".into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]);
                let line = request.lines().next().unwrap_or_default();

                if let Some(err) = query_param(line, "error") {
                    respond(&mut stream, DONE_PAGE);
                    return Err(if err == "access_denied" {
                        CANCELLED.into()
                    } else {
                        format!("Google returned an error: {err}")
                    });
                }
                if let Some(code) = query_param(line, "code") {
                    // Without this the redirect could be forged by any page the user has open, handing us a code from another session.
                    if query_param(line, "state").as_deref() != Some(state) {
                        respond(&mut stream, DONE_PAGE);
                        return Err("Sign-in state didn't match. Please try again.".into());
                    }
                    respond(&mut stream, DONE_PAGE);
                    return Ok(code);
                }
                // Favicon and other stray requests: answer and keep waiting.
                respond(&mut stream, DONE_PAGE);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => return Err(format!("Couldn't accept the browser redirect: {e}")),
        }
    }
}

/// Marker the UI checks so a deliberate cancel isn't shown as a failure.
pub const CANCELLED: &str = "Sign-in cancelled.";

/// Unblock a pending [`sign_in`] by walking its own listener through the error path. Cheaper than plumbing a shared cancel flag into the loop.
pub fn cancel() {
    let _ = ureq::get(&format!("{REDIRECT_URI}/?error=access_denied"))
        .config()
        .timeout_global(Some(Duration::from_secs(2)))
        .http_status_as_error(false)
        .build()
        .call();
}

// -- token endpoints ----------------------------------------------------------

fn post_form(domain: &str, path: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    let body = form
        .iter()
        .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let url = format!("https://{domain}{path}");
    let resp = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body.as_bytes())
        .map_err(|e| format!("Couldn't reach the sign-in service: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Bad reply from the sign-in service (HTTP {status}): {e}"))?;
    if raw.is_empty() {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_str(&raw)
        .map_err(|_| format!("HTTP {status} from the sign-in service."))?;
    if let Some(e) = v["error"].as_str() {
        return Err(format!("Sign-in failed ({e})."));
    }
    if status >= 400 {
        return Err(format!("HTTP {status} from the sign-in service."));
    }
    Ok(v)
}

/// Name, email and picture as Cognito mapped them from the Google account.
/// The `sub`/`email`/`name`/`picture` claims out of an ID token.
///
/// These used to come from a `/oauth2/userInfo` call, which meant a network
/// round-trip inside every `store_tokens` - including the one on the refresh
/// path, which `id_token()` reaches on any expired token. The ID token beside it
/// already carries the same claims, so the call bought nothing.
///
/// The signature isn't checked here: this token arrived from Cognito's token
/// endpoint over TLS, and every field read is display-only. Anything that grants
/// access re-verifies it server-side.
fn id_claims(id_token: &str) -> Value {
    use base64::Engine;
    id_token
        .split('.')
        .nth(1)
        .and_then(|payload| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .ok()
        })
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .unwrap_or(json!({}))
}

fn store_tokens(
    cfg_domain: &str,
    client_id: &str,
    tokens: &Value,
    keep_refresh: Option<&str>,
) -> Result<Value, String> {
    let access = tokens["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("The sign-in service returned no access token.")?;
    // A refresh grant doesn't reissue the refresh token, so carry the old one.
    let refresh = tokens["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(keep_refresh)
        .unwrap_or_default();
    let expires_in = tokens["expires_in"].as_u64().unwrap_or(3600);
    let id = tokens["id_token"].as_str().unwrap_or_default();
    let profile = id_claims(id);

    let previous = read();
    let saved = json!({
        "domain": cfg_domain,
        "clientId": client_id,
        "accessToken": access,
        "refreshToken": refresh,
        "idToken": id,
        "expiresAt": now_secs() + expires_in,
        "sub": profile["sub"].as_str().or(previous["sub"].as_str()).unwrap_or_default(),
        "email": profile["email"].as_str().or(previous["email"].as_str()).unwrap_or_default(),
        "name": profile["name"].as_str().or(previous["name"].as_str()).unwrap_or_default(),
        "picture": profile["picture"].as_str().or(previous["picture"].as_str()).unwrap_or_default(),
    });
    write(&saved)?;
    Ok(status())
}

// -- public surface -----------------------------------------------------------

/// Everything the UI is allowed to know. Never includes a token.
pub fn status() -> Value {
    let v = read();
    let signed_in = v["refreshToken"]
        .as_str()
        .or(v["accessToken"].as_str())
        .is_some_and(|s| !s.is_empty());
    json!({
        "signedIn": signed_in,
        "sub": v["sub"],
        "email": v["email"],
        "name": v["name"],
        "picture": v["picture"],
    })
}

/// Run the full hosted-UI sign-in. Blocking: call from an `(async)` command.
pub fn sign_in() -> Result<Value, String> {
    let cfg = fetch_config()?;
    let verifier = random_token()?;
    let state = random_token()?;

    // Bind before opening the browser. The other order loses the race whenever the browser is already running and redirects immediately.
    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT)).map_err(|e| {
        format!("Couldn't listen on port {REDIRECT_PORT} for the sign-in redirect: {e}")
    })?;

    // `prompt=select_account` is forwarded to Google so the account chooser always
    // shows - without it Google silently reuses whichever account the browser
    // profile is already signed into. Cognito only honours `prompt` on managed
    // login branding (v2); the classic hosted UI drops it.
    let url = format!(
        "https://{}/oauth2/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256&identity_provider={}&prompt=select_account",
        cfg.domain,
        urlencode(&cfg.client_id),
        urlencode(REDIRECT_URI),
        urlencode(&cfg.scopes.join(" ")),
        urlencode(&state),
        urlencode(&s256_challenge(&verifier)),
        urlencode(&cfg.identity_provider),
    );
    crate::commands::open_browser(&url)?;

    let code = await_code(listener, &state)?;

    let tokens = post_form(
        &cfg.domain,
        "/oauth2/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &cfg.client_id),
            ("code", &code),
            ("redirect_uri", REDIRECT_URI),
            ("code_verifier", &verifier),
        ],
    )?;
    store_tokens(&cfg.domain, &cfg.client_id, &tokens, None)
}

/// Forget the session. Best-effort revoke first so the refresh token is dead server-side too, then clear locally whatever the network did.
pub fn sign_out() -> Value {
    let v = read();
    if let (Some((domain, client_id)), Some(refresh)) = (
        saved_config(),
        v["refreshToken"].as_str().filter(|s| !s.is_empty()),
    ) {
        let _ = post_form(
            &domain,
            "/oauth2/revoke",
            &[("token", refresh), ("client_id", &client_id)],
        );
        // Revoking kills the token, not the hosted-UI session cookie in the
        // browser - leave it and the next sign-in silently reuses the same
        // account instead of reaching Google's chooser. Only the browser can
        // clear it, so send it there.
        let _ = crate::commands::open_browser(&format!(
            "https://{domain}/logout?client_id={}&logout_uri={}",
            urlencode(&client_id),
            urlencode(&crate::hosted::base()),
        ));
    }
    let _ = std::fs::remove_file(path());
    status()
}

/// A usable **ID token** for the hosted API, refreshed if it is close to
pub fn id_token() -> Option<String> {
    let v = read();
    let id = v["idToken"].as_str().unwrap_or_default().to_string();
    let expires_at = v["expiresAt"].as_u64().unwrap_or(0);

    if !id.is_empty() && expires_at > now_secs() + EXPIRY_SKEW_SECS {
        return Some(id);
    }
    refresh_id_token()
}

/// Mint a new ID token now, even though the cached one has not expired.
///
/// The account's plan lives in Cognito user attributes, and those are only read
/// into a token when one is *issued* (the pool's pre-token-generation trigger
/// puts them there). A cached token is therefore a snapshot of the plan as it
/// was up to an hour ago - which is why a limit changed in the Cognito console
/// used to need a sign-out and sign-in before either app noticed.
///
/// A refresh-token grant re-runs that trigger, so this is what "sign out and
/// back in" was really doing, minus the sign-in.
pub fn refresh_id_token() -> Option<String> {
    // Settings opens two cards that both want a current plan, and the user can
    // lean on Refresh. Coalescing bursts keeps that from becoming a Cognito call
    // per card per click, while still being far shorter than any window in which
    // an attribute could plausibly change.
    const COALESCE_SECS: u64 = 15;
    static LAST: Mutex<u64> = Mutex::new(0);

    let now = now_secs();
    if let Ok(mut last) = LAST.lock() {
        if now.saturating_sub(*last) < COALESCE_SECS {
            return read()["idToken"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        *last = now;
    }

    let v = read();
    let refresh = v["refreshToken"].as_str().filter(|s| !s.is_empty())?;
    let (domain, client_id) = saved_config()?;
    match post_form(
        &domain,
        "/oauth2/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", &client_id),
            ("refresh_token", refresh),
        ],
    ) {
        Ok(tokens) => {
            let next = tokens["id_token"].as_str().unwrap_or_default().to_string();
            let _ = store_tokens(&domain, &client_id, &tokens, Some(refresh));
            (!next.is_empty()).then_some(next)
        }
        Err(_) => {
            // The refresh token is revoked or expired (60 days). Clear the
            // session so the UI asks for a fresh sign-in instead of retrying a
            // dead token on every Enhance.
            let _ = std::fs::remove_file(path());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7636 appendix B: the one published verifier/challenge pair.
    #[test]
    fn pkce_matches_the_rfc_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            s256_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn id_claims_reads_the_payload_and_survives_junk() {
        // header.payload.signature, payload = {"sub":"s1","email":"a@b.c","name":"A"}
        let token = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJzMSIsImVtYWlsIjoiYUBiLmMiLCJuYW1lIjoiQSJ9.sig";
        let claims = id_claims(token);
        assert_eq!(claims["sub"], "s1");
        assert_eq!(claims["email"], "a@b.c");
        assert_eq!(claims["name"], "A");
        // A missing claim reads as null, which store_tokens falls back through.
        assert!(claims["picture"].is_null());

        // Nothing here may panic: an empty or malformed token just has no claims.
        for bad in ["", "notatoken", "a.!!!.c", "a.eyJ9.c"] {
            assert!(id_claims(bad).get("sub").is_none());
        }
    }

    #[test]
    fn random_tokens_are_unique_and_url_safe() {
        let a = random_token().unwrap();
        let b = random_token().unwrap();
        assert_ne!(a, b);
        // must survive a query string untouched, and clear PKCE's 43-char floor
        assert!(a.len() >= 43);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_eq!(urlencode(&a), a);
    }

    #[test]
    fn redirect_params_are_parsed_and_decoded() {
        let line = "GET /?code=abc123&state=xy-z_1 HTTP/1.1";
        assert_eq!(query_param(line, "code").as_deref(), Some("abc123"));
        assert_eq!(query_param(line, "state").as_deref(), Some("xy-z_1"));
        assert_eq!(query_param(line, "error"), None);

        let denied = "GET /?error=access_denied HTTP/1.1";
        assert_eq!(
            query_param(denied, "error").as_deref(),
            Some("access_denied")
        );

        // Cognito percent-encodes error descriptions
        let encoded = "GET /?error=invalid%5Frequest HTTP/1.1";
        assert_eq!(
            query_param(encoded, "error").as_deref(),
            Some("invalid_request")
        );

        // no query at all must not panic
        assert_eq!(query_param("GET / HTTP/1.1", "code"), None);
    }

    #[test]
    fn urlencode_escapes_what_a_query_string_cannot_hold() {
        assert_eq!(
            urlencode("openid email profile"),
            "openid%20email%20profile"
        );
        assert_eq!(
            urlencode("http://localhost:17890"),
            "http%3A%2F%2Flocalhost%3A17890"
        );
        assert_eq!(urlencode("aA0-_.~"), "aA0-_.~");
    }
}
