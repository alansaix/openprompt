//! Client for openprompt.tech desktop API (`/api/desktop/{enhance,commit}`).

use serde_json::{json, Value};

/// Override with `OPENPROMPT_API_BASE` (staging, a local `next dev`, a fork).
pub fn base() -> String {
    std::env::var("OPENPROMPT_API_BASE").unwrap_or_else(|_| "https://openprompt.tech".into())
}

/// Enhance-route WAF body cap.
pub const MAX_BODY_BYTES: usize = 56_000;

/// Commit-route WAF body cap (no carve-out).
pub const MAX_COMMIT_BODY_BYTES: usize = 8_000;

/// Base64 (standard alphabet, padded).
pub fn b64(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// Trim `text` on a char boundary until the built body fits `max` bytes.
pub fn fit(text: &str, max: usize, build: impl Fn(&str) -> Value) -> (Value, usize) {
    let mut t: &str = text;
    loop {
        let body = build(t);
        let len = body.to_string().len();
        if len <= max || t.is_empty() {
            return (body, t.chars().count());
        }
        // Trim by overshoot plus a little; JSON escaping means bytes != chars.
        let over = len - max;
        let keep = t.chars().count().saturating_sub(over / 2 + 64);
        t = match t.char_indices().nth(keep) {
            Some((i, _)) => &t[..i],
            None => "",
        };
    }
}

/// What the user is told when there is no OpenPrompt session to authorize with.
pub const SIGN_IN_REQUIRED: &str =
    "Sign in to OpenPrompt to use the hosted Enhance and commit messages.";

/// POST a body to one desktop route and return the parsed JSON.
pub(crate) fn post(path: &str, body: &Value) -> Result<Value, String> {
    let token = crate::auth::id_token().ok_or(SIGN_IN_REQUIRED)?;
    let url = format!("{}{path}", base());
    let resp = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/json")
        .header("Authorization", &format!("Bearer {token}"))
        // Identify the client; ureq sends no User-Agent of its own.
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .send_json(body)
        .map_err(|e| format!("Couldn't reach {url}: {e}"))?;
    answer(resp)
}

/// GET one desktop route and return the parsed JSON.
pub(crate) fn get(path: &str) -> Result<Value, String> {
    let token = crate::auth::id_token().ok_or(SIGN_IN_REQUIRED)?;
    let url = format!("{}{path}", base());
    let resp = ureq::get(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Authorization", &format!("Bearer {token}"))
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .call()
        .map_err(|e| format!("Couldn't reach {url}: {e}"))?;
    answer(resp)
}

/// A desktop route's JSON answer, or why there is none.
fn answer(resp: ureq::http::Response<ureq::Body>) -> Result<Value, String> {
    let status = resp.status().as_u16();
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Bad response from server (HTTP {status}): {e}"))?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| {
        // an HTML error page from a proxy is the classic non-JSON case
        format!(
            "HTTP {status} with a non-JSON body: {}",
            raw.chars().take(200).collect::<String>()
        )
    })?;
    if let Some(e) = v["error"].as_str().filter(|s| !s.is_empty()) {
        return Err(format!("HTTP {status}: {e}"));
    }
    if status >= 400 {
        return Err(format!("HTTP {status} from the OpenPrompt service."));
    }
    Ok(v)
}

/// Where a hosted call is made from, for its row on the usage page: the local
/// day, and inside a project its id and name, the repository's folder name
/// (never its path) and the branch it is on. `project` when the caller knows
/// it; otherwise the project `folder` is in, if any.
pub fn place(project: Option<&str>, folder: &str) -> Value {
    let day = chrono::Local::now().format("%Y-%m-%d").to_string();
    let store = crate::store::read_store();
    let id = project
        .map(str::to_string)
        .or_else(|| crate::store::project_for_folder(&store, folder));
    let Some(id) = id.filter(|id| !id.is_empty()) else {
        return json!({ "day": day });
    };
    let name = store["projects"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["id"].as_str() == Some(id.as_str())))
        .and_then(|p| p["name"].as_str())
        .unwrap_or(&id)
        .to_string();
    // the project folder holding `folder` is the repository, as the usage sync names it
    let root = crate::store::project_folders(&store, &id)
        .into_iter()
        .filter(|f| !folder.is_empty() && std::path::Path::new(folder).starts_with(f))
        .max_by_key(String::len);
    let repo = root.as_deref().and_then(|r| {
        r.rsplit(['/', '\\'])
            .find(|s| !s.is_empty())
            .map(str::to_string)
    });
    let repo_id = root
        .as_deref()
        .and_then(|r| crate::identity::repo_id(&store, &id, r));
    let branch = root
        .as_deref()
        .and_then(|_| crate::git::current_branch(folder));
    // the account-wide id, as the usage sync sends it
    let uid = crate::identity::project_uid(&store, &id).unwrap_or(id);
    json!({ "day": day, "projectId": uid, "project": name, "repo": repo,
            "repoId": repo_id, "branch": branch })
}

/// Rewrite a prompt, with the project's context as a separate field.
pub fn enhance(
    prompt: &str,
    context: &str,
    target_words: usize,
    mode: &str,
    place: &Value,
) -> Result<String, String> {
    let p64 = b64(prompt.as_bytes());
    // Trim context, not the user's words.
    let (body, _) = fit(context, MAX_BODY_BYTES, |ctx| {
        json!({
            "prompt64": p64,
            "context64": b64(ctx.as_bytes()),
            "language": "English",
            "targetWords": target_words,
            "mode": mode,
            "place": place,
        })
    });
    let v = post("/api/desktop/enhance", &body)?;
    let enhanced = v["enhanced"].as_str().unwrap_or("").trim().to_string();
    if enhanced.is_empty() {
        return Err("The model returned an empty result.".into());
    }
    Ok(enhanced)
}

/// Write a commit message from a diff.
pub fn commit_message(diff: &str, place: &Value) -> Result<(String, String), String> {
    let (body, _) = fit(
        diff,
        MAX_COMMIT_BODY_BYTES,
        |d| json!({ "diff64": b64(d.as_bytes()), "place": place }),
    );
    let v = post("/api/desktop/commit", &body)?;
    let summary = v["summary"].as_str().unwrap_or("").trim().to_string();
    if summary.is_empty() {
        return Err("The model returned an empty result.".into());
    }
    Ok((
        summary,
        v["description"].as_str().unwrap_or("").trim().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4648 vectors: padding for every remainder, and multi-byte UTF-8.
    #[test]
    fn b64_known_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"M"), "TQ==");
        assert_eq!(b64(b"Ma"), "TWE=");
        assert_eq!(b64(b"Man"), "TWFu");
        assert_eq!(b64("é".as_bytes()), "w6k=");
        // the whole point: WAF-triggering code becomes a harmless alphabet
        assert_eq!(b64(b"<script>"), "PHNjcmlwdD4=");
    }

    /// Every body fits under the WAF limit; the protected field survives.
    #[test]
    fn bodies_fit_under_the_waf_limit() {
        let prompt = "fix the login bug";
        let p64 = b64(prompt.as_bytes());
        let build = |ctx: &str| {
            json!({ "prompt64": p64, "context64": b64(ctx.as_bytes()),
                    "language": "English", "targetWords": 100 })
        };
        for n in [0usize, 100, 8_000, MAX_BODY_BYTES, MAX_BODY_BYTES * 3] {
            let ctx = "x".repeat(n);
            let (body, sent) = fit(&ctx, MAX_BODY_BYTES, build);
            let len = body.to_string().len();
            assert!(len <= MAX_BODY_BYTES, "{n} chars produced {len} bytes");
            assert_eq!(body["prompt64"], p64, "the prompt is never trimmed");
            assert!(sent <= n);
            if n <= 100 {
                assert_eq!(sent, n, "small payloads go through whole");
            }
        }
        // Cut on a char boundary; account for base64 inflation.
        let (body, _) = fit(&"é\"\n".repeat(MAX_BODY_BYTES), MAX_BODY_BYTES, build);
        assert!(body.to_string().len() <= MAX_BODY_BYTES);

        // Diff bodies trim the diff under the commit WAF cap.
        let huge = "+line\n".repeat(MAX_BODY_BYTES);
        let (body, sent) = fit(
            &huge,
            MAX_COMMIT_BODY_BYTES,
            |d| json!({ "diff64": b64(d.as_bytes()) }),
        );
        assert!(body.to_string().len() <= MAX_COMMIT_BODY_BYTES);
        assert!(sent > 0 && sent < huge.chars().count());
    }
}
