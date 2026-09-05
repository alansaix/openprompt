//! OpenPrompt account: Cognito hosted-UI + PKCE. Tokens in `~/.openprompt/auth.json`.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::paths::app_data_dir;

/// Fixed loopback port; registered as a Cognito and Google callback URL.
const REDIRECT_PORT: u16 = 17890;
const REDIRECT_URI: &str = "http://localhost:17890";

/// How long to wait for the browser sign-in before giving up.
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
    // Owner-only before rename so the refresh token is never briefly world-readable.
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

    /// 32 CSPRNG bytes, base64url'd — PKCE verifier and CSRF `state`.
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
    // Encode only the characters that actually appear in these values.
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

/// Domain/client the stored session was minted with, for refresh without a fetch.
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

/// Hand the browser off to the hosted "you're signed in" page.
///
/// The loopback port stays the OAuth `redirect_uri` - it has to, that's what
/// Cognito is registered against and how the code gets back here. But the
/// listener dies the moment the code arrives, so anything the browser asks for
/// after that (a reload, a favicon, a preconnect) hits a closed port and renders
/// blank. A 302 moves the tab onto a real server before that can happen, and
/// leaves the site's own URL in the address bar instead of `localhost:17890`.
fn respond(stream: &mut std::net::TcpStream) {
    let url = format!("{}/desktop/signed-in", crate::hosted::base());
    let _ = write!(
        stream,
        "HTTP/1.1 302 Found\r\nLocation: {url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.flush();
}

/// The request line, read to the end of the headers rather than best-effort.
fn read_request_line(stream: &mut std::net::TcpStream) -> String {
    // POSIX leaves it open whether an accepted socket inherits the listener's
    // O_NONBLOCK; say which one we want rather than depend on the platform.
    let _ = stream.set_nonblocking(false);
    // A browser may open a speculative connection and send nothing on it. Reading
    // that socket without a deadline blocks the loop, so the connection actually
    // carrying the code is never accepted - the tab then sits on
    // `localhost:17890/?code=...` until it gives up.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 8192 {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    String::from_utf8_lossy(&buf)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Keep answering the redirect for a moment after the code is in hand.
///
/// Returning drops the listener, and the port dies with it. A browser that
/// sends anything else at that point - a retry, a second racing connection, a
/// favicon - gets connection refused, and the tab renders that as "This site
/// can't be reached" while still showing `localhost:17890/?code=...`.
fn linger(listener: TcpListener) {
    std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = read_request_line(&mut stream);
                    respond(&mut stream);
                }
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    });
}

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
                let request = read_request_line(&mut stream);
                let line = request.as_str();

                if let Some(err) = query_param(line, "error") {
                    respond(&mut stream);
                    return Err(if err == "access_denied" {
                        CANCELLED.into()
                    } else {
                        format!("Google returned an error: {err}")
                    });
                }
                if let Some(code) = query_param(line, "code") {
                    // CSRF: state must match, or any open page could forge the redirect.
                    if query_param(line, "state").as_deref() != Some(state) {
                        respond(&mut stream);
                        return Err("Sign-in state didn't match. Please try again.".into());
                    }
                    respond(&mut stream);
                    linger(listener);
                    return Ok(code);
                }
                // Favicon and other stray requests: answer and keep waiting.
                respond(&mut stream);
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

/// Unblock a pending [`sign_in`] via its own listener's error path.
pub fn cancel() {
    let _ = ureq::get(&format!("{REDIRECT_URI}/?error=access_denied"))
        .config()
        .timeout_global(Some(Duration::from_secs(2)))
        .http_status_as_error(false)
        // Unblocking the listener is the whole point; don't follow it to the site.
        .max_redirects(0)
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

/// `sub`/`email`/`name`/`picture` from the ID token payload (display only).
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

    // Bind before opening the browser, or a fast redirect is lost.
    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT)).map_err(|e| {
        format!("Couldn't listen on port {REDIRECT_PORT} for the sign-in redirect: {e}")
    })?;

    // `prompt=select_account` so Google shows the chooser (Cognito v2 managed login only).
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

/// Forget the session: best-effort revoke, then clear locally.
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
        // Clear the hosted-UI cookie too, or the next sign-in reuses the same account.
        let _ = crate::commands::open_browser(&format!(
            "https://{domain}/logout?client_id={}&logout_uri={}",
            urlencode(&client_id),
            urlencode(&crate::hosted::base()),
        ));
    }
    let _ = std::fs::remove_file(path());
    status()
}

/// Usable ID token for the hosted API, refreshed if close to expiry.
pub fn id_token() -> Option<String> {
    let v = read();
    let id = v["idToken"].as_str().unwrap_or_default().to_string();
    let expires_at = v["expiresAt"].as_u64().unwrap_or(0);

    if !id.is_empty() && expires_at > now_secs() + EXPIRY_SKEW_SECS {
        return Some(id);
    }
    refresh_id_token()
}

/// True only when Cognito rejected the refresh token itself (revoked, expired,
/// or signed out elsewhere). Everything else is transient and keeps the session.
fn is_dead_grant(err: &str) -> bool {
    err.contains("invalid_grant") || err.contains("invalid_client")
}

/// Mint a new ID token now so Cognito attributes (plan) are current.
pub fn refresh_id_token() -> Option<String> {
    // Coalesce bursts (two Plan cards, repeated Refresh) into one Cognito call per 15s.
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
        Err(e) => {
            // Only a rejected grant means the session is really gone. A network
            // blip, a 5xx or throttling must not sign the user out.
            if is_dead_grant(&e) {
                let _ = std::fs::remove_file(path());
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_rejected_grant_ends_the_session() {
        assert!(is_dead_grant("Sign-in failed (invalid_grant)."));
        assert!(is_dead_grant("Sign-in failed (invalid_client)."));
        for transient in [
            "Couldn't reach the sign-in service: dns error",
            "HTTP 503 from the sign-in service.",
            "HTTP 429 from the sign-in service.",
            "Bad reply from the sign-in service (HTTP 200): timed out",
        ] {
            assert!(!is_dead_grant(transient), "{transient} must not sign out");
        }
    }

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
        assert!(claims["picture"].is_null());
        for bad in ["", "notatoken", "a.!!!.c", "a.eyJ9.c"] {
            assert!(id_claims(bad).get("sub").is_none());
        }
    }

    #[test]
    fn random_tokens_are_unique_and_url_safe() {
        let a = random_token().unwrap();
        let b = random_token().unwrap();
        assert_ne!(a, b);
        assert!(a.len() >= 43);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_eq!(urlencode(&a), a);
    }

    #[test]
    fn stragglers_still_get_the_redirect_after_the_code_lands() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let waiting = std::thread::spawn(move || await_code(listener, "st4te"));

        let mut client = std::net::TcpStream::connect(addr).unwrap();
        client
            .write_all(b"GET /?code=the-code&state=st4te HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut first = String::new();
        client.read_to_string(&mut first).unwrap();
        assert_eq!(waiting.join().unwrap().as_deref(), Ok("the-code"));

        // The browser sends one more request after sign-in has already completed.
        let mut late = std::net::TcpStream::connect(addr).expect("port still answering");
        late.write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut got = String::new();
        late.read_to_string(&mut got).unwrap();
        assert!(got.starts_with("HTTP/1.1 302 "), "{got}");
    }

    #[test]
    fn a_silent_preconnect_does_not_swallow_the_code() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let waiting = std::thread::spawn(move || await_code(listener, "st4te"));

        // Chrome/Safari preconnect: a socket that is opened and left silent.
        let _idle = std::net::TcpStream::connect(addr).unwrap();
        std::thread::sleep(Duration::from_millis(50));

        // The real redirect lands on a second connection.
        let mut client = std::net::TcpStream::connect(addr).unwrap();
        client
            .write_all(b"GET /?code=the-code&state=st4te HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        client.flush().unwrap();
        let mut got = String::new();
        client.read_to_string(&mut got).unwrap();
        assert!(got.contains("/desktop/signed-in"), "{got}");
        assert_eq!(waiting.join().unwrap().as_deref(), Ok("the-code"));
    }

    #[test]
    fn callback_survives_a_browser_that_is_slow_to_send() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let waiting = std::thread::spawn(move || await_code(listener, "st4te"));

        let mut client = std::net::TcpStream::connect(addr).unwrap();
        // The request arriving after accept() is what made the non-blocking read
        // give up and lose the code.
        std::thread::sleep(Duration::from_millis(50));
        client
            .write_all(b"GET /?code=the-code&state=st4te HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        client.flush().unwrap();

        // Read to EOF: an RST close would fail here instead of returning bytes.
        let mut got = String::new();
        client
            .read_to_string(&mut got)
            .expect("clean close, not RST");
        assert!(got.starts_with("HTTP/1.1 302 "), "{got}");
        assert!(got.contains("/desktop/signed-in"), "{got}");
        assert_eq!(waiting.join().unwrap().as_deref(), Ok("the-code"));
    }

    #[test]
    fn callback_sends_the_browser_to_the_hosted_page() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            respond(&mut stream);
        });
        let mut got = String::new();
        std::net::TcpStream::connect(addr)
            .unwrap()
            .read_to_string(&mut got)
            .unwrap();
        assert!(got.starts_with("HTTP/1.1 302 "), "{got}");
        assert!(
            got.contains(&format!(
                "Location: {}/desktop/signed-in\r\n",
                crate::hosted::base()
            )),
            "{got}"
        );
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

        let encoded = "GET /?error=invalid%5Frequest HTTP/1.1";
        assert_eq!(
            query_param(encoded, "error").as_deref(),
            Some("invalid_request")
        );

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
