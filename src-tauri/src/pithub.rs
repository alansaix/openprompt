//! The Pithub account this app syncs to (`pithub_sync.rs`): where the site
//! is, and a session with it. Pithub runs on AWS Amplify, so the session is a
//! Cognito one, taken in the browser like the OpenPrompt account's (`auth.rs`)
//! and kept apart from it: another site, another user pool, another file -
//! `~/.openprompt/pithub.json`, sealed by `secrets.rs`.
//!
//! The site says which Cognito and which data API it uses
//! (`GET <site>/api/desktop/auth-config`), so nothing about its backend is
//! built into the app.

use std::net::TcpListener;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

use crate::auth::{now_secs, post_form, urlencode};
use crate::paths::app_data_dir;

/// Loopback port of the sign-in redirect. Pithub's Cognito lists it as a
/// callback URL, so a backend of your own has to as well
/// (`docs/api-contract.md`).
const REDIRECT_PORT: u16 = 17891;
const REDIRECT_URI: &str = "http://localhost:17891";

/// Refresh this far before expiry, so a token can't die mid-sync.
const EXPIRY_SKEW_SECS: u64 = 120;

/// Where Pithub is. The app has no setting for it. `PIT_URL` in the
/// environment points it at another backend that speaks the same contract
/// (`docs/api-contract.md`), such as a local development server; a
/// development build also reads it from `.env`.
const SITE: &str = "https://openprompt.tech";

fn site_url() -> Result<String, String> {
    site(&std::env::var("PIT_URL").unwrap_or_else(|_| SITE.into()))
}

pub const NOT_CONNECTED: &str = "Connect OpenPrompt web in Settings → Connections to push.";

fn path() -> std::path::PathBuf {
    app_data_dir().join("pithub.json")
}

fn read() -> Value {
    crate::secrets::read_json(&path())
}

fn write(v: &Value) -> Result<(), String> {
    crate::secrets::write_json(&path(), v)
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str().filter(|s| !s.is_empty())
}

/// The site's address as typed, without a trailing slash.
fn site(address: &str) -> Result<String, String> {
    let url = address.trim().trim_end_matches('/');
    let ok = (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control());
    if !ok {
        return Err(format!("PIT_URL is not a web address: {address}"));
    }
    Ok(url.to_string())
}

/// A token goes only over TLS, or to this machine.
fn safe_endpoint(url: &str) -> bool {
    url.starts_with("https://")
        || ["http://localhost", "http://127.0.0.1"]
            .iter()
            .any(|local| {
                url.strip_prefix(local)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/']))
            })
}

/// Which Cognito to sign in with, and the data API to write to.
struct Config {
    domain: String,
    client_id: String,
    scopes: Vec<String>,
    graphql_url: String,
}

fn fetch_config(site: &str) -> Result<Config, String> {
    let url = format!("{site}/api/desktop/auth-config");
    let resp = ureq::get(&url)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("APP_VERSION"), " (desktop)"),
        )
        .call()
        .map_err(|e| format!("Couldn't reach {url}: {e}"))?;
    let status = resp.status().as_u16();
    let not_pithub = || format!("{site} did not answer like OpenPrompt (HTTP {status}).");
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|_| not_pithub())?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| not_pithub())?;
    if let Some(e) = text(&v, "error") {
        return Err(e.to_string());
    }
    let need = |key: &str| text(&v, key).map(str::to_string).ok_or_else(not_pithub);
    let graphql_url = need("graphqlUrl")?;
    if !safe_endpoint(&graphql_url) {
        return Err(format!("{site} names a data API that is not on https."));
    }
    Ok(Config {
        domain: need("domain")?.trim_end_matches('/').to_string(),
        client_id: need("clientId")?,
        scopes: v["scopes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| ["openid", "email", "profile"].map(str::to_string).to_vec()),
        graphql_url,
    })
}

/// What Settings shows. Never a token.
pub fn status() -> Value {
    let v = read();
    json!({
        "url": site_url().unwrap_or_else(|_| SITE.into()),
        "connected": text(&v, "refreshToken").or(text(&v, "accessToken")).is_some(),
        "email": text(&v, "email"),
    })
}

/// The connected account's id in Pithub's user pool, if one is connected.
pub fn connected_sub() -> Option<String> {
    text(&read(), "sub").map(str::to_string)
}

/// Sign in to Pithub in the browser. Blocking: call from an `(async)` command.
pub fn connect() -> Result<Value, String> {
    let site = site_url()?;
    let cfg = fetch_config(&site)?;
    let verifier = crate::auth::random_token()?;
    let state = crate::auth::random_token()?;

    // Bind before opening the browser, or a fast redirect is lost.
    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT)).map_err(|e| {
        format!("Couldn't listen on port {REDIRECT_PORT} for the sign-in redirect: {e}")
    })?;
    crate::commands::open_browser(&format!(
        "https://{}/oauth2/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        cfg.domain,
        urlencode(&cfg.client_id),
        urlencode(REDIRECT_URI),
        urlencode(&cfg.scopes.join(" ")),
        urlencode(&state),
        urlencode(&crate::auth::s256_challenge(&verifier)),
    ))?;
    let code = crate::auth::await_code(listener, &state, &format!("{site}/desktop/signed-in"))?;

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
    let access = text(&tokens, "access_token").ok_or("OpenPrompt's sign-in returned no token.")?;
    let profile = crate::auth::id_claims(tokens["id_token"].as_str().unwrap_or_default());
    // the access token names the account too, and is the one the data API reads
    let sub = crate::auth::id_claims(access)["sub"]
        .as_str()
        .or(profile["sub"].as_str())
        .filter(|s| !s.is_empty())
        .ok_or("OpenPrompt's sign-in did not say which account this is.")?
        .to_string();
    write(&json!({
        "url": site,
        "domain": cfg.domain,
        "clientId": cfg.client_id,
        "graphqlUrl": cfg.graphql_url,
        "accessToken": access,
        "refreshToken": tokens["refresh_token"].as_str().unwrap_or_default(),
        "expiresAt": now_secs() + tokens["expires_in"].as_u64().unwrap_or(3600),
        "sub": sub,
        "email": profile["email"].as_str().unwrap_or_default(),
    }))?;
    Ok(status())
}

/// Unblock a [`connect`] that is waiting for the browser.
pub fn cancel() {
    crate::auth::cancel_at(REDIRECT_URI);
}

/// Forget the session: best-effort revoke, then clear it here. What was
/// synced stays on Pithub.
///
/// ponytail: the browser stays signed in to Pithub's sign-in page for about an
/// hour, so connecting again within it picks the same account. Open its
/// `/logout` here once the site's address is registered as a logout URL.
pub fn disconnect() -> Value {
    let v = read();
    if let (Some(domain), Some(client_id), Some(refresh)) = (
        text(&v, "domain"),
        text(&v, "clientId"),
        text(&v, "refreshToken"),
    ) {
        let _ = post_form(
            domain,
            "/oauth2/revoke",
            &[("token", refresh), ("client_id", client_id)],
        );
    }
    let _ = write(&json!({}));
    status()
}

/// The caller's teams, invitations and plan on the hub (the `team` mutation's
/// `mine`, `docs/api-contract.md`). Teams are made, joined
/// and managed on OpenPrompt web: the app only reads them.
pub fn teams() -> Result<Value, String> {
    let s = session()?;
    let v = crate::pithub_sync::graphql(&s, "mutation Team { team(action: \"mine\") }", json!({}))?;
    if let Some(why) = v["errors"][0]["message"].as_str() {
        return Err(why.to_string());
    }
    let raw = v["data"]["team"]
        .as_str()
        .ok_or("Teams are not on this OpenPrompt yet. Deploy its backend.")?;
    let mut out: Value =
        serde_json::from_str(raw).map_err(|_| "The team answer was not JSON.".to_string())?;
    // A team made, joined or left on the web changes the groups the sign-in carries:
    // renew it the first time this run, and whenever the teams are not the ones seen.
    static SEEN: Mutex<Option<String>> = Mutex::new(None);
    let ids = out["teams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["id"].as_str())
        .collect::<Vec<_>>()
        .join(",");
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.as_deref() != Some(ids.as_str()) {
        expire();
        *seen = Some(ids);
    }
    // linking answers with the teams as they are after it, the new login on them
    if let Some(linked) = link_github(&s, &out) {
        out = linked;
    }
    crate::pithub_sync::reconcile_teams(&out);
    out["githubProblems"] = json!(crate::pithub_sync::share_repos(&out));
    Ok(out)
}

/// Tell Pithub the GitHub login connected here (it asks GitHub whose the
/// token is, and keeps only the login), so the owners of this account's
/// teams add it to their projects' repositories. Only for someone on a team,
/// and only when it is not the one Pithub has. Returns the teams as Pithub
/// answers after linking.
fn link_github(s: &Session, answer: &Value) -> Option<Value> {
    // an OpenPrompt web from before GitHub links has no `github`
    let linked = answer.get("github")?;
    let login = crate::github::status()["login"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let on_a_team = answer["teams"].as_array().is_some_and(|t| !t.is_empty());
    let token = crate::github::token()?;
    if !on_a_team
        || login.is_empty()
        || linked
            .as_str()
            .is_some_and(|l| l.eq_ignore_ascii_case(&login))
    {
        return None;
    }
    let v = crate::pithub_sync::graphql(
        s,
        "mutation Link($token: String) { team(action: \"github\", token: $token) }",
        json!({ "token": token }),
    )
    .ok()?;
    if let Some(why) = v["errors"][0]["message"].as_str() {
        crate::paths::log_line(&format!("pithub: linking GitHub: {why}"));
        return None;
    }
    v["data"]["team"]
        .as_str()
        .and_then(|a| serde_json::from_str(a).ok())
}

/// Delete the account on Pithub (the `deleteAccount` mutation,
/// `docs/api-contract.md`): the teams it owns,
/// every part it synced, then the sign-in. Safe to ask again after a failure.
pub fn delete_account() -> Result<Value, String> {
    let s = session()?;
    let v = crate::pithub_sync::graphql(&s, "mutation DeleteAccount { deleteAccount }", json!({}))?;
    let missing = "Account deletion is not on this OpenPrompt yet. Deploy its backend.";
    if let Some(why) = v["errors"][0]["message"].as_str() {
        return Err(if why.contains("FieldUndefined") {
            missing.into()
        } else {
            why.to_string()
        });
    }
    let raw = v["data"]["deleteAccount"].as_str().ok_or(missing)?;
    serde_json::from_str(raw).map_err(|_| "The deletion answer was not JSON.".to_string())
}

/// Send a bug report to the OpenPrompt team through the site
/// (`POST <site>/api/bug-report`, `docs/api-contract.md`). The site keeps the
/// address it goes to, so the app never names a recipient.
/// Needs no sign-in: a report can be about signing in.
pub fn report_bug(summary: &str, details: &str, email: &str) -> Result<(), String> {
    let site = site_url()?;
    let url = format!("{site}/api/bug-report");
    let body = json!({
        "summary": summary.trim(),
        "details": details.trim(),
        "email": email.trim(),
        "app": "desktop",
        "version": env!("APP_VERSION"),
        "platform": format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    });
    let resp = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("APP_VERSION"), " (desktop)"),
        )
        .header("Content-Type", "application/json")
        .send(body.to_string().as_bytes())
        .map_err(|e| format!("Couldn't reach {site}: {e}"))?;
    let status = resp.status().as_u16();
    let raw = resp.into_body().read_to_string().unwrap_or_default();
    let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if (200..300).contains(&status) && v["ok"].as_bool() == Some(true) {
        return Ok(());
    }
    Err(text(&v, "error")
        .map(str::to_string)
        .unwrap_or_else(|| format!("{site} could not take the report (HTTP {status}).")))
}

/// Renew the token at the next request, so it carries the teams as they are now.
fn expire() {
    let mut v = read();
    if v["refreshToken"].as_str().is_some() {
        v["expiresAt"] = json!(0);
        let _ = write(&v);
    }
}

/// What a sync needs: who it is for, and a token the data API accepts.
pub struct Session {
    pub token: String,
    /// The account's id in Pithub's user pool: the owner of every part.
    pub sub: String,
    pub graphql_url: String,
}

/// The session, with its token renewed if it is close to expiry.
pub fn session() -> Result<Session, String> {
    let mut v = read();
    let (Some(sub), Some(graphql_url)) = (text(&v, "sub"), text(&v, "graphqlUrl")) else {
        return Err(NOT_CONNECTED.into());
    };
    let (sub, graphql_url) = (sub.to_string(), graphql_url.to_string());

    if v["expiresAt"].as_u64().unwrap_or(0) <= now_secs() + EXPIRY_SKEW_SECS {
        let renewed = match (
            text(&v, "domain"),
            text(&v, "clientId"),
            text(&v, "refreshToken"),
        ) {
            (Some(domain), Some(client_id), Some(refresh)) => post_form(
                domain,
                "/oauth2/token",
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", client_id),
                    ("refresh_token", refresh),
                ],
            ),
            _ => return Err(NOT_CONNECTED.into()),
        };
        match renewed {
            Ok(tokens) => {
                // An answer without a token is not a renewal: keeping it would
                // store "no token" as good for an hour and read as signed out.
                if tokens["access_token"].as_str().is_none_or(str::is_empty) {
                    return Err("The sign-in service returned no token. Try again.".into());
                }
                v["accessToken"] = tokens["access_token"].clone();
                v["expiresAt"] = json!(now_secs() + tokens["expires_in"].as_u64().unwrap_or(3600));
                write(&v)?;
            }
            Err(e) => {
                // Only a rejected grant ends the connection. A network blip must not.
                if crate::auth::is_dead_grant(&e) {
                    let _ = write(&json!({}));
                    return Err(NOT_CONNECTED.into());
                }
                return Err(e);
            }
        }
    }
    let token = text(&v, "accessToken").ok_or(NOT_CONNECTED)?.to_string();
    Ok(Session {
        token,
        sub,
        graphql_url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_goes_only_over_tls_or_to_this_machine() {
        assert!(safe_endpoint(
            "https://x.appsync-api.us-east-1.amazonaws.com/graphql"
        ));
        assert!(safe_endpoint("http://localhost:4000/graphql"));
        assert!(safe_endpoint("http://127.0.0.1/graphql"));
        assert!(!safe_endpoint("http://localhost.example.com/graphql"));
        assert!(!safe_endpoint("http://example.com/graphql"));
    }

    #[test]
    fn the_address_is_a_web_address() {
        assert_eq!(site(" https://pithub.dev/ ").unwrap(), "https://pithub.dev");
        assert!(site("pithub.dev").is_err());
        assert!(site("https://pit hub.dev").is_err());
    }
}
