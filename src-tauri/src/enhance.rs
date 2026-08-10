//! Cross-platform tray "Enhance prompt" action.
//!
//! Platform watchers ([`crate::platform`]) arm a sticky draft while a chat box
//! has enough text; clicking the tray item rewrites it and writes the result
//! back via Accessibility / UI Automation / paste.
//!
//! Two ways to rewrite, chosen by the `enhanceAgent` setting: the hosted API
//! (default — fast, hosted) or the connected agent CLI over ACP (local, free,
//! slower). The API is also the fallback when the agent fails, so the choice
//! can never leave the tray item dead.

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

/// Full draft for the enhance popup — enough to read, not the whole novel.
pub fn draft_text() -> String {
    let d = DRAFT.lock().ok().map(|d| d.clone()).unwrap_or_default();
    if d.chars().count() <= 220 {
        return d;
    }
    d.chars().take(217).collect::<String>() + "…"
}

/// Which IDE the armed draft is in, title-cased for the popup badge.
pub fn source_name() -> String {
    let s = SOURCE.lock().ok().map(|s| s.clone()).unwrap_or_default();
    match s.as_str() {
        "cursor" => "Cursor".into(),
        "claude" => "Claude".into(),
        "antigravity" => "Antigravity".into(),
        "" => String::new(),
        other => {
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        }
    }
}

/// What the enhance popup polls — never includes secrets.
pub fn status() -> serde_json::Value {
    serde_json::json!({
        "available": available(),
        "busy": busy(),
        "draft": draft_text(),
        "source": source_name(),
    })
}

fn engine_on() -> bool {
    crate::store::read_store()["settings"]["engines"]["ax"].as_bool() != Some(false)
}

/// Budget handed to [`crate::context::enhance_context`] for assembling the
/// context; the client trims further if the wire body overshoots.
const CONTEXT_BUDGET: usize = 30_000;

/// Longest rewrite we will ask for, whatever the draft. Was 1000; a big
/// target is licence to pad, and padding is where rewrites drift away from
/// what the user actually asked.
const MAX_TARGET_WORDS: usize = 400;
/// Shortest, so a three-word draft still gets a usable prompt back — without
/// forcing a one-liner to balloon into an essay that invents requirements.
const MIN_TARGET_WORDS: usize = 40;

/// How long the rewrite should be, sized from the draft.
///
/// A fixed target was the bug: 100 words truncates a detailed draft and pads a
/// terse one. An enhanced prompt is longer than its draft — it spells out the
/// goal, the inputs and the expected output — so the target grows with the
/// input and then stops, because past ~1000 words the model is padding rather
/// than specifying.
///
/// It is a *soft* target either way: the rules tell the model never to pad to
/// hit it and never to drop detail to fit it.
pub fn target_words(draft: &str) -> usize {
    let words = draft.split_whitespace().count();
    (MIN_TARGET_WORDS + words * 2).clamp(MIN_TARGET_WORDS, MAX_TARGET_WORDS)
}

/// Enhance through the connected agent CLI instead of the hosted API.
///
/// Same two inputs as [`call_api`] — the draft and the workspace's context file
/// — assembled into one prompt because ACP has no separate system channel for a
/// one-shot turn. The trade against the API is the point of offering both: this
/// keeps the draft and the context on the machine and costs nothing, but runs
/// at CLI speed (seconds, not sub-second) and depends on the user's own agent.
/// Opening line of the Enhance ask, shared with capture::parse for the same
/// reason as [`crate::acp::COMMIT_ASK_HEAD`].
pub const ENHANCE_ASK_HEAD: &str =
    "Rewrite the prompt below so a coding agent can act on it:";

/// How a draft gets rewritten. `Wording` exists because a full rewrite is
/// sometimes the wrong tool: the draft already says what the user means and
/// only needs its grammar and phrasing cleaned — with no context fetched, it
/// is also the fast, near-zero-token path.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Rewrite with project context: specific, agent-ready.
    Full,
    /// Fix grammar, spelling and phrasing only — keep the words and the size.
    Wording,
}

fn call_agent(prompt: &str, source: &str, mode: Mode) -> Result<String, String> {
    if mode == Mode::Wording {
        // no context and no workspace needed — the draft is the whole input
        let ask = format!(
            "{ENHANCE_ASK_HEAD} fix ONLY grammar, spelling and awkward phrasing.\n\
             Keep the author's words, intent, order and length — do not add detail, \
             structure or requirements, and do not remove any.\n\
             Output ONLY the corrected prompt: no preamble, no code fences.\n\n\
             Prompt:\n---\n{prompt}\n---"
        );
        let cwd = crate::paths::home_dir().to_string_lossy().into_owned();
        let out = strip_fences(&crate::acp::prompt(&cwd, &ask)?);
        if out.is_empty() {
            return Err("The agent returned an empty result.".into());
        }
        return Ok(out);
    }
    let found = crate::context::enhance_context(source, prompt, CONTEXT_BUDGET);
    let (folder, context) = found.unwrap_or_default();
    let cwd = if std::path::Path::new(&folder).is_dir() {
        folder
    } else {
        crate::paths::home_dir().to_string_lossy().into_owned()
    };
    let ask = full_ask(prompt, &context);
    let out = crate::acp::prompt(&cwd, &ask)?;
    let out = strip_fences(&out);
    if out.is_empty() {
        return Err("The agent returned an empty result.".into());
    }
    Ok(out)
}

/// The Full-mode rewrite ask, shared by the tray flow and the Agent Mode
/// composer so both rewrites behave identically.
///
/// These rules mirror the hosted Lambda's, deliberately: the two paths are
/// meant to be interchangeable, and that wording is the one shown to
/// actually rewrite. A softer phrasing here ("no longer than…") got the
/// agent to hand a short draft straight back unchanged.
///
/// ENHANCE_ASK_HEAD must stay the literal opening — capture matches on it to
/// keep our own asks out of the user's prompt history.
fn full_ask(prompt: &str, context: &str) -> String {
    let target = target_words(prompt);
    let rules = format!(
        "{ENHANCE_ASK_HEAD} specific and unambiguous, so it can act without asking \
         follow-up questions.\n\n\
         - Aim for about {target} words (a soft target — never pad with filler, never drop \
         essential detail to hit it).\n\
         - Preserve the original intent and every concrete detail (file names, symbols, \
         constraints, formats). Do NOT invent requirements they did not imply.\n\
         - The rewrite must ask for exactly what the draft asks — the same task, the same \
         scope. If the draft and the project context seem to pull different ways, the \
         draft wins: context supplies names and conventions, never new direction.\n\
         - Match the shape of the request. A one-line tweak (\"rename this\", \"fix the \
         typo\") becomes a one-line instruction — no goals, no acceptance criteria, no \
         steps. Only a request that is genuinely a feature or an investigation earns \
         that structure. Elaborating a small ask is the most common way to make it \
         worse.\n\
         - Fix grammar, spelling, and awkward phrasing.\n\
         - State the goal, the relevant inputs, the constraints, and the expected output.\n\
         - Say WHAT to achieve, never HOW to implement it: no step-by-step edit plans, no \
         code, no \"change file X like this\". Naming the relevant files, functions and \
         conventions is welcome — deciding the edits is the coding agent's job.\n\
         - Output ONLY the rewritten prompt: no preamble, no explanation, no code fences.\n\
         - Write the prompt as an instruction to the agent. Never address the developer and \
         never ask them questions — an unclear draft still becomes an instruction.\n\
         - Write plain text — no Markdown headings, bullets or tables."
    );
    if context.trim().is_empty() {
        format!("{rules}\n\nPrompt:\n---\n{prompt}\n---")
    } else {
        format!(
            "{rules}\n- Use the project context to make the prompt specific: name the real \
             files, functions and conventions it reveals instead of vague references. Never \
             restate the context itself.\n\n\
             Project context:\n---\n{context}\n---\n\nPrompt:\n---\n{prompt}\n---"
        )
    }
}

/// Enhance a draft typed in the Agent Mode composer — the same feature the
/// tray offers for outside apps, brought into the in-app chat.
///
/// Same rules and the same agent-first / cloud-fallback policy as the tray
/// flow. The context differs: the tray resolves "whichever IDE holds the
/// draft", here the project is already known, so its own index digest steers
/// the rewrite.
pub fn enhance_chat_draft(project_id: &str, folder: &str, draft: &str) -> Result<String, String> {
    let draft = draft.trim();
    if draft.is_empty() {
        return Err("Type a task first.".into());
    }
    let context: String = crate::context::ide_digest(project_id)
        .unwrap_or_default()
        .chars()
        .take(CONTEXT_BUDGET)
        .collect();
    // Only the hosted path is metered — the agent branch below is the user's
    // own CLI on their own machine, which no plan limits. So the check goes
    // inside the closure, not before the branch: a free account whose Smart
    // Enhance allowance is spent can still enhance through a connected agent.
    let api = || {
        crate::account::check(crate::account::Op::Enhance)?;
        crate::hosted::enhance(draft, &context, target_words(draft), "full")
    };
    let out = if crate::acp::enhance_on() {
        let cwd = if std::path::Path::new(folder).is_dir() {
            folder.to_string()
        } else {
            crate::paths::home_dir().to_string_lossy().into_owned()
        };
        crate::acp::prompt(&cwd, &full_ask(draft, &context)).or_else(|e| {
            log_err(&format!("agent enhance failed, using the API: {e}"));
            api()
        })
    } else {
        api()
    }?;
    let out = strip_fences(&out);
    if out.is_empty() {
        return Err("The rewrite came back empty.".into());
    }
    Ok(out)
}

/// Drop a wrapping code fence if the model added one. Anything else it says is
/// left alone — trimming further risks eating the rewrite itself.
fn strip_fences(text: &str) -> String {
    let t = text.trim();
    let Some(rest) = t.strip_prefix("```") else {
        return t.to_string();
    };
    // ```lang\n … \n```
    let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or("");
    body.trim_end()
        .strip_suffix("```")
        .unwrap_or(body)
        .trim()
        .to_string()
}

/// Enhance through the hosted API.
///
/// The context is the OpenPrompt.context.mdc file sitting in whichever
/// workspace the IDE has open — read fresh off disk, so what steers the rewrite
/// is exactly the file the user can see. No file, no context.
fn call_api(prompt: &str, source: &str, mode: Mode) -> Result<String, String> {
    // Free-plan allowance, checked before the request rather than after: the
    // route refuses a spent quota anyway, and failing here means the tray says
    // why immediately instead of after a round trip. Smart Enhance and Fix
    // Wording are metered separately, so the mode decides which allowance.
    crate::account::check(match mode {
        Mode::Wording => crate::account::Op::Wording,
        Mode::Full => crate::account::Op::Enhance,
    })?;
    if mode == Mode::Wording {
        // no context, and a target the size of the draft itself: the route's
        // "aim for about N words" rule then leaves no room to elaborate
        let words = prompt.split_whitespace().count().max(10);
        return crate::hosted::enhance(prompt, "", words, "wording");
    }
    let found = crate::context::enhance_context(source, prompt, CONTEXT_BUDGET);
    if let Some((folder, ctx)) = &found {
        log_err(&format!(
            "enhance context from {folder} ({} chars)",
            ctx.chars().count()
        ));
    }
    crate::hosted::enhance(
        prompt,
        &found.map(|(_, body)| body).unwrap_or_default(),
        target_words(prompt),
        "full",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rewrite length follows the draft: a one-liner gets a usable floor, a
    /// long brief gets room, and nothing gets more than the cap. A fixed target
    /// was the bug — it truncated detailed prompts and padded terse ones.
    #[test]
    fn target_length_follows_the_draft() {
        assert_eq!(target_words(""), MIN_TARGET_WORDS);
        assert_eq!(target_words("fix login"), MIN_TARGET_WORDS + 4);
        let brief = "word ".repeat(120);
        assert_eq!(target_words(&brief), MIN_TARGET_WORDS + 240);
        // and it stops rather than growing forever
        assert_eq!(target_words(&"word ".repeat(5_000)), MAX_TARGET_WORDS);
        // monotonic: a longer draft never asks for less
        let mut last = 0;
        for n in [0, 1, 10, 50, 200, 800, 5_000] {
            let t = target_words(&"word ".repeat(n));
            assert!(t >= last, "{n} words asked for {t}, less than {last}");
            last = t;
        }
    }

    /// A model that wraps its answer in a fence must not have the fence pasted
    /// into the user's chat box — but its own text must survive intact.
    #[test]
    fn fences_come_off_and_nothing_else_does() {
        assert_eq!(strip_fences("Fix the login bug"), "Fix the login bug");
        assert_eq!(strip_fences("```\nFix the login bug\n```"), "Fix the login bug");
        assert_eq!(
            strip_fences("```text\nAdd retry to `login()`\n```"),
            "Add retry to `login()`"
        );
        // an inline backtick run is not a wrapper
        assert_eq!(strip_fences("use ```code``` here"), "use ```code``` here");
        assert_eq!(strip_fences("   "), "");
    }

    /// Enhance through the real agent. Ignored: needs a connected, signed-in
    /// CLI, and spends the user's own quota.
    #[test]
    #[ignore]
    fn real_agent_enhances_a_draft() {
        let out = call_agent("fix the login thing its broken", "", Mode::Full).expect("agent");
        println!("enhanced: {out}");
        assert!(!out.is_empty());
        assert!(!out.starts_with("```"), "fences reached the caller: {out}");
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
pub fn run(handle: tauri::AppHandle, mode: Mode) {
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
        } else if crate::acp::enhance_on() {
            // The API stays the fallback rather than the alternative: someone
            // who ticked this box and then disconnected their agent should get
            // an enhanced prompt, not an error from a preference.
            call_agent(&draft, &source, mode).or_else(|e| {
                log_err(&format!("agent enhance failed, using the API: {e}"));
                call_api(&draft, &source, mode)
            })
        } else {
            call_api(&draft, &source, mode)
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
