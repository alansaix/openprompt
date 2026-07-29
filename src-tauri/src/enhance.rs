//! Cross-platform tray "Enhance prompt" action.
//!
//! Platform watchers ([`crate::platform`]) arm a sticky draft while a chat box
//! has enough text; clicking the tray item calls the AIPub API and writes the
//! result back via Accessibility / UI Automation / paste.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Mutex;

/// Show the tray item once a draft reaches this many chars.
pub const MIN_CHARS: usize = 15;

static ENHANCE_PID: AtomicI32 = AtomicI32::new(0);
static DRAFT: Mutex<String> = Mutex::new(String::new());
/// Which IDE the armed draft is sitting in ("claude" / "cursor" / …). Used to
/// work out which workspace — and therefore which context file — applies.
static SOURCE: Mutex<String> = Mutex::new(String::new());
static BUSY: AtomicBool = AtomicBool::new(false);

/// Remember an enhanceable draft and the IDE it is in. Returns true when
/// availability flipped.
pub fn arm(pid: i32, source: &str, draft: &str) -> bool {
    let was = ENHANCE_PID.swap(pid, Ordering::Relaxed) == 0;
    if let Ok(mut d) = DRAFT.lock() {
        *d = draft.to_string();
    }
    if let Ok(mut s) = SOURCE.lock() {
        *s = source.to_lowercase();
    }
    was
}

/// Drop the sticky draft. Returns true when availability flipped.
pub fn disarm() -> bool {
    let was = ENHANCE_PID.swap(0, Ordering::Relaxed) != 0;
    if was {
        if let Ok(mut d) = DRAFT.lock() {
            d.clear();
        }
        if let Ok(mut s) = SOURCE.lock() {
            s.clear();
        }
    }
    was
}

pub fn available() -> bool {
    ENHANCE_PID.load(Ordering::Relaxed) != 0
}

/// True while an enhance API call is in flight (drives the tray status).
pub fn busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

fn engine_on() -> bool {
    crate::store::read_store()["settings"]["engines"]["ax"].as_bool() != Some(false)
}

fn api_base() -> String {
    std::env::var("AIPUB_API_BASE").unwrap_or_else(|_| "https://www.aipub.io".into())
}

/// The WAF's size carve-out for `/api/desktop/enhance` allows bodies past 8 KB
/// (verified to at least 70 KB); the binding cap is the endpoint's own
/// 40,000-char context limit. Base64 inflates by 4/3, so this leaves the full
/// context budget usable plus margin for the prompt and the JSON envelope.
const MAX_BODY_BYTES: usize = 56_000;
/// Budget handed to [`crate::context::enhance_context`] for assembling the
/// context; `fit_body` still trims to the wire limit if it overshoots.
const CONTEXT_BUDGET: usize = 30_000;

/// Base64 (standard alphabet, padded). Hand-rolled to stay dependency-free;
/// encode-only is all the wire needs.
fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        out.push(T[(n >> 18 & 63) as usize] as char);
        out.push(T[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6 & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Build the request body, trimming the context until the serialized body fits
/// under [`MAX_BODY_BYTES`]. Returns the body and the context length actually
/// sent (for the error message). The prompt is never trimmed — losing the
/// user's own words to make room for background would be the wrong trade.
///
/// Both text fields go over the wire base64ed: raw source code in a JSON body
/// matches the WAF's XSS/SQLi/LFI body-inspection rules, and CloudFront 403s
/// the request before it reaches the route. Base64's alphabet can't match any
/// of those patterns; the route decodes `prompt64`/`context64`.
fn fit_body(prompt: &str, context: &str) -> (serde_json::Value, usize) {
    let build = |ctx: &str| {
        serde_json::json!({
            "prompt64": b64(prompt.as_bytes()),
            "context64": b64(ctx.as_bytes()),
            "language": "English",
            "targetWords": 100
        })
    };
    let mut ctx: &str = context;
    loop {
        let body = build(ctx);
        let len = body.to_string().len();
        if len <= MAX_BODY_BYTES || ctx.is_empty() {
            return (body, ctx.chars().count());
        }
        // Trim by the overshoot plus a little, on a char boundary. JSON
        // escaping means bytes != chars, so this converges rather than
        // computing a single exact cut.
        let over = len - MAX_BODY_BYTES;
        let keep = ctx.chars().count().saturating_sub(over / 2 + 64);
        ctx = match ctx.char_indices().nth(keep) {
            Some((i, _)) => &ctx[..i],
            None => "",
        };
    }
}

fn call_api(prompt: &str, source: &str) -> Result<String, String> {
    // /api/desktop/enhance is this app's own endpoint: the draft and the
    // context stay separate fields, and the Lambda behind it puts the context
    // in its own system block rather than in the user turn.
    //
    // The context is the OpenPrompt.context.mdc file sitting in whichever
    // workspace the IDE has open — read fresh off disk, so what steers the
    // rewrite is exactly the file the user can see. No file, no context.
    //
    // targetWords stays at the free-tier ceiling (100): the desktop app carries
    // no Cognito token, so asking for more would come back 401.
    let found = crate::context::enhance_context(source, prompt, CONTEXT_BUDGET);
    if let Some((folder, ctx)) = &found {
        log_err(&format!(
            "enhance context from {folder} ({} chars)",
            ctx.chars().count()
        ));
    }
    let context = found.map(|(_, body)| body).unwrap_or_default();
    let (body, context_len) = fit_body(prompt, &context);
    let url = format!("{}/api/desktop/enhance", api_base());
    // `.status_as_error(false)` is what makes a 4xx/5xx readable: ureq's default
    // turns them into a transport Err, so the server's own JSON `error` (the
    // useful part — "Prompt too long", "Sign in at aipub.io", a rate limit)
    // never reaches the user. Everything here reports the real cause instead:
    // a blanket "couldn't reach the service" sent me hunting a network problem
    // that didn't exist.
    let resp = ureq::post(&url)
        .config()
        .http_status_as_error(false)
        .build()
        .header("Content-Type", "application/json")
        // ureq sends no User-Agent of its own, and an unidentified client is
        // the kind of thing edge protections take an interest in.
        .header(
            "User-Agent",
            concat!("OpenPrompt/", env!("CARGO_PKG_VERSION"), " (desktop)"),
        )
        .send_json(&body)
        .map_err(|e| format!("Couldn't reach {url}: {e} (context {context_len} chars)"))?;
    let status = resp.status().as_u16();
    let raw = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("Bad response from server (HTTP {status}): {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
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
        return Err(format!("HTTP {status} from the enhancement service."));
    }
    let enhanced = v["enhanced"].as_str().unwrap_or("").trim().to_string();
    if enhanced.is_empty() {
        return Err("The model returned an empty result.".into());
    }
    Ok(enhanced)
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

    /// The body must land under the WAF limit whatever the context size, and
    /// the user's own prompt must survive intact.
    #[test]
    fn body_fits_under_waf_limit() {
        let prompt = "fix the login bug";
        for n in [0usize, 100, 8_000, MAX_BODY_BYTES, MAX_BODY_BYTES * 3] {
            let ctx = "x".repeat(n);
            let (body, sent) = fit_body(prompt, &ctx);
            let len = body.to_string().len();
            assert!(len <= MAX_BODY_BYTES, "{n} chars produced {len} bytes");
            assert_eq!(
                body["prompt64"],
                b64(prompt.as_bytes()),
                "the prompt is never trimmed"
            );
            assert!(sent <= n);
            if n <= 100 {
                assert_eq!(sent, n, "small contexts go through whole");
            }
        }
        // multi-byte content must not panic on a char boundary, and base64's
        // 4/3 inflation must not defeat the trimming loop
        let (body, _) = fit_body(prompt, &"é\"\n".repeat(MAX_BODY_BYTES));
        assert!(body.to_string().len() <= MAX_BODY_BYTES);
        // a prompt that alone exceeds the limit still yields a body, empty ctx
        // (sized off the constant so raising the limit can't quietly void this)
        let huge = "y".repeat(MAX_BODY_BYTES + 1_000);
        let (body, sent) = fit_body(&huge, "some context");
        assert_eq!(sent, 0);
        assert_eq!(body["context64"], "");
    }
}

fn log_err(msg: &str) {
    use std::io::Write;
    let p = crate::paths::app_data_dir().join("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{} enhance error: {msg}", crate::store::now_ms());
    }
}

/// Enhance the sticky draft and write it back (background thread).
pub fn run(handle: tauri::AppHandle) {
    if !engine_on() {
        crate::tray::flash(&handle, "Enhance off");
        return;
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::tray::set_status(&handle, "Enhancing…");
    std::thread::spawn(move || {
        let pid = ENHANCE_PID.load(Ordering::Relaxed);
        let draft = DRAFT.lock().ok().map(|d| d.clone()).unwrap_or_default();
        let source = SOURCE.lock().ok().map(|s| s.clone()).unwrap_or_default();
        let result = if pid == 0 || draft.len() < MIN_CHARS {
            Err("The draft is no longer available.".to_string())
        } else {
            call_api(&draft, &source)
        };

        match result {
            Ok(enhanced) => {
                crate::platform::apply_enhanced(pid, &enhanced);
                if disarm() {
                    crate::tray::refresh(&handle);
                }
                crate::tray::flash(&handle, "Enhanced");
            }
            Err(e) => {
                log_err(&e);
                crate::tray::flash(&handle, "Enhance failed");
            }
        }
        BUSY.store(false, Ordering::Release);
    });
}
