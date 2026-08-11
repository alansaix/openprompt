//! Client for openprompt.tech desktop API (`/api/desktop/{enhance,commit}`).

use serde_json::{json, Value};

/// Override with `OPENPROMPT_API_BASE` (staging, a local `next dev`, a fork).
pub fn base() -> String {
    std::env::var("OPENPROMPT_API_BASE").unwrap_or_else(|_| "https://openprompt.tech".into())
}

/// The WAF's size carve-out covers the *enhance* route only (verified to at
pub const MAX_BODY_BYTES: usize = 56_000;

/// The commit route has no carve-out, so the WAF's default 8,192-byte body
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
        // Trim by the overshoot plus a little. JSON escaping means bytes != chars, so this converges rather than computing a single exact cut.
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
fn post(path: &str, body: &Value) -> Result<Value, String> {
    let token = crate::auth::id_token().ok_or(SIGN_IN_REQUIRED)?;
    let url = format!("{}{path}", base());
    let resp = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/json")
        .header("Authorization", &format!("Bearer {token}"))
        // ureq sends no User-Agent of its own, and an unidentified client is the kind of thing edge protections take an interest in.
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .send_json(body)
        .map_err(|e| format!("Couldn't reach {url}: {e}"))?;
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

/// Rewrite a prompt, with the project's context as a separate field.
pub fn enhance(
    prompt: &str,
    context: &str,
    target_words: usize,
    mode: &str,
) -> Result<String, String> {
    let p64 = b64(prompt.as_bytes());
    // the context is what gets trimmed - losing the user's own words to make room for background would be the wrong trade
    let (body, _) = fit(context, MAX_BODY_BYTES, |ctx| {
        json!({
            "prompt64": p64,
            "context64": b64(ctx.as_bytes()),
            "language": "English",
            "targetWords": target_words,
            "mode": mode,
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
pub fn commit_message(diff: &str) -> Result<(String, String), String> {
    let (body, _) = fit(
        diff,
        MAX_COMMIT_BODY_BYTES,
        |d| json!({ "diff64": b64(d.as_bytes()) }),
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

    /// Every body must land under the WAF limit whatever the payload size, and the field the caller chose to protect must survive intact.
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
        // multi-byte content must not panic on a char boundary, and base64's 4/3 inflation must not defeat the trimming loop
        let (body, _) = fit(&"é\"\n".repeat(MAX_BODY_BYTES), MAX_BODY_BYTES, build);
        assert!(body.to_string().len() <= MAX_BODY_BYTES);

        // a diff body trims the diff itself - there is no other field to give, and it must land under the commit route's un-carved-out WAF cap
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
