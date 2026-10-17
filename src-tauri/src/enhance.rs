//! Enhance a prompt typed in another app: hosted API or local agent CLI, then write it back.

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

/// The rewrite replaces the draft in the developer's input box, so it must
/// read as their own message - never as a note about them.
const USER_VOICE: &str = "- Write it as the developer's own message to the agent: the text \
     they would have typed, only clearer. Use the imperative (\"Fix the login redirect\") or \
     the first person where they speak of themselves (\"I want…\", \"my branch\"). Never \
     describe them or the request from outside (\"The user wants…\", \"You want to…\", \"The \
     developer is asking…\", \"This prompt…\"), and never open by giving the agent a role \
     (\"You are a…\", \"Your task is…\").\n\
     - Never ask the developer anything and never add a question of your own: no \"let me \
     know if\", no menu of options. Resolve an ambiguity with the most reasonable reading, \
     or leave it as vague as the draft left it.";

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

impl Mode {
    /// The allowance this mode draws on.
    fn op(self) -> crate::account::Op {
        match self {
            Mode::Full => crate::account::Op::Enhance,
            Mode::Wording => crate::account::Op::Wording,
        }
    }
}

/// Enhance on the connected agent; counted against the day's allowance once it answers.
fn call_agent(prompt: &str, source: &str, mode: Mode) -> Result<String, String> {
    let out = if mode == Mode::Wording {
        // no files and no workspace needed - the draft is the whole input
        let cwd = crate::paths::home_dir().to_string_lossy().into_owned();
        strip_fences(&crate::acp::prompt(&cwd, &quick_ask(prompt))?)
    } else {
        let found = crate::context::enhance_context(source, prompt, CONTEXT_BUDGET);
        let (folder, context) = found.unwrap_or_default();
        let cwd = if std::path::Path::new(&folder).is_dir() {
            folder
        } else {
            crate::paths::home_dir().to_string_lossy().into_owned()
        };
        strip_fences(&crate::acp::prompt(&cwd, &full_ask(prompt, &context))?)
    };
    if out.is_empty() {
        return Err("The agent returned an empty result.".into());
    }
    crate::account::record(mode.op());
    Ok(out)
}

/// Quick Enhance ask: the draft alone - no project files, no instructions.
/// A clean-up of the wording, about as long as what was typed.
fn quick_ask(prompt: &str) -> String {
    let target = quick_target_words(prompt);
    format!(
        "{ENHANCE_ASK_HEAD} same message, just clearer. You have no project context - work \
         from the draft alone.\n\n\
         - Fix grammar, spelling and punctuation, and say the same idea in simple, clear \
         words.\n\
         - Keep exactly what the draft asks: the same intent, the same scope, the same \
         details. Keep every file name, symbol, @Name mention and quoted text exactly as \
         typed.\n\
         - Add nothing: no goals, steps, requirements, acceptance criteria, file names or \
         explanations the draft does not already have.\n\
         - Stay close to the draft's length - about {target} words, never much longer than \
         what was typed. A one-line draft stays one line.\n\
         {USER_VOICE}\n\
         - Output ONLY the rewritten text: no preamble, no explanation, no quotes, no code \
         fences, no Markdown.\n\n\
         Prompt:\n---\n{prompt}\n---"
    )
}

/// Smart Enhance ask, shared by the notch and Agent Mode.
fn full_ask(prompt: &str, context: &str) -> String {
    let target = target_words(prompt);
    let rules = format!(
        "{ENHANCE_ASK_HEAD} the same request, made specific enough that the agent can act \
         without follow-up questions.\n\n\
         - Keep exactly what the draft asks - the same task, the same scope. Preserve every \
         concrete detail (file names, symbols, constraints, formats) and do NOT invent \
         requirements it does not imply.\n\
         - Keep every @Name mention from the draft, spelled the same way. Those names are \
         the agents that will run the task.\n\
         - Fix grammar, spelling and awkward phrasing, and say it simply.\n\
         - Match the shape of the request. A one-line tweak (\"rename this\", \"fix the \
         typo\") stays a one-line instruction - no goals, no acceptance criteria, no steps. \
         Only a request that is genuinely a feature or an investigation earns more. \
         Elaborating a small ask is the most common way to make it worse.\n\
         - Say WHAT to achieve, never HOW to implement it: no step-by-step edit plans, no \
         code, no \"change file X like this\". Deciding the edits is the agent's job.\n\
         - Stay close to the draft's length - about {target} words. Never pad.\n\
         {USER_VOICE}\n\
         - Output ONLY the rewritten text: no preamble, no explanation, no code fences.\n\
         - Write plain text - no Markdown headings, bullets or tables."
    );
    if context.trim().is_empty() {
        format!("{rules}\n\nPrompt:\n---\n{prompt}\n---")
    } else {
        format!(
            "{rules}\n- The project context below is a pool to draw from, not something to \
             summarise. Take only what this request needs - usually the one to three files, \
             functions or conventions it actually touches - and use them to replace vague \
             references (\"the login thing\" becomes \"the login redirect in \
             src/auth/login.ts\"). Leave everything else out, however true or interesting. If \
             the draft and the context pull different ways, the draft wins: the context \
             supplies names, never new direction.\n\n\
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

/// Quick Enhance for an Agent Mode draft: the draft alone, no project files -
/// the notch's Quick Enhance, in-app. The project only says where it was made.
pub fn enhance_chat_draft_quick(
    project_id: &str,
    folder: &str,
    draft: &str,
) -> Result<String, String> {
    let draft = draft.trim();
    if draft.is_empty() {
        return Err("Type a task first.".into());
    }
    crate::account::check(crate::account::Op::Wording)?;
    let api = || {
        let place = crate::hosted::place(Some(project_id), folder);
        crate::hosted::enhance(draft, "", quick_target_words(draft), "wording", &place)
    };
    let cwd = crate::paths::home_dir().to_string_lossy().into_owned();
    let cli = || {
        crate::acp::prompt(&cwd, &quick_ask(draft))
            .inspect(|_| crate::account::record(crate::account::Op::Wording))
    };
    let out = strip_fences(&crate::acp::oneshot(crate::acp::enhance_on(), &cli, &api)?);
    if out.is_empty() {
        return Err("The rewrite came back empty.".into());
    }
    Ok(out)
}

/// Connected CLI first; hosted API as fallback. `hosted_prompt` is the API mode.
/// Either way it is one Smart Enhance against the day's allowance.
fn enhance_draft_with(
    project_id: &str,
    folder: &str,
    draft: &str,
    ask: &dyn Fn(&str) -> String,
    hosted_prompt: &str,
) -> Result<String, String> {
    crate::account::check(crate::account::Op::Enhance)?;
    // Digest across every folder of the project plus the indexed files that
    // match the draft - the same context the notch Enhance gets.
    let context = crate::context::request_context(project_id, draft, CONTEXT_BUDGET);
    let api = || {
        let place = crate::hosted::place(Some(project_id), folder);
        crate::hosted::enhance(hosted_prompt, &context, target_words(draft), "full", &place)
    };
    let cwd = if std::path::Path::new(folder).is_dir() {
        folder.to_string()
    } else {
        crate::paths::home_dir().to_string_lossy().into_owned()
    };
    let cli = || {
        crate::acp::prompt(&cwd, &ask(&context))
            .inspect(|_| crate::account::record(crate::account::Op::Enhance))
    };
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
            quick_ask("fix login"),
            full_ask("fix login", ""),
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

    /// Rewrite length stays near the draft's own; Smart gets a little room.
    #[test]
    fn target_length_follows_the_draft() {
        assert_eq!(target_words(""), SMART_EXTRA_WORDS);
        assert_eq!(target_words("fix login"), 2 + 1 + SMART_EXTRA_WORDS);
        let brief = "word ".repeat(120);
        assert_eq!(target_words(&brief), 180 + SMART_EXTRA_WORDS);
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

    /// Quick Enhance is a clean-up: about the draft's length, never past Smart.
    #[test]
    fn quick_target_stays_near_the_draft() {
        assert_eq!(quick_target_words("fix login"), 2 + QUICK_EXTRA_WORDS);
        assert_eq!(
            quick_target_words(&"word ".repeat(50)),
            60 + QUICK_EXTRA_WORDS
        );
        assert_eq!(quick_target_words(&"word ".repeat(5_000)), MAX_TARGET_WORDS);
        for n in [0, 1, 10, 50, 200, 800] {
            let draft = "word ".repeat(n);
            assert!(
                quick_target_words(&draft) <= target_words(&draft),
                "{n} words"
            );
        }
    }

    /// Both asks speak as the developer and never ask them anything; Quick
    /// carries nothing but the draft.
    #[test]
    fn asks_write_in_the_developers_voice() {
        let long = "word ".repeat(40);
        for ask in [
            quick_ask("fix login"),
            quick_ask(&long),
            full_ask("fix login", ""),
            full_ask(&long, "# Saved context"),
        ] {
            assert!(ask.contains("developer's own message"), "{ask}");
            assert!(ask.contains("Never ask the developer anything"), "{ask}");
        }
        let quick = quick_ask("fix login");
        assert!(
            !quick.contains("Project"),
            "Quick Enhance carries no context"
        );
        assert!(quick.ends_with("Prompt:\n---\nfix login\n---"));
        // Smart picks from the context rather than summarising it
        assert!(
            full_ask("fix login", "# Saved context").contains("Take only what this request needs")
        );
        assert!(!full_ask("fix login", "").contains("Project context"));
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
pub fn cancel() {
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
    // A Stop pressed earlier must not cancel this one before it starts.
    if !crate::agents::running() {
        crate::acp::clear_abort();
    }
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
            // One allowance for every provider: refused here once it is spent.
            // Then every activated provider in turn - connected CLIs and the
            // hosted route - continuing past the ones that are out of quota.
            crate::account::check(mode.op()).and_then(|()| {
                crate::acp::oneshot(
                    crate::acp::enhance_on(),
                    &|| call_agent(&draft, &source, mode),
                    &|| call_api(&draft, &source, mode),
                )
            })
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
