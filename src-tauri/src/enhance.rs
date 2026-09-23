//! Tray "Enhance prompt": hosted API or local agent CLI, then write back.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::Mutex;

/// Show the tray item once a draft reaches this many chars.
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

/// True while an enhance API call is in flight (drives the tray status).
pub fn busy() -> bool {
    BUSY.load(Ordering::Acquire)
}

/// Full draft for the enhance popup - enough to read, not the whole novel.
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

/// What the enhance popup polls - never includes secrets.
pub fn status() -> serde_json::Value {
    serde_json::json!({
        "available": available(),
        "busy": busy(),
        "draft": draft_text(),
        "source": source_name(),
    })
}

/// The tray flash when the rewrite is done but could not be typed into the
/// IDE and waits on the clipboard. The notch matches this string.
pub const PASTE_TO_APPLY: &str = "Paste to apply";

/// Budget for [`crate::context::enhance_context`]; the client may trim further.
const CONTEXT_BUDGET: usize = 30_000;

/// Longest rewrite we will ask for, whatever the draft.
const MAX_TARGET_WORDS: usize = 400;
/// Floor so a three-word draft still gets a usable rewrite.
const MIN_TARGET_WORDS: usize = 40;

/// How long the rewrite should be, sized from the draft.
pub fn target_words(draft: &str) -> usize {
    let words = draft.split_whitespace().count();
    (MIN_TARGET_WORDS + words * 2).clamp(MIN_TARGET_WORDS, MAX_TARGET_WORDS)
}

/// Quick Enhance has no project context, so it stays closer to the draft.
const QUICK_MAX_WORDS: usize = 160;

/// How long a Quick Enhance rewrite should be.
pub fn quick_target_words(draft: &str) -> usize {
    target_words(draft).min(QUICK_MAX_WORDS)
}

/// A draft this short may earn one clarifying question; anything longer never does.
pub const ASK_MAX_WORDS: usize = 8;

/// True when the draft is too thin to rewrite without asking something.
pub fn may_ask(draft: &str) -> bool {
    draft.split_whitespace().count() <= ASK_MAX_WORDS
}

/// The question rule for a draft: one question when it is tiny, none otherwise.
fn question_rule(draft: &str) -> &'static str {
    if may_ask(draft) {
        "- The draft is only a few words. Rewrite it as an instruction anyway, and only if a \
         genuine ambiguity blocks the work may you end with ONE short question on its own \
         final line. Never more than one, and never for detail you can reasonably assume."
    } else {
        "- NEVER ask the developer anything: no clarifying questions, no \"let me know if\", \
         no menu of options, no TODO addressed to a human. This draft has enough to work \
         from - resolve any ambiguity by stating the most reasonable assumption inside the \
         rewritten prompt."
    }
}

/// House voice for both modes.
const CODER_VOICE: &str = "- Write like a senior developer briefing a teammate: direct, \
     imperative and concrete. \"Add retry to login() so a dropped socket does not sign the \
     user out\", never \"it would be nice if\".";

/// Enhance through the connected agent CLI instead of the hosted API.
pub const ENHANCE_ASK_HEAD: &str = "Rewrite the prompt below so a coding agent can act on it:";

/// Team-agent role rewrite. Capture drops any transcript turn that contains this.
pub const ROLE_ASK_HEAD: &str =
    "Rewrite the role description below into the system prompt that agent is given";

/// How a draft gets rewritten.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    /// Rewrite with project context: specific, agent-ready.
    Full,
    /// Quick Enhance: rewrite from the draft alone, no project context.
    Wording,
}

fn call_agent(prompt: &str, source: &str, mode: Mode) -> Result<String, String> {
    if mode == Mode::Wording {
        // no files and no workspace needed - the draft plus the project's own
        // instructions are the whole input
        let ask = quick_ask_with(
            prompt,
            crate::context::instructions_for(source, None).as_deref(),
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

/// Quick Enhance ask: no project files - the draft plus the project's standing
/// instructions, when it has any (conventions to honour, never new work).
fn quick_ask_with(prompt: &str, instructions: Option<&str>) -> String {
    let base = quick_ask_body(prompt);
    let Some(rules) = instructions.map(str::trim).filter(|s| !s.is_empty()) else {
        return base;
    };
    let rules: String = rules.chars().take(INSTRUCTIONS_BUDGET).collect();
    base.replacen(
        "Prompt:\n---",
        &format!(
            "Project instructions (follow their conventions and wording; they add no new \
             work):\n---\n{rules}\n---\n\nPrompt:\n---"
        ),
        1,
    )
}

/// How much of the project's instructions rides along with a Quick Enhance.
const INSTRUCTIONS_BUDGET: usize = 2_000;

/// The Quick Enhance rules and the draft, before any instructions are added.
fn quick_ask_body(prompt: &str) -> String {
    let target = quick_target_words(prompt);
    let questions = question_rule(prompt);
    format!(
        "{ENHANCE_ASK_HEAD} you have no project context, so work from the draft alone.\n\n\
         - This is a rewrite, not a proofread. Fix grammar, spelling and awkward phrasing, \
         then turn the draft into an instruction an agent can act on: state the goal, what \
         it applies to, and the expected result, in that order.\n\
         - Keep the intent and the scope exactly: the same task, no extra work bolted on. Do \
         NOT invent file names, APIs, requirements or acceptance criteria the draft does not \
         imply - you cannot see the codebase.\n\
         - Match the shape of the request. A one-line tweak stays a one-line instruction - no \
         goals, no acceptance criteria, no steps. Only a feature or an investigation earns \
         that structure.\n\
         - Say WHAT to achieve, never HOW to implement it: no step-by-step edit plans and no \
         code.\n\
         {CODER_VOICE}\n\
         - Aim for about {target} words (a soft target - never pad with filler).\n\
         {questions}\n\
         - Output ONLY the rewritten prompt: no preamble, no explanation, no code fences.\n\
         - Write plain text - no Markdown headings, bullets or tables.\n\n\
         Prompt:\n---\n{prompt}\n---"
    )
}

/// Full-mode rewrite ask, shared by the tray and Agent Mode.
fn full_ask(prompt: &str, context: &str) -> String {
    let target = target_words(prompt);
    let questions = question_rule(prompt);
    let rules = format!(
        "{ENHANCE_ASK_HEAD} specific and unambiguous, so it can act without asking \
         follow-up questions.\n\n\
         - Aim for about {target} words (a soft target - never pad with filler, never drop \
         essential detail to hit it).\n\
         - Preserve the original intent and every concrete detail (file names, symbols, \
         constraints, formats). Do NOT invent requirements they did not imply.\n\
         - Keep every @Name mention from the draft, spelled the same way. Those names are \
         the agents that will run the task.\n\
         - The rewrite must ask for exactly what the draft asks - the same task, the same \
         scope. If the draft and the project context seem to pull different ways, the \
         draft wins: context supplies names and conventions, never new direction.\n\
         - Match the shape of the request. A one-line tweak (\"rename this\", \"fix the \
         typo\") becomes a one-line instruction - no goals, no acceptance criteria, no \
         steps. Only a request that is genuinely a feature or an investigation earns \
         that structure. Elaborating a small ask is the most common way to make it \
         worse.\n\
         - Fix grammar, spelling, and awkward phrasing.\n\
         - State the goal, the relevant inputs, the constraints, and the expected output.\n\
         - Say WHAT to achieve, never HOW to implement it: no step-by-step edit plans, no \
         code, no \"change file X like this\". Naming the relevant files, functions and \
         conventions is welcome - deciding the edits is the coding agent's job.\n\
         {CODER_VOICE}\n\
         - Output ONLY the rewritten prompt: no preamble, no explanation, no code fences.\n\
         - Write the prompt as an instruction to the agent, never as a note to the developer.\n\
         {questions}\n\
         - Write plain text - no Markdown headings, bullets or tables."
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

/// Rewrite a team agent's role brief. Must not use the task-rewrite rules.
fn role_ask(name: &str, brief: &str, context: &str) -> String {
    let target = target_words(brief).min(120);
    let rules = format!(
        "{ROLE_ASK_HEAD} before it works. It describes a standing ROLE on a team of coding \
         agents - a \
         persona, NOT a task to do and NOT a request to build anything. Nothing here is \
         being asked of you except the rewrite.\n\n\
         - Write it in the SECOND PERSON, addressed to the agent that will be this role: \
         start with \"You are\" and keep saying \"you\" throughout. Never \"the {name}\", \
         never \"they\", never \"the role\".\n\
         - Open by naming the role and its seniority and expertise, then say what you own, \
         what you care about, and what you leave to the rest of the team.\n\
         - Example of the voice: \"You are the Frontend Developer, a senior engineer with \
         deep React and Tailwind experience. You own the components under src/components \
         and the styling that goes with them. You leave API and database work to the rest \
         of the team.\"\n\
         - Aim for about {target} words. Two or three sentences is usually right.\n\
         - Preserve the author's intent and every concrete detail (paths, frameworks, \
         conventions). Do NOT invent responsibilities they did not imply.\n\
         - Never write a task, a plan, steps, acceptance criteria, or code.\n\
         - Output ONLY the rewritten description: no preamble, no explanation, no code \
         fences, no headings or bullets.\n\
         - NEVER address the developer reading this and NEVER ask a question. If the brief \
         is vague or does not match the project, still return your best rewrite of it - a \
         rewrite is always possible."
    );
    if context.trim().is_empty() {
        format!("{rules}\n\nRole description:\n---\n{brief}\n---")
    } else {
        format!(
            "{rules}\n- The project context below is BACKGROUND ONLY: use it to name real \
             frameworks, directories and conventions this role would touch. It may describe \
             work unrelated to the role - that is expected and is never a reason to stop or \
             to change what the role is.\n\n\
             Project context:\n---\n{context}\n---\n\n\
             Role description:\n---\n{brief}\n---"
        )
    }
}

/// Rewrite one team agent's role brief with project context.
pub fn enhance_role_brief(
    project_id: &str,
    folder: &str,
    name: &str,
    draft: &str,
) -> Result<String, String> {
    let draft = draft.trim();
    if draft.is_empty() {
        return Err("Describe the role first.".into());
    }
    let name = if name.trim().is_empty() {
        "this agent"
    } else {
        name.trim()
    };
    // The hosted endpoint only knows the task-rewrite mode, so the purpose has to
    // ride along inside the prompt for that path.
    let hosted = format!(
        "Rewrite this standing role description for \"{name}\", an agent on a team of \
         coding agents, into the system prompt that agent is given. It is a persona, not a \
         task. Write in the second person, starting with \"You are\" and saying \"you\" \
         throughout: name the role, its seniority and expertise, what you own, and what you \
         leave to the rest of the team. Two or three sentences. Do not turn it into work to \
         do, and do not ask any questions.\n\n{draft}"
    );
    enhance_draft_with(
        project_id,
        folder,
        draft,
        &|ctx| role_ask(name, draft, ctx),
        &hosted,
    )
}

/// Enhance an Agent Mode composer draft.
pub fn enhance_chat_draft(project_id: &str, folder: &str, draft: &str) -> Result<String, String> {
    let draft = draft.trim();
    if draft.is_empty() {
        return Err("Type a task first.".into());
    }
    enhance_draft_with(
        project_id,
        folder,
        draft,
        &|ctx| full_ask(draft, ctx),
        draft,
    )
}

/// Quick Enhance for an Agent Mode draft: no project files, just the draft
/// plus the project's own instructions - the notch's Quick Enhance, in-app.
pub fn enhance_chat_draft_quick(folder: &str, draft: &str) -> Result<String, String> {
    let draft = draft.trim();
    if draft.is_empty() {
        return Err("Type a task first.".into());
    }
    let rules = crate::context::instructions_for("", Some(folder));
    let api = || {
        crate::account::check(crate::account::Op::Wording)?;
        crate::hosted::enhance(
            draft,
            rules.as_deref().unwrap_or_default(),
            quick_target_words(draft),
            "wording",
        )
    };
    let cwd = crate::paths::home_dir().to_string_lossy().into_owned();
    let cli = || crate::acp::prompt(&cwd, &quick_ask_with(draft, rules.as_deref()));
    let out = strip_fences(&crate::acp::oneshot(crate::acp::enhance_on(), &cli, &api)?);
    if out.is_empty() {
        return Err("The rewrite came back empty.".into());
    }
    Ok(out)
}

/// Connected CLI first; hosted API as fallback. `hosted_prompt` is the API mode.
fn enhance_draft_with(
    project_id: &str,
    folder: &str,
    draft: &str,
    ask: &dyn Fn(&str) -> String,
    hosted_prompt: &str,
) -> Result<String, String> {
    // Digest across every folder of the project plus the indexed files that
    // match the draft - the same context the tray Enhance gets.
    let context = crate::context::request_context(project_id, draft, CONTEXT_BUDGET);
    // Only the hosted path is metered.
    let api = || {
        crate::account::check(crate::account::Op::Enhance)?;
        crate::hosted::enhance(hosted_prompt, &context, target_words(draft), "full")
    };
    let cwd = if std::path::Path::new(folder).is_dir() {
        folder.to_string()
    } else {
        crate::paths::home_dir().to_string_lossy().into_owned()
    };
    let cli = || crate::acp::prompt(&cwd, &ask(&context));
    let out = crate::acp::oneshot(crate::acp::enhance_on(), &cli, &api)?;
    let out = strip_fences(&out);
    if out.is_empty() {
        return Err("The rewrite came back empty.".into());
    }
    Ok(out)
}

/// Drop a wrapping code fence if the model added one.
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
fn call_api(prompt: &str, source: &str, mode: Mode) -> Result<String, String> {
    // Check free-plan allowance before the request.
    crate::account::check(match mode {
        Mode::Wording => crate::account::Op::Wording,
        Mode::Full => crate::account::Op::Enhance,
    })?;
    if mode == Mode::Wording {
        // No files: the hosted side applies the Quick Enhance rules from `mode`;
        // the project's own instructions still ride along.
        let rules = crate::context::instructions_for(source, None).unwrap_or_default();
        return crate::hosted::enhance(prompt, &rules, quick_target_words(prompt), "wording");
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
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sent prompt disarms its draft; a different prompt leaves it armed.
    #[test]
    fn a_sent_draft_is_recognised() {
        assert!(is_sent_draft("fix the login bug", "fix the login bug"));
        assert!(is_sent_draft("fix the  login\nbug", "fix the login bug"));
        assert!(is_sent_draft(
            "fix the login bug",
            "<ctx>…</ctx> fix the login bug please"
        ));
        assert!(!is_sent_draft("fix the login bug", "add a logout button"));
    }

    /// Every Enhance ask, as sent, is dropped by the capture.
    #[test]
    fn enhance_asks_are_not_captured() {
        for ask in [
            quick_ask_with("fix login", None),
            quick_ask_with("fix login", Some("Use tabs.")),
            full_ask("fix login", "# Saved context"),
            role_ask("QA", "You test the API.", ""),
        ] {
            let line = serde_json::json!({ "type": "user", "message": { "content": ask } });
            assert!(
                crate::capture::parse::extract_prompt("claude", &line).is_none(),
                "kept: {}",
                ask.lines().next().unwrap_or("")
            );
        }
    }

    /// Rewrite length follows the draft.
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

    /// Only a tiny draft may earn a question; a real one never does.
    #[test]
    fn questions_stop_once_the_draft_has_words() {
        assert!(may_ask("fix login"));
        assert!(may_ask(&"word ".repeat(ASK_MAX_WORDS)));
        assert!(!may_ask(&"word ".repeat(ASK_MAX_WORDS + 1)));
        assert!(question_rule("fix login").contains("ONE short question"));
        let long = "word ".repeat(40);
        assert!(question_rule(&long).contains("NEVER ask"));
        // both asks carry the rule that matches the draft
        assert!(quick_ask_with(&long, None).contains("NEVER ask"));
        assert!(full_ask(&long, "").contains("NEVER ask"));
        assert!(quick_ask_with("fix login", None).contains("ONE short question"));
        // instructions ride along ahead of the draft, and only when there are any
        let with = quick_ask_with("fix login", Some("Use British spelling."));
        assert!(with.contains("Project instructions"));
        assert!(with.find("British").unwrap() < with.find("Prompt:\n---").unwrap());
        assert!(!quick_ask_with("fix login", Some("  ")).contains("Project instructions"));
    }

    /// Quick Enhance rewrites rather than mirrors the draft, but stays bounded.
    #[test]
    fn quick_target_is_a_bounded_rewrite() {
        assert_eq!(quick_target_words("fix login"), MIN_TARGET_WORDS + 4);
        assert_eq!(quick_target_words(&"word ".repeat(5_000)), QUICK_MAX_WORDS);
        assert!(quick_target_words(&"word ".repeat(300)) <= target_words(&"word ".repeat(300)));
    }

    /// Wrapping fences come off; inner text stays.
    #[test]
    fn fences_come_off_and_nothing_else_does() {
        assert_eq!(strip_fences("Fix the login bug"), "Fix the login bug");
        assert_eq!(
            strip_fences("```\nFix the login bug\n```"),
            "Fix the login bug"
        );
        assert_eq!(
            strip_fences("```text\nAdd retry to `login()`\n```"),
            "Add retry to `login()`"
        );
        // an inline backtick run is not a wrapper
        assert_eq!(strip_fences("use ```code``` here"), "use ```code``` here");
        assert_eq!(strip_fences("   "), "");
    }

    /// Live agent enhance. Ignored: needs a connected CLI.
    #[test]
    #[ignore]
    fn real_agent_enhances_a_draft() {
        let out = call_agent("fix the login thing its broken", "", Mode::Full).expect("agent");
        println!("enhanced: {out}");
        assert!(!out.is_empty());
        assert!(!out.starts_with("```"), "fences reached the caller: {out}");
    }
}

/// Stop the running Enhance: the draft is left as typed.
pub fn cancel(handle: &tauri::AppHandle) {
    if !BUSY.swap(false, Ordering::AcqRel) {
        return;
    }
    RUN.fetch_add(1, Ordering::SeqCst);
    // The stop signal is shared with Agent Mode: kill the CLI call only when no
    // run would go down with it. Otherwise it finishes and is ignored. The
    // hosted request cannot be interrupted either way.
    if !crate::agents::running() {
        crate::acp::abort_now();
    }
    crate::paths::log_line("enhance: stopped");
    crate::tray::flash(handle, "Enhance stopped");
}

/// Enhance the sticky draft and write it back (background thread).
pub fn run(handle: tauri::AppHandle, mode: Mode) {
    if !crate::store::engine_on("ax") {
        crate::tray::flash(&handle, "Enhance off");
        return;
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    // A Stop pressed earlier must not cancel this one before it starts.
    if !crate::agents::running() {
        crate::acp::clear_abort();
    }
    crate::tray::set_status(&handle, "Enhancing…");
    std::thread::spawn(move || {
        let pid = ENHANCE_PID.load(Ordering::Relaxed);
        let draft = DRAFT.lock().ok().map(|d| d.clone()).unwrap_or_default();
        let source = SOURCE.lock().ok().map(|s| s.clone()).unwrap_or_default();
        let result = if pid == 0 || draft.len() < MIN_CHARS {
            Err("The draft is no longer available.".to_string())
        } else {
            // Every activated provider in turn - connected CLIs and the hosted
            // route - continuing past the ones that are out of quota.
            crate::acp::oneshot(
                crate::acp::enhance_on(),
                &|| call_agent(&draft, &source, mode),
                &|| call_api(&draft, &source, mode),
            )
        };
        if RUN.load(Ordering::SeqCst) != run {
            return; // stopped - `cancel` already cleared BUSY and the tray
        }

        match result {
            Ok(enhanced) => {
                let written = crate::platform::apply_enhanced(pid, &enhanced, &source);
                if disarm() {
                    crate::tray::refresh(&handle);
                }
                if written {
                    crate::tray::flash(&handle, "Enhanced");
                } else {
                    crate::paths::log_line(&format!(
                        "enhance: {source} (pid {pid}) did not come forward; text left on the clipboard"
                    ));
                    crate::tray::flash(&handle, PASTE_TO_APPLY);
                }
            }
            Err(e) => {
                crate::paths::log_line(&format!("enhance error: {e}"));
                crate::tray::flash(&handle, "Enhance failed");
            }
        }
        BUSY.store(false, Ordering::Release);
    });
}
