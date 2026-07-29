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
static BUSY: AtomicBool = AtomicBool::new(false);

/// Remember an enhanceable draft. Returns true when availability flipped.
pub fn arm(pid: i32, draft: &str) -> bool {
    let was = ENHANCE_PID.swap(pid, Ordering::Relaxed) == 0;
    if let Ok(mut d) = DRAFT.lock() {
        *d = draft.to_string();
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

fn call_api(prompt: &str) -> Result<String, String> {
    // /api/desktop/enhance is this app's own endpoint: the draft and the active
    // project's context ([`crate::context`] — instructions, related prompts,
    // indexed files) stay separate fields, and the Lambda behind it puts the
    // context in its own system block rather than in the user turn.
    //
    // targetWords stays at the free-tier ceiling (100): the desktop app carries
    // no Cognito token, so asking for more would come back 401.
    let body = serde_json::json!({
        "prompt": prompt,
        "context": crate::context::block(prompt),
        "language": "English",
        "targetWords": 100
    });
    let url = format!("{}/api/desktop/enhance", api_base());
    let resp = ureq::post(&url)
        .header("Content-Type", "application/json")
        .send_json(&body)
        .map_err(|_| "Couldn't reach the enhancement service.".to_string())?;
    let v: serde_json::Value = resp
        .into_body()
        .read_json()
        .map_err(|_| "Bad response from server.".to_string())?;
    if let Some(e) = v["error"].as_str() {
        return Err(e.to_string());
    }
    let enhanced = v["enhanced"].as_str().unwrap_or("").trim().to_string();
    if enhanced.is_empty() {
        return Err("The model returned an empty result.".into());
    }
    Ok(enhanced)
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
        let result = if pid == 0 || draft.len() < MIN_CHARS {
            Err("The draft is no longer available.".to_string())
        } else {
            call_api(&draft)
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
