//! The browser sign-in pieces Pithub's connect uses (`pithub.rs`): Cognito's
//! hosted UI with PKCE, a loopback listener for the redirect, and the token
//! endpoint. The app has no account of its own: Pithub is the only sign-in.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long to wait for the browser sign-in before giving up.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

pub(crate) fn now_secs() -> u64 {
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
pub(crate) fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("No secure randomness available: {e}"))?;
    Ok(b64url(&bytes))
}

pub(crate) fn s256_challenge(verifier: &str) -> String {
    use sha2::{Digest, Sha256};
    b64url(&Sha256::digest(verifier.as_bytes()))
}

pub(crate) fn urlencode(s: &str) -> String {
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

/// Hand the browser off to `done`, the hosted "you're signed in" page.
///
/// The loopback port stays the OAuth `redirect_uri` - it has to, that's what
/// Cognito is registered against and how the code gets back here. But the
/// listener dies the moment the code arrives, so anything the browser asks for
/// after that (a reload, a favicon, a preconnect) hits a closed port and renders
/// blank. A 302 moves the tab onto a real server before that can happen, and
/// leaves the site's own URL in the address bar instead of `localhost:17890`.
fn respond(stream: &mut std::net::TcpStream, done: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 302 Found\r\nLocation: {done}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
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
fn linger(listener: TcpListener, done: String) {
    std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = read_request_line(&mut stream);
                    respond(&mut stream, &done);
                }
                _ => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    });
}

/// Block until the browser comes back, and return the authorization code.
/// The tab is then sent on to `done`.
pub(crate) fn await_code(listener: TcpListener, state: &str, done: &str) -> Result<String, String> {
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
                    respond(&mut stream, done);
                    return Err(if err == "access_denied" {
                        CANCELLED.into()
                    } else if let Some(why) = query_param(line, "error_description") {
                        // a refusal by the pool's pre sign-up trigger, said plainly
                        let why = why.trim_start_matches("PreSignUp failed with error ");
                        // Cognito adds a period after the reason's own
                        why.strip_suffix('.')
                            .filter(|w| w.ends_with('.'))
                            .unwrap_or(why)
                            .to_string()
                    } else {
                        format!("The sign-in page returned an error: {err}")
                    });
                }
                if let Some(code) = query_param(line, "code") {
                    // CSRF: state must match, or any open page could forge the redirect.
                    if query_param(line, "state").as_deref() != Some(state) {
                        respond(&mut stream, done);
                        return Err("Sign-in state didn't match. Please try again.".into());
                    }
                    respond(&mut stream, done);
                    linger(listener, done.to_string());
                    return Ok(code);
                }
                // Favicon and other stray requests: answer and keep waiting.
                respond(&mut stream, done);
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

/// Unblock whichever sign-in is waiting on `redirect_uri`.
pub(crate) fn cancel_at(redirect_uri: &str) {
    let _ = ureq::get(&format!("{redirect_uri}/?error=access_denied"))
        .config()
        .timeout_global(Some(Duration::from_secs(2)))
        .http_status_as_error(false)
        // Unblocking the listener is the whole point; don't follow it to the site.
        .max_redirects(0)
        .build()
        .call();
}

// -- token endpoints ----------------------------------------------------------

pub(crate) fn post_form(domain: &str, path: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    let body = form
        .iter()
        .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let url = format!("https://{domain}{path}");
    let resp = ureq::post(&url)
        .config()
        // a refresh runs under the session lock: a stalled connection would
        // hold every push, Enhance and sign-out behind it
        .timeout_global(Some(Duration::from_secs(20)))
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
        // revoking a token answers 200 with nothing; a refusal with nothing
        // is still a refusal
        return if status >= 400 {
            Err(format!("HTTP {status} from the sign-in service."))
        } else {
            Ok(json!({}))
        };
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
pub(crate) fn id_claims(id_token: &str) -> Value {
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

/// True only when Cognito rejected the refresh token itself (revoked, expired,
/// or signed out elsewhere). Everything else is transient and keeps the session.
pub(crate) fn is_dead_grant(err: &str) -> bool {
    err.contains("invalid_grant") || err.contains("invalid_client")
}
