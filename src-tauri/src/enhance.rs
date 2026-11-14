//! Enhance a prompt typed in another app: rewrite it through the hosted API, then write it back.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::Mutex;

/// Arm Enhance once a draft reaches this many characters.
pub const MIN_CHARS: usize = 15;

static ENHANCE_PID: AtomicI32 = AtomicI32::new(0);
static DRAFT: Mutex<String> = Mutex::new(String::new());
/// Which IDE the armed draft is in (selects the workspace context file).
static SOURCE: Mutex<String> = Mutex::new(String::new());
static BUSY: AtomicBool = AtomicBool::new(false);
/// Bumped by each run and by Stop; a run that is no longer current drops its result.
static RUN: AtomicU64 = AtomicU64::new(0);

/// Remember an enhanceable draft and its IDE. True if availability flipped.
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

/// A prompt the IDE just sent (from its transcript): if it is the armed
/// draft, the box is empty now - disarm, whatever the focused field reads.
/// True when availability flipped.
pub fn sent(prompt: &str) -> bool {
    let armed = DRAFT
        .lock()
        .map(|d| d.trim().to_string())
        .unwrap_or_default();
    if armed.is_empty() || !is_sent_draft(&armed, prompt) {
        return false;
    }
    disarm()
}

/// The transcript can wrap or trim what was typed; the start is the tell.
fn is_sent_draft(armed: &str, prompt: &str) -> bool {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (armed, prompt) = (norm(armed), norm(prompt));
    let head: String = armed.chars().take(60).collect();
    prompt == armed || (!head.is_empty() && prompt.contains(&head))
}

pub fn available() -> bool {
    ENHANCE_PID.load(Ordering::Relaxed) != 0
}

/// True while a rewrite is in flight.
pub fn busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

/// Draft text for the notch card - enough to read, not the whole novel.
pub fn draft_text() -> String {
    let d = DRAFT.lock().ok().map(|d| d.clone()).unwrap_or_default();
    if d.chars().count() <= 220 {
        return d;
    }
    d.chars().take(217).collect::<String>() + "…"
}

/// Which IDE the armed draft is in, title-cased for the notch badge.
pub fn source_name() -> String {
    let s = SOURCE.lock().ok().map(|s| s.clone()).unwrap_or_default();
    match s.as_str() {
        "cursor" => "Cursor".into(),
        "claude" => "Claude".into(),
        "antigravity" => "Antigravity".into(),
        "codex" => "Codex".into(),
        "vscode" => "VS Code".into(),
        "" => String::new(),
        other => {
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        }
    }
}

/// What the notch polls. Never includes secrets.
/// `outcome` is a short result (`done`, `copied`, `failed`, `off`) cleared after a moment.
pub fn status() -> serde_json::Value {
    serde_json::json!({
        "available": available(),
        "busy": busy(),
        "draft": draft_text(),
        "source": source_name(),
        "outcome": outcome(),
    })
}

/// Notch result, cleared a moment later so the cell returns to ready or idle.
static OUTCOME: Mutex<String> = Mutex::new(String::new());
static OUTCOME_GEN: AtomicU64 = AtomicU64::new(0);

fn outcome() -> String {
    OUTCOME.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn tell_notch() {
    crate::notch::broadcast();
}

fn show_outcome(kind: &str) {
    {
        let mut current = OUTCOME.lock().unwrap_or_else(|e| e.into_inner());
        *current = kind.to_string();
    }
    let gen = OUTCOME_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    tell_notch();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(2));
        if OUTCOME_GEN.load(Ordering::Relaxed) != gen {
            return;
        }
        OUTCOME.lock().unwrap_or_else(|e| e.into_inner()).clear();
        tell_notch();
    });
}

/// Budget for [`crate::context::enhance_context`]; the client may trim further.
/// Enough for the saved context plus the few files a request touches - more
/// only buries them.
const CONTEXT_BUDGET: usize = 20_000;

/// Longest rewrite we will ask for, whatever the draft.
const MAX_TARGET_WORDS: usize = 400;
/// Room Smart Enhance gets on top of the draft for the names the context supplies.
const SMART_EXTRA_WORDS: usize = 20;
/// Quick Enhance only cleans up, so it barely grows.
const QUICK_EXTRA_WORDS: usize = 5;

/// How long a Smart Enhance rewrite should be: the draft's own length plus
/// room for the files and names the context supplies - sharper, not longer.
pub fn target_words(draft: &str) -> usize {
    let words = draft.split_whitespace().count();
    (words + words / 2 + SMART_EXTRA_WORDS).min(MAX_TARGET_WORDS)
}

/// How long a Quick Enhance rewrite should be: about what was typed.
pub fn quick_target_words(draft: &str) -> usize {
    let words = draft.split_whitespace().count();
    (words + words / 5 + QUICK_EXTRA_WORDS).min(MAX_TARGET_WORDS)
}

/// How a draft gets rewritten.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Rewrite with project context: specific, agent-ready.
    Full,
    /// Quick Enhance: rewrite from the draft alone, no project context.
    Wording,
}

impl Mode {
    /// The allowance this mode draws on.
    fn op(self) -> crate::account::Op {
        match self {
            Mode::Full => crate::account::Op::Enhance,
            Mode::Wording => crate::account::Op::Wording,
        }
    }
}

/// Enhance through the hosted API, which counts the call itself.
fn call_api(prompt: &str, source: &str, mode: Mode) -> Result<String, String> {
    // Where the user is typing, for the call's row on the usage page.
    let store = crate::store::read_store();
    let workspace = crate::db::open()
        .ok()
        .and_then(|conn| crate::context::current_workspace(&store, &conn, source))
        .unwrap_or_default();
    let place = crate::hosted::place(None, &workspace);
    if mode == Mode::Wording {
        // The draft alone: the hosted side applies the Quick Enhance rules from `mode`.
        return crate::hosted::enhance(prompt, "", quick_target_words(prompt), "wording", &place);
    }
    let found = crate::context::enhance_context(source, prompt, CONTEXT_BUDGET);
    if let Some((folder, ctx)) = &found {
        crate::paths::log_line(&format!(
            "enhance context from {folder} ({} chars)",
            ctx.chars().count()
        ));
    }
    crate::hosted::enhance(
        prompt,
        &found.map(|(_, body)| body).unwrap_or_default(),
        target_words(prompt),
        "full",
        &place,
    )
}

/// Stop the running Enhance: the draft is left as typed.
pub fn cancel() {
    if !BUSY.swap(false, Ordering::AcqRel) {
        return;
    }
    // The hosted request cannot be interrupted: it finishes and its result is
    // dropped, because the run it belongs to is no longer the current one.
    RUN.fetch_add(1, Ordering::SeqCst);
    crate::paths::log_line("enhance: stopped");
    OUTCOME_GEN.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut current) = OUTCOME.lock() {
        current.clear();
    }
    tell_notch();
}

/// Enhance the sticky draft and write it back (background thread).
pub fn run(mode: Mode) {
    if !crate::store::engine_on("ax") {
        show_outcome("off");
        return;
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    OUTCOME_GEN.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut current) = OUTCOME.lock() {
        current.clear();
    }
    tell_notch();
    std::thread::spawn(move || {
        let pid = ENHANCE_PID.load(Ordering::Relaxed);
        let draft = DRAFT.lock().ok().map(|d| d.clone()).unwrap_or_default();
        let source = SOURCE.lock().ok().map(|s| s.clone()).unwrap_or_default();
        let result = if pid == 0 || draft.len() < MIN_CHARS {
            Err("The draft is no longer available.".to_string())
        } else {
            // Refused here once the day's allowance is spent.
            crate::account::check(mode.op()).and_then(|()| call_api(&draft, &source, mode))
        };
        if RUN.load(Ordering::SeqCst) != run {
            return; // stopped - `cancel` already cleared BUSY
        }

        BUSY.store(false, Ordering::Release);
        match result {
            Ok(enhanced) => {
                let written = crate::platform::apply_enhanced(pid, &enhanced, &source);
                disarm();
                if written {
                    show_outcome("done");
                } else {
                    crate::paths::log_line(&format!(
                        "enhance: {source} (pid {pid}) did not come forward; text left on the clipboard"
                    ));
                    show_outcome("copied");
                }
            }
            Err(e) => {
                crate::paths::log_line(&format!("enhance error: {e}"));
                show_outcome("failed");
            }
        }
    });
}
