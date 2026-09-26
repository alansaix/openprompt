//! Agent Mode pipeline leftovers (session.rs is the runner).
//! Kept for roster/cancel/viking helpers the session still calls.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::Emitter;

use crate::store::now_ms;

/// Event the UI listens on; every state transition emits the whole task.
const EVENT: &str = "agent-pipeline";

/// Opening words of the planning ask.
pub const PLAN_ASK_HEAD: &str = "You are the planning agent in a multi-agent pipeline";

/// Marker inside every sub-task ask (capture matches this phrase).
pub const SUBTASK_ASK_MARK: &str = "one agent in a collaborative multi-agent pipeline";
/// Marker inside every chat-mode ask (capture matches this phrase).
pub const CHAT_ASK_MARK: &str = "the assistant in OpenPrompt's Agent Mode for the repository at";
/// Opening line of the team coordinator's ask - the capture drops it as OpenPrompt's own.
pub const COORDINATOR_ASK_HEAD: &str =
    "You coordinate a team of AI coding agents working in this repository on one goal.";

/// The three stages of a run, in order. Plan reads the repo and writes the
/// plan, Build implements it, Test verifies. Plan and Build run together unless
/// the user switches one off; Test is off until turned on. The combination sets
/// the *mode* the agents are briefed in - Build when anything is written, Test
/// when only verifying, Plan when only reading.
pub const STAGES: &[&str] = &["plan", "build", "test"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stages {
    plan: bool,
    build: bool,
    test: bool,
}

impl Stages {
    const DEFAULT: Stages = Stages {
        plan: true,
        build: true,
        test: false,
    };

    fn from_list<S: AsRef<str>>(list: &[S]) -> Stages {
        let has = |k: &str| {
            list.iter()
                .any(|s| s.as_ref().trim().eq_ignore_ascii_case(k))
        };
        Stages {
            plan: has("plan"),
            build: has("build"),
            test: has("test"),
        }
    }

    fn none(self) -> bool {
        !(self.plan || self.build || self.test)
    }

    fn list(self) -> Vec<&'static str> {
        STAGES
            .iter()
            .copied()
            .filter(|s| match *s {
                "plan" => self.plan,
                "build" => self.build,
                _ => self.test,
            })
            .collect()
    }

    /// The brief the agents work under. Writing anything is Build; verifying
    /// without building is Test; reading alone is Plan.
    fn mode(self) -> &'static str {
        if self.build {
            "build"
        } else if self.test {
            "test"
        } else {
            "plan"
        }
    }
}

/// The stages a run works through: the composer's pick, else the default in
/// settings, else Plan and Build. An empty pick is not a run, so it means the
/// default.
fn stages_in(settings: &Value, requested: Option<&[String]>) -> Stages {
    let picked = requested
        .filter(|l| !l.is_empty())
        .map(Stages::from_list)
        .or_else(|| {
            settings["stages"]
                .as_array()
                .map(|l| Stages::from_list(&l.iter().filter_map(Value::as_str).collect::<Vec<_>>()))
        })
        // settings written before there were stages named one mode
        .or_else(|| {
            settings["workMode"].as_str().map(|m| match m {
                "plan" => Stages {
                    plan: true,
                    build: false,
                    test: false,
                },
                "test" => Stages {
                    plan: true,
                    build: false,
                    test: true,
                },
                _ => Stages::DEFAULT,
            })
        })
        .unwrap_or(Stages::DEFAULT);
    if picked.none() {
        Stages::DEFAULT
    } else {
        picked
    }
}

/// What every agent in the run is told the mode means. This is the text that
/// makes the mode visible in what the agent does and writes back.
fn mode_brief(mode: &str) -> &'static str {
    match mode {
        "plan" => {
            "MODE: PLAN (read-only). Do not create, edit or delete any file, and run only \
             read-only commands (git status/log, ls, tests). Investigate the repository, then \
             reply with a plan: a one-paragraph summary, then numbered steps naming the exact \
             files and functions to change and what changes in each, then the risks and how to \
             verify. The user will run this plan in Build mode next."
        }
        "test" => {
            "MODE: TEST (verify, do not build features). Run the existing tests and build, \
             write tests the goal still lacks, and report every failure with the actual output \
             and the likely cause. Change a test only when the test is what is wrong; do not \
             implement features or refactor. Reply with a verdict first (PASS / FAIL and why), \
             then what you ran, then what you added."
        }
        _ => {
            "MODE: BUILD. Implement the work end to end: edit the real files, then verify with \
             the tests or build before reporting. If an earlier turn of this chat produced a \
             plan, follow it. Reply with what changed (files and behaviour) and how it was \
             verified, in a few short lines."
        }
    }
}

/// Most rounds a team works before the run stops with what it has.
const DEFAULT_TEAM_ROUNDS: u64 = 4;

/// Rounds a team may take to reach the goal (Settings → Agents → Team rounds).
fn team_rounds() -> usize {
    agent_mode()["teamRounds"]
        .as_u64()
        .unwrap_or(DEFAULT_TEAM_ROUNDS)
        .clamp(1, 8) as usize
}

/// Sub-task kind → agents in preference order. Hosted `openprompt` is last (failover).
const ROUTES: &[(&str, &[&str])] = &[
    (
        "plan",
        &[
            "claude",
            "antigravity",
            "codex",
            "copilot",
            "cursor",
            "openprompt",
        ],
    ),
    (
        "reasoning",
        &[
            "claude",
            "antigravity",
            "codex",
            "copilot",
            "cursor",
            "openprompt",
        ],
    ),
    (
        "review",
        &[
            "claude",
            "antigravity",
            "codex",
            "copilot",
            "cursor",
            "openprompt",
        ],
    ),
    (
        "code",
        &[
            "cursor",
            "antigravity",
            "codex",
            "copilot",
            "claude",
            "openprompt",
        ],
    ),
    (
        "test",
        &[
            "antigravity",
            "cursor",
            "codex",
            "copilot",
            "claude",
            "openprompt",
        ],
    ),
    (
        "docs",
        &[
            "antigravity",
            "claude",
            "copilot",
            "codex",
            "cursor",
            "openprompt",
        ],
    ),
    (
        "research",
        &[
            "antigravity",
            "codex",
            "claude",
            "copilot",
            "cursor",
            "openprompt",
        ],
    ),
];

fn route(kind: &str) -> &'static [&'static str] {
    ROUTES
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, r)| *r)
        .unwrap_or(&[
            "claude",
            "codex",
            "copilot",
            "cursor",
            "antigravity",
            "openprompt",
        ])
}

/// Pick Build/Test from the ask. An explicit pick still wins via [`preferred_from`].
fn kind_of(text: &str) -> &'static str {
    let t = text.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if has(&[
        "unit test",
        "write tests",
        "e2e",
        "test coverage",
        "qa ",
        "you test",
        "verify the",
    ]) {
        "test"
    } else if has(&["readme", "documentation", "changelog", "you write docs"]) {
        "docs"
    } else if has(&["code review", "review the", "you review", "audit"]) {
        "review"
    } else if has(&["research", "investigate", "compare options"]) {
        "research"
    } else if has(&["architect", "design the system", "plan how"]) {
        "reasoning"
    } else {
        "code"
    }
}

/// Verbs that ask for work on the repository. A message with one of these is a
/// task, however short.
const TASK_VERBS: &[&str] = &[
    "add",
    "build",
    "change",
    "check in",
    "clean up",
    "commit",
    "configure",
    "convert",
    "create",
    "debug",
    "delete",
    "deploy",
    "disable",
    "enable",
    "extract",
    "fix",
    "generate",
    "implement",
    "improve",
    "install",
    "integrate",
    "make",
    "migrate",
    "move",
    "optimi",
    "port",
    "push",
    "refactor",
    "remove",
    "rename",
    "replace",
    "rewrite",
    "run",
    "set up",
    "setup",
    "split",
    "test",
    "update",
    "upgrade",
    "verify",
    "wire",
    "write",
];

/// Openers of small talk and acknowledgements.
const CHAT_OPENERS: &[&str] = &[
    "hi",
    "hello",
    "hey",
    "heya",
    "hiya",
    "yo",
    "sup",
    "good morning",
    "good afternoon",
    "good evening",
    "good night",
    "morning",
    "evening",
    "thanks",
    "thank you",
    "thx",
    "ty",
    "cheers",
    "ok",
    "okay",
    "k",
    "kk",
    "cool",
    "nice",
    "great",
    "awesome",
    "perfect",
    "sweet",
    "lol",
    "haha",
    "hmm",
    "hm",
    "wow",
    "oh",
    "ah",
    "yes",
    "yep",
    "yeah",
    "yup",
    "no",
    "nope",
    "nah",
    "sure",
    "fine",
    "got it",
    "sounds good",
    "makes sense",
    "understood",
    "bye",
    "goodbye",
    "see you",
    "later",
    "hey there",
    "hi there",
    "hello there",
    "good job",
    "well done",
    "love it",
    "looks good",
    "lgtm",
    "np",
    "no problem",
    "you're welcome",
    "welcome",
    "please",
    "ping",
];

/// Approvals and nudges that mean "do the work": a task, never small talk.
const PROCEED: &[&str] = &[
    "go ahead",
    "go for it",
    "do it",
    "do that",
    "proceed",
    "continue",
    "carry on",
    "keep going",
    "next",
    "ship it",
    "let's go",
    "lets go",
    "start",
    "begin",
    "resume",
    "try again",
    "retry",
    "build it",
    "run it",
];

/// Openers of a question about the code that wants an answer, not a change.
const CHAT_VERBS: &[&str] = &[
    "explain",
    "describe",
    "summarize",
    "summarise",
    "tell me",
    "show me",
    "walk me through",
    "list",
    "give me an overview",
    "overview of",
    "compare",
    "what about",
    "any idea",
    "do you know",
    "remind me",
];

/// Questions about the assistant itself, not the code.
const META_ASKS: &[&str] = &[
    "who are you",
    "what are you",
    "what can you do",
    "what do you do",
    "how are you",
    "how's it going",
    "hows it going",
    "are you there",
    "can you hear me",
    "are you working",
    "you there",
    "what is this",
    "what's this",
    "whats this",
    "how does this work",
    "how do i use",
    "how to use this",
    "what model are you",
    "which model",
    "what agents",
    "which agents",
    "what's up",
    "whats up",
    "how do you work",
    "help",
];

/// Whether a message is conversation rather than a task: a greeting, an
/// acknowledgement, a question about the assistant, or a short question about
/// the project. Chat is answered in one reply that may read the repo; a task is
/// planned, built and verified. When in doubt the message is a task - nothing
/// asked for must go unbuilt - except that a plain greeting is never one.
pub fn is_chat(text: &str) -> bool {
    let raw = text.trim();
    if raw.is_empty() {
        return false;
    }
    let t = raw.to_ascii_lowercase();
    // Code, paths and mentions are the shape of work, not talk.
    if t.contains('`')
        || t.contains('@')
        || t.contains("```")
        || t.contains("src/")
        || t.contains("./")
        || t.contains("::")
        || t.contains("->")
        || t.contains("=>")
        || t.contains("()")
        || t.contains('{')
        || t.contains(".rs")
        || t.contains(".ts")
        || t.contains(".tsx")
        || t.contains(".js")
        || t.contains(".py")
        || t.contains(".go")
        || t.contains(".md")
        || t.contains(".json")
        || t.contains(".css")
        || t.contains(".html")
        || t.contains(".yml")
        || t.contains(".yaml")
        || t.contains(".toml")
    {
        return false;
    }
    let words: Vec<&str> = t
        .split(|c: char| c.is_whitespace())
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\''))
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return true; // punctuation only
    }
    let joined = words.join(" ");
    let phrase_in = |s: &str, p: &str| {
        s == p
            || s.starts_with(&format!("{p} "))
            || s.contains(&format!(" {p} "))
            || s.ends_with(&format!(" {p}"))
    };
    // "go ahead", "continue", "next" - the work is the point, however short.
    if PROCEED.iter().any(|p| phrase_in(&joined, p)) {
        return false;
    }
    let has_task_verb = |ws: &[&str]| {
        let s = ws.join(" ");
        TASK_VERBS
            .iter()
            .any(|v| phrase_in(&s, v) || (v.ends_with("optimi") && s.contains(v)))
    };
    // A greeting, then anything: "hi", "hey there", "thanks a lot!". A greeting
    // that goes on to ask for work is a task ("hi, add a button").
    let opener_len = CHAT_OPENERS
        .iter()
        .filter(|o| joined == **o || joined.starts_with(&format!("{o} ")))
        .map(|o| o.split_whitespace().count())
        .max();
    if let Some(n) = opener_len {
        let rest = &words[n..];
        if rest.len() <= 6 && !has_task_verb(rest) {
            return true;
        }
    }
    let verb = has_task_verb(&words);
    if !verb && words.len() <= 14 && META_ASKS.iter().any(|m| joined.contains(m)) {
        return true;
    }
    // "explain how routing works" - an answer is wanted, not a change.
    if !verb && words.len() <= 40 && CHAT_VERBS.iter().any(|v| joined.starts_with(v)) {
        return true;
    }
    if words.len() > 14 {
        return false;
    }
    let question = raw.ends_with('?')
        || words[0] == "what"
        || words[0] == "why"
        || words[0] == "how"
        || words[0] == "where"
        || words[0] == "when"
        || words[0] == "which"
        || words[0] == "who"
        || words[0] == "is"
        || words[0] == "are"
        || words[0] == "does"
        || words[0] == "do"
        || words[0] == "can"
        || words[0] == "could"
        || words[0] == "should";
    // "can you add a login page?" is a request; "how does auth work?" is a question.
    let asks_for_work = verb
        && (joined.starts_with("can you")
            || joined.starts_with("could you")
            || joined.starts_with("please")
            || joined.starts_with("would you")
            || joined.starts_with("will you")
            || joined.starts_with("i want")
            || joined.starts_with("i need")
            || joined.starts_with("let's")
            || joined.starts_with("lets")
            || !question);
    if asks_for_work {
        return false;
    }
    if question {
        return true;
    }
    // Two or three words with no verb of work: "nice work", "all good", "one sec".
    words.len() <= 3
}

/// Asks for a plan and nothing changed.
const PLAN_ONLY: &[&str] = &[
    "plan ",
    "plan:",
    "outline ",
    "propose ",
    "draft a plan",
    "make a plan",
    "write a plan",
    "write up a plan",
    "how should we",
    "how should i",
    "how would you",
    "how would we",
    "what's the best way",
    "what is the best way",
    "what would it take",
    "think through",
    "sketch ",
    "design ",
    "just plan",
    "only plan",
    "plan only",
    "don't change",
    "do not change",
    "don't edit",
    "do not edit",
    "don't write",
    "do not write",
    "without changing",
    "without editing",
    "without writing",
    "no code changes",
    "no changes yet",
    "before coding",
    "before you code",
    "before writing",
    "before you write",
    "before implementing",
];

/// Asks to check what is there, not to build anything new.
const TEST_ONLY: &[&str] = &[
    "test ",
    "tests ",
    "run the test",
    "run tests",
    "run all tests",
    "run the suite",
    "verify ",
    "check that",
    "check if",
    "check whether",
    "make sure ",
    "confirm ",
    "validate ",
    "does it work",
    "does this work",
    "is it working",
    "is this working",
    "smoke test",
    "regression",
    "cargo test",
    "npm test",
    "pnpm test",
    "yarn test",
    "pytest",
    "go test",
];

/// The goal wants what it builds verified too.
const WANTS_TESTS: &[&str] = &[
    " test",
    " spec ",
    " specs ",
    " verify",
    " verified",
    " passing",
    " passes",
    " coverage",
    " ci ",
    " regression",
    "make sure it works",
    "make sure this works",
    "make sure everything works",
    "and check",
];

/// One-step edits that need no plan: the verb says everything.
const QUICK_VERBS: &[&str] = &[
    "fix",
    "rename",
    "remove",
    "delete",
    "bump",
    "tweak",
    "typo",
    "correct",
    "comment",
    "uncomment",
    "format",
    "reformat",
    "sort",
    "swap",
    "revert",
    "undo",
    "toggle",
];

/// Which stages a task runs through, read from the message. The composer no
/// longer asks: a request for a plan is planned and left there, a request to
/// check is tested and nothing built, a one-line edit is built without a
/// planning step, everything else is planned and built - and verified too when
/// it talks about tests or is large enough that nobody would ship it unchecked.
pub fn infer_stages(goal: &str) -> Vec<&'static str> {
    let t = format!(" {} ", goal.trim().to_ascii_lowercase());
    let words: Vec<&str> = t.split_whitespace().collect();
    let first = words.first().copied().unwrap_or("");
    let first = first.trim_matches(|c: char| !c.is_alphanumeric());
    // "go ahead", "do it": the plan is already on screen - build it.
    let bare: String = t
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let bare = format!(" {bare} ");
    if words.len() <= 4 && PROCEED.iter().any(|p| bare.contains(&format!(" {p} "))) {
        return vec!["build"];
    }
    let plan_ask = PLAN_ONLY.iter().any(|p| {
        // openers only lead; "don't change" style guards may sit anywhere
        if p.ends_with(' ') || p.ends_with(':') {
            t.starts_with(&format!(" {p}"))
        } else {
            t.contains(p)
        }
    });
    // "plan and build the login page" wants both; "design the schema" a plan.
    let builds_too = t.contains(" implement")
        || t.contains(" and build")
        || t.contains(" then build")
        || t.contains(" build it")
        || t.contains(" then ")
        || t.contains(" and fix")
        || t.contains(" and add")
        || t.contains(" and write");
    if plan_ask && !builds_too {
        return vec!["plan"];
    }
    let mentions_tests = WANTS_TESTS.iter().any(|w| t.contains(w));
    let quick = QUICK_VERBS.contains(&first);
    let test_ask = TEST_ONLY.iter().any(|p| {
        if p.ends_with(' ') {
            t.starts_with(&format!(" {p}"))
        } else {
            t.contains(p)
        }
    });
    // "fix the failing tests" builds; "run the failing tests" only checks.
    if test_ask && !quick && !builds_too && !t.contains(" fix") && !t.contains(" write ") {
        return vec!["test"];
    }
    // "fix typo in README", "rename foo to bar": one step, no plan needed.
    let one_thing =
        !t.contains(" and ") && !t.contains(',') && !t.contains(';') && !t.contains(" then ");
    if quick && words.len() <= 10 && one_thing {
        return if mentions_tests {
            vec!["build", "test"]
        } else {
            vec!["build"]
        };
    }
    if mentions_tests || words.len() >= 30 {
        vec!["plan", "build", "test"]
    } else {
        vec!["plan", "build"]
    }
}

/// Kind for one named team member: the role name first, then the brief + goal.
fn member_kind(name: &str, role: &str, goal: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.contains("qa") || n.contains("test") {
        return "test";
    }
    if n.contains("review") {
        return "review";
    }
    if n.contains("doc") {
        return "docs";
    }
    if n.contains("research") {
        return "research";
    }
    kind_of(&format!("{role}\n{goal}"))
}

/// Pipeline settings for the run in flight. They are read per sub-task, so
/// without this a model picked on the Agent page mid-run moved the sub-tasks
/// still to come onto it - metered ones included. A change now steers the next
/// run instead.
// ponytail: the hosted agent's own per-stage model lives on the account, not
// here, so switching that mid-run still lands on this one. Snapshot it too if
// that bites.
static MODE: Mutex<Option<Value>> = Mutex::new(None);

/// Freeze (`Some`) or release (`None`) the settings a run routes by.
fn hold_mode(mode: Option<Value>) {
    *MODE.lock().unwrap_or_else(|e| e.into_inner()) = mode;
}

fn agent_mode() -> Value {
    if let Some(held) = MODE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return held;
    }
    crate::store::read_store()["settings"]["agentMode"].clone()
}

/// Quota failover along the route. Missing key = on, matching today's pipeline.
fn failover_on() -> bool {
    agent_mode()["failover"].as_bool().unwrap_or(true)
}

/// Test sub-tasks. Missing key = on.
fn test_on() -> bool {
    agent_mode()["test"].as_bool().unwrap_or(true)
}

/// The model half of an `agent:model` pick, when it names one.
fn stored_model(raw: &str) -> Option<&str> {
    raw.split_once(':')
        .map(|(_, m)| m.trim())
        .filter(|m| !m.is_empty())
}

/// Agent id stored on the Agent page, which may be `openprompt:claude-sonnet-4-6`.
fn stored_agent_id(raw: &str) -> Option<&str> {
    let id = raw.split_once(':').map(|(a, _)| a).unwrap_or(raw).trim();
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

/// Preferred agent for this kind; an explicit Plan/Build/Test pick wins over hosted.
///
/// Planning has its own choice because it is a different job: it reads the repo
/// and decides what the work *is*, where a model good at reasoning may not be
/// the one you want writing the code. Unset means Automatic - the same
/// hosted-first rule Build and Test follow - not "whatever Build is set to".
fn preferred_from(mode: &Value, kind: &str, hosted: bool) -> Option<&'static str> {
    let key = role_key(kind);
    if let Some(raw) = mode[key].as_str().and_then(stored_agent_id) {
        return crate::acp::agent(raw).map(|a| a.id);
    }
    if hosted && mode["preferOpenPrompt"].as_bool().unwrap_or(true) {
        return Some(crate::openprompt_agent::AGENT_ID);
    }
    None
}

fn preferred_agent(kind: &str) -> Option<&'static str> {
    preferred_from(&agent_mode(), kind, crate::openprompt_agent::available())
}

/// Which Agent-page row answers for this sub-task kind.
fn role_key(kind: &str) -> &'static str {
    match kind {
        "test" => "testAgent",
        "plan" => "planAgent",
        _ => "build",
    }
}

/// Whether the user named this stage's agent outright, rather than leaving it to
/// Automatic or to "Prioritize OpenPrompt".
fn pinned_from(mode: &Value, kind: &str) -> bool {
    mode[role_key(kind)]
        .as_str()
        .and_then(stored_agent_id)
        .is_some()
}

/// Cap on one agent's output in the next agent's prompt.
const HANDOFF_CHARS: usize = 4000;

static RUNNING: AtomicBool = AtomicBool::new(false);

/// Whether an Agent Mode run is in flight.
pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Current (or last finished) task, as the JSON the UI renders.
static TASK: Mutex<Option<Value>> = Mutex::new(None);

// ---- OpenViking store ----

fn viking_session_dir(project_id: &str) -> PathBuf {
    crate::paths::app_data_dir()
        .join("viking")
        .join("user")
        .join("default")
        .join("sessions")
        .join(project_id)
}

pub fn viking_uri(project_id: &str) -> String {
    format!("viking://user/default/sessions/{project_id}/")
}

/// L0 + L1 of the project's session directory - what a prompt can afford.
fn viking_load(project_id: &str) -> String {
    let dir = viking_session_dir(project_id);
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let abstract_ = read(".abstract.md");
    let overview = read(".overview.md");
    if abstract_.trim().is_empty() && overview.trim().is_empty() {
        return String::new();
    }
    format!("### Abstract (L0)\n{abstract_}\n\n### Overview (L1)\n{overview}")
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("").trim()
}

pub(crate) fn truncate_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let cut: String = s.chars().take(n).collect();
    format!("{cut}\n… (truncated)")
}

/// Persist a finished task: full transcript at L2, then rebuild the L0
/// and L1 summary levels. One file per chat thread, rewritten as turns land.
fn viking_commit(task: &Value) -> Result<String, String> {
    let project_id = task["projectId"].as_str().unwrap_or("unknown");
    let dir = viking_session_dir(project_id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    // L2: everything, one file per thread - the id is stable across follow-ups.
    let ts = task["id"].as_i64().unwrap_or_else(|| now_ms() as i64);
    let mut l2 = format!("# Task {ts}\n");
    for (i, turn) in turns(task).iter().enumerate() {
        l2.push_str(&turn_markdown(turn, i));
    }
    std::fs::write(dir.join(format!("task-{ts}.md")), &l2).map_err(|e| e.to_string())?;
    // What the chat view reads back. The markdown above is what agents read, and
    // parsing it back cannot carry turns, tokens and phases losslessly.
    std::fs::write(dir.join(format!("task-{ts}.json")), task.to_string())
        .map_err(|e| e.to_string())?;
    viking_rebuild_levels(project_id)?;
    Ok(viking_uri(project_id))
}

/// Every turn of a thread, oldest first, each shaped like a standalone task.
fn turns(task: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = task["history"].as_array().cloned().unwrap_or_default();
    let mut current = task.clone();
    if let Some(o) = current.as_object_mut() {
        o.remove("history");
    }
    out.push(current);
    out
}

/// The last two turns of a chat, small enough for every prompt of the next one:
/// each turn's mode, goal and what its agents reported. This is how a Build
/// turn implements the plan the Plan turn before it wrote.
fn thread_digest(history: &[Value]) -> String {
    let mut out = String::new();
    let recent = history.iter().rev().take(2).collect::<Vec<_>>();
    for turn in recent.into_iter().rev() {
        let mode = turn["mode"].as_str().unwrap_or("build");
        let goal = turn["goal"].as_str().unwrap_or("").trim();
        let reports: Vec<String> = turn["subtasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|st| st["status"] == "done")
            .filter_map(|st| {
                let text = st["output"].as_str()?.trim();
                (!text.is_empty())
                    .then(|| format!("**{}**: {text}", st["title"].as_str().unwrap_or("step")))
            })
            .collect();
        out.push_str(&format!(
            "#### {} turn - {}\n{}\n\n",
            mode.to_ascii_uppercase(),
            truncate_chars(goal, 300),
            truncate_chars(&reports.join("\n\n"), 2500),
        ));
    }
    out.trim_end().to_string()
}

/// One turn as L2 markdown. Turn 0 keeps the bare `Goal:` line, because
/// [`task_goal`] titles the whole thread from the first one it finds.
fn turn_markdown(task: &Value, i: usize) -> String {
    let goal = task["goal"].as_str().unwrap_or("");
    // A chat turn is `Chat:`, so the memory levels title a thread by its work.
    let key = if task["mode"] == "chat" {
        "Chat"
    } else {
        "Goal"
    };
    let mut l2 = if i == 0 {
        format!("\n{key}: {goal}\n")
    } else {
        format!("\n## Turn {}\n\n{key}: {goal}\n", i + 1)
    };
    let pin = task["plannerInputTokens"].as_u64().unwrap_or(0);
    let pout = task["plannerOutputTokens"].as_u64().unwrap_or(0);
    if pin + pout > 0 {
        l2.push_str(&format!("\nPlanner tokens: {pin} in / {pout} out\n"));
    }
    l2.push_str("\n## Sub-tasks\n");
    for st in task["subtasks"].as_array().into_iter().flatten() {
        l2.push_str(&format!(
            "\n### {} - {} ({})\nAgent: {}\n",
            st["id"],
            st["title"].as_str().unwrap_or(""),
            st["status"].as_str().unwrap_or(""),
            st["agent"].as_str().unwrap_or("-"),
        ));
        let tin = st["inputTokens"].as_u64().unwrap_or(0);
        let tout = st["outputTokens"].as_u64().unwrap_or(0);
        if tin + tout > 0 {
            l2.push_str(&format!("Tokens: {tin} in / {tout} out\n"));
        }
        l2.push_str(&format!("\n{}\n", st["output"].as_str().unwrap_or("")));
    }
    l2.push_str("\n## Agent-to-agent messages\n");
    for m in task["messages"].as_array().into_iter().flatten() {
        l2.push_str(&format!(
            "\n[{} → {}] {}\n",
            m["from"].as_str().unwrap_or("-"),
            m["to"].as_str().unwrap_or("-"),
            m["text"].as_str().unwrap_or("")
        ));
    }
    l2
}

/// Every stored task transcript on disk, newest first.
fn viking_task_entries(dir: &PathBuf) -> Result<Vec<(i64, String)>, String> {
    let mut tasks: Vec<(i64, String)> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts: i64 = name
                .strip_prefix("task-")?
                .strip_suffix(".md")?
                .parse()
                .ok()?;
            Some((ts, std::fs::read_to_string(e.path()).ok()?))
        })
        .collect();
    tasks.sort_by_key(|(ts, _)| -*ts);
    Ok(tasks)
}

/// A thread's title: its first task goal, else its first chat message.
fn task_goal(body: &str) -> String {
    let first = |key: &str| {
        body.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .map(str::to_string)
    };
    first("Goal: ")
        .or_else(|| first("Chat: "))
        .unwrap_or_else(|| "Untitled task".to_string())
}

/// Names the user gave their chats, keyed by thread id. Kept out of the
/// transcripts, which are rewritten on every turn.
const TITLES_FILE: &str = ".titles.json";
/// Longest chat name we keep.
const TITLE_MAX_CHARS: usize = 120;

fn read_titles(dir: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(dir.join(TITLES_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// Set one chat's name, or drop it (`None`) so the chat is titled by its goal again.
fn write_title(dir: &Path, task_id: i64, title: Option<&str>) -> Result<(), String> {
    let mut titles = read_titles(dir);
    match title {
        Some(t) => titles.insert(task_id.to_string(), json!(t)),
        None => titles.remove(&task_id.to_string()),
    };
    let path = dir.join(TITLES_FILE);
    if titles.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    std::fs::write(path, Value::Object(titles).to_string()).map_err(|e| e.to_string())
}

/// A name as typed, trimmed to one line; empty means "no custom name".
fn clean_title(title: &str) -> Option<String> {
    let one_line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    (!one_line.is_empty()).then(|| one_line.chars().take(TITLE_MAX_CHARS).collect())
}

/// Whether a saved thread did any work. Threads that were only conversation
/// stay in the chat list but out of the memory the agents are briefed with.
fn has_work(body: &str) -> bool {
    body.lines().any(|l| l.starts_with("Goal: "))
}

/// Rebuild L0/L1 from whatever task-*.md files remain.
fn viking_rebuild_levels(project_id: &str) -> Result<(), String> {
    let dir = viking_session_dir(project_id);
    if !dir.exists() {
        return Ok(());
    }
    let tasks: Vec<(i64, String)> = viking_task_entries(&dir)?
        .into_iter()
        .filter(|(_, body)| has_work(body))
        .collect();
    let l0: String = tasks
        .iter()
        .take(8)
        .map(|(_, body)| format!("- {}\n", truncate_chars(&task_goal(body), 90)))
        .collect();
    std::fs::write(dir.join(".abstract.md"), &l0).map_err(|e| e.to_string())?;
    let l1: String = tasks
        .iter()
        .take(4)
        .map(|(_, body)| truncate_chars(body, 2000) + "\n\n---\n\n")
        .collect();
    std::fs::write(dir.join(".overview.md"), &l1).map_err(|e| e.to_string())?;
    Ok(())
}

/// Saved agent tasks for one project - what the Agent Mode context manager lists.
pub fn list_context_tasks(project_id: &str) -> Vec<Value> {
    let dir = viking_session_dir(project_id);
    if !dir.exists() {
        return vec![];
    }
    let titles = read_titles(&dir);
    viking_task_entries(&dir)
        .unwrap_or_default()
        .into_iter()
        .map(|(ts, body)| {
            json!({
                "id": ts.to_string(),
                "at": ts,
                "goal": task_goal(&body),
                "title": titles.get(&ts.to_string()).cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

/// Rename one saved chat. An empty name reverts to the goal-based title.
/// Returns the stored name, or null when it was cleared.
pub fn rename_context_task(project_id: &str, task_id: i64, title: &str) -> Result<Value, String> {
    let dir = viking_session_dir(project_id);
    if !dir.join(format!("task-{task_id}.md")).exists() {
        return Err("That saved chat wasn't found.".into());
    }
    let title = clean_title(title);
    write_title(&dir, task_id, title.as_deref())?;
    Ok(title.map(Value::String).unwrap_or(Value::Null))
}

/// Drop one saved task and rebuild the summary levels from what remains.
pub fn delete_context_task(project_id: &str, task_id: i64) -> Result<(), String> {
    let dir = viking_session_dir(project_id);
    let path = dir.join(format!("task-{task_id}.md"));
    if !path.exists() {
        return Err("That saved task wasn't found.".into());
    }
    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(dir.join(format!("task-{task_id}.json")));
    let _ = write_title(&dir, task_id, None);
    viking_rebuild_levels(project_id)?;
    crate::commands::scan::mark_dirty(project_id);
    if let Ok(conn) = crate::db::open() {
        let _ = crate::context::autosync(&conn, project_id);
    }
    Ok(())
}

/// Load one saved task transcript for the Agent Mode chat view.
pub fn get_context_task(project_id: &str, task_id: i64) -> Result<Value, String> {
    let dir = viking_session_dir(project_id);
    // Chats saved since threads landed round-trip exactly; older ones are parsed.
    if let Ok(raw) = std::fs::read_to_string(dir.join(format!("task-{task_id}.json"))) {
        if let Ok(task) = serde_json::from_str::<Value>(&raw) {
            return Ok(task);
        }
    }
    let body = std::fs::read_to_string(dir.join(format!("task-{task_id}.md")))
        .map_err(|_| "That saved task wasn't found.".to_string())?;
    Ok(parse_task_transcript(project_id, task_id, &body))
}

/// Reopen a saved chat as the live one, so the next message continues its thread
/// instead of starting a new one.
pub fn resume_chat(project_id: &str, folder: &str, task_id: i64) -> Result<Value, String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running - stop it before opening another chat.".into());
    }
    let mut task = get_context_task(project_id, task_id)?;
    // A chat parsed from old markdown has no folder; a follow-up needs one.
    task["projectId"] = json!(project_id);
    task["folder"] = json!(folder);
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(task.clone());
    Ok(task)
}

/// `"800 in / 400 out"` from a saved transcript line.
fn parse_in_out(s: &str) -> Option<(u64, u64)> {
    let (ins, outs) = s.split_once(" in / ")?;
    let out = outs.strip_suffix(" out")?;
    Some((ins.trim().parse().ok()?, out.trim().parse().ok()?))
}

/// Parse the L2 markdown written by [`viking_commit`] into a chat-shaped payload.
fn parse_task_transcript(project_id: &str, task_id: i64, body: &str) -> Value {
    let goal = task_goal(body);
    let mut subtasks: Vec<Value> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    let mut section = "";
    let mut cur_id: Option<i64> = None;
    let mut cur_title = String::new();
    let mut cur_status = String::new();
    let mut cur_agent = String::new();
    let mut cur_output = String::new();
    let mut cur_in: u64 = 0;
    let mut cur_out: u64 = 0;
    let mut planner_in: u64 = 0;
    let mut planner_out: u64 = 0;

    let flush_subtask = |subs: &mut Vec<Value>,
                         id: &mut Option<i64>,
                         title: &mut String,
                         status: &mut String,
                         agent: &mut String,
                         output: &mut String,
                         input_tokens: &mut u64,
                         output_tokens: &mut u64| {
        let Some(sid) = *id else {
            return;
        };
        subs.push(json!({
            "id": sid,
            "title": title.clone(),
            "instruction": "",
            "status": if status.is_empty() { "done" } else { status.as_str() },
            "agent": if agent.is_empty() { Value::Null } else { json!(agent) },
            "kind": "code",
            "output": output.trim().to_string(),
            "attempts": [],
            "inputTokens": *input_tokens,
            "outputTokens": *output_tokens,
        }));
        *id = None;
        title.clear();
        status.clear();
        agent.clear();
        output.clear();
        *input_tokens = 0;
        *output_tokens = 0;
    };

    for line in body.lines() {
        if let Some(rest) = line.strip_prefix("Planner tokens: ") {
            if let Some((i, o)) = parse_in_out(rest) {
                planner_in = i;
                planner_out = o;
            }
            continue;
        }
        if line == "## Sub-tasks" {
            flush_subtask(
                &mut subtasks,
                &mut cur_id,
                &mut cur_title,
                &mut cur_status,
                &mut cur_agent,
                &mut cur_output,
                &mut cur_in,
                &mut cur_out,
            );
            section = "subtasks";
            continue;
        }
        if line == "## Agent-to-agent messages" {
            flush_subtask(
                &mut subtasks,
                &mut cur_id,
                &mut cur_title,
                &mut cur_status,
                &mut cur_agent,
                &mut cur_output,
                &mut cur_in,
                &mut cur_out,
            );
            section = "messages";
            continue;
        }
        if section == "subtasks" {
            if let Some(rest) = line.strip_prefix("### ") {
                flush_subtask(
                    &mut subtasks,
                    &mut cur_id,
                    &mut cur_title,
                    &mut cur_status,
                    &mut cur_agent,
                    &mut cur_output,
                    &mut cur_in,
                    &mut cur_out,
                );
                // "1 - Title (done)" or "1 - Title (failed)"
                let (head, status) = match rest.rsplit_once(" (") {
                    Some((h, s)) => (h, s.trim_end_matches(')')),
                    None => (rest, "done"),
                };
                let (id_raw, title) = match head.split_once(" - ") {
                    Some((i, t)) => (i.trim(), t.trim()),
                    None => (head.trim(), head.trim()),
                };
                cur_id = id_raw.parse().ok().or(Some(subtasks.len() as i64 + 1));
                cur_title = title.to_string();
                cur_status = status.to_string();
                continue;
            }
            if let Some(agent) = line.strip_prefix("Agent: ") {
                cur_agent = agent.trim().to_string();
                continue;
            }
            if let Some(rest) = line.strip_prefix("Tokens: ") {
                if let Some((i, o)) = parse_in_out(rest) {
                    cur_in = i;
                    cur_out = o;
                }
                continue;
            }
            if cur_id.is_some() {
                if !cur_output.is_empty() {
                    cur_output.push('\n');
                }
                cur_output.push_str(line);
            }
            continue;
        }
        if section == "messages" {
            // "[from → to] text"
            if let Some(rest) = line.strip_prefix('[') {
                if let Some((route, text)) = rest.split_once("] ") {
                    let (from, to) = match route.split_once(" → ") {
                        Some((f, t)) => (f.trim(), t.trim()),
                        None => ("-", "-"),
                    };
                    messages.push(json!({
                        "from": from,
                        "to": to,
                        "kind": "handoff",
                        "text": text,
                        "at": task_id,
                    }));
                }
            }
        }
    }
    flush_subtask(
        &mut subtasks,
        &mut cur_id,
        &mut cur_title,
        &mut cur_status,
        &mut cur_agent,
        &mut cur_output,
        &mut cur_in,
        &mut cur_out,
    );

    let planner = subtasks
        .first()
        .and_then(|s| s["agent"].as_str())
        .map(|s| s.to_string());

    json!({
        "id": task_id,
        "projectId": project_id,
        "goal": goal,
        "phase": "done",
        "startedAt": task_id,
        "finishedAt": task_id,
        "planner": planner,
        "plannerInputTokens": planner_in,
        "plannerOutputTokens": planner_out,
        "folder": "",
        "contextUri": viking_uri(project_id),
        "subtasks": subtasks,
        "messages": messages,
        "error": null,
    })
}

/// The stored task transcripts (L2), newest first, as (viking URI, content)
pub fn viking_task_files(project_id: &str) -> Vec<(String, String)> {
    let dir = viking_session_dir(project_id);
    let mut tasks: Vec<(i64, String, String)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts: i64 = name
                .strip_prefix("task-")?
                .strip_suffix(".md")?
                .parse()
                .ok()?;
            Some((ts, name, std::fs::read_to_string(e.path()).ok()?))
        })
        .collect();
    tasks.sort_by_key(|(ts, _, _)| -*ts);
    tasks
        .into_iter()
        .take(20)
        .map(|(_, name, body)| (format!("{}{name}", viking_uri(project_id)), body))
        .collect()
}

/// The finished chat a follow-up continues: the live slot, when it still holds
/// this project's folder and nothing is running in it.
// ponytail: in-memory, so quitting the app ends the thread. The transcript is
// still on disk - reopen it and `resume_chat` picks the thread back up.
fn continuing(project_id: &str, folder: &str) -> Option<Value> {
    let task = TASK.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let live = matches!(task["phase"].as_str(), Some("planning") | Some("running"));
    (!live
        && task["projectId"].as_str() == Some(project_id)
        && task["folder"].as_str() == Some(folder))
    .then_some(task)
}

/// Drop the in-memory conversation; persisted OpenViking context stays.
pub fn new_chat() -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running - stop it before starting a new chat.".into());
    }
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// Wipe a project's persisted agent context. Returns how many files went.
pub fn clear_context(project_id: &str) -> Result<usize, String> {
    let dir = viking_session_dir(project_id);
    if !dir.exists() {
        return Ok(0);
    }
    let n = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    crate::commands::scan::mark_dirty(project_id);
    if let Ok(conn) = crate::db::open() {
        let _ = crate::context::autosync(&conn, project_id);
    }
    Ok(n)
}

// ---- pipeline state ----

fn publish(app: &tauri::AppHandle, task: &Value) {
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = Some(task.clone());
    let _ = app.emit(EVENT, task.clone());
    crate::notch::sessions::pipeline(task);
}

/// Agents this machine may start. Disk-only CLIs without a `cli:` grant fail.
pub(crate) fn runnable_agents() -> Vec<&'static str> {
    crate::acp::available_agent_ids()
        .into_iter()
        .filter(|id| crate::acp::is_hosted(id) || crate::permissions::granted(&format!("cli:{id}")))
        .collect()
}

/// The roster a run may route to: connected, granted, and with no known reason
/// it would fail (a sign-in that is gone, a CLI that stopped answering). A step
/// sent to one of those only fails after its whole budget - for Antigravity
/// signed out, a five-minute timeout per step - so they sit the run out until
/// the problem is fixed and Refresh clears it.
pub(crate) fn healthy_agents() -> Vec<&'static str> {
    runnable_agents()
        .into_iter()
        .filter(|id| crate::acp::problem_of(id).is_none())
        .collect()
}

/// Book a failed attempt: the gateway learns the outcome for cooldowns, and a
/// sign-in error is kept on the binding so the next run sees it before it
/// starts. Returns whether the failure was a usage limit.
pub(crate) fn record_failure(id: &str, e: &str) -> bool {
    let limit = crate::acp::is_limit_error(e);
    crate::gateway::record(id, if limit { "limit" } else { "error" });
    if !limit && crate::acp::is_auth_error(e) {
        crate::acp::note_auth_error(id, Some(e));
    }
    limit
}

/// A step that worked clears whatever was recorded against the agent.
pub(crate) fn record_success(id: &str) {
    crate::gateway::record(id, "ok");
    crate::acp::note_auth_error(id, None);
    crate::acp::note_problem(id, None);
}

/// Agent Mode view payload: running/last task, roster, and gateway state.
pub fn status(project_id: &str) -> Value {
    // Off-thread, once a minute; HEALTH_EVENT brings the view back for the answer.
    crate::acp::refresh_probes();
    let available = runnable_agents();
    let routes: Vec<Value> = ROUTES
        .iter()
        .map(|(k, r)| json!({ "kind": k, "agents": r.to_vec() }))
        .collect();
    let dir = viking_session_dir(project_id);
    let sessions = crate::session::list(project_id).unwrap_or_default();
    json!({
        "running": crate::session::running() || RUNNING.load(Ordering::SeqCst),
        "task": TASK.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        "session": crate::session::live_snapshot(),
        "available": available,
        "routes": routes,
        "stages": STAGES,
        // the composer's default stages for the next run
        "activeStages": stages_in(&agent_mode(), None).list(),
            // per-agent plan, windows, activity, cooldown (see crate::gateway)
        "usage": crate::gateway::usage(),
        "contextUri": viking_uri(project_id),
        "contextTasks": sessions.len(),
        "contextItems": sessions,
        "contextAbstract": std::fs::read_to_string(dir.join(".abstract.md")).unwrap_or_default(),
    })
}

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
    // Kill what is in flight; without this Stop only lands at the next sub-task
    // boundary, which can be a 15-minute wait.
    crate::acp::abort_now();
}

/// Start a pipeline for `goal` in `folder`. One at a time; a second task is refused.
/// `mode` is the composer's Plan / Build / Test pick; `None` uses the default.
/// `chat` forces a conversational reply (`Some(true)`) or a task (`Some(false)`);
/// `None` reads the message (see [`is_chat`]).
pub fn start(
    app: tauri::AppHandle,
    project_id: String,
    folder: String,
    goal: String,
    stages: Option<Vec<String>>,
    chat: Option<bool>,
) -> Result<(), String> {
    // Agent Mode needs an authorised named project, not "whatever folder is open".
    if project_id.trim().is_empty() || folder.trim().is_empty() {
        return Err(
            "Choose a project first - Agent Mode works inside one project's folders.".into(),
        );
    }
    crate::permissions::require(
        &crate::permissions::project_key(project_id.trim()),
        "read and change files in this project, and let an agent work on it",
    )?;
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("Describe the task first.".into());
    }
    let connected = runnable_agents();
    if connected.is_empty() {
        return Err("No agent is connected - connect one in Settings first.".into());
    }
    if healthy_agents().is_empty() {
        let why: Vec<String> = connected
            .iter()
            .filter_map(|id| crate::acp::problem_of(id))
            .collect();
        return Err(format!(
            "No connected agent can run right now. {} Fix that, then press Refresh.",
            why.join(" ")
        ));
    }
    // Locked projects cannot spend Bedrock allowance.
    if crate::store::is_locked(&crate::store::read_store(), &project_id) {
        return Err(
            "This project is locked - it's over your plan's project limit. Delete a project \
             you're finished with, or upgrade to Pro."
                .into(),
        );
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("An agent task is already running - cancel it first.".into());
    }
    CANCEL.store(false, Ordering::SeqCst);
    crate::acp::clear_abort();
    // Freeze the settings the run routes by, with this run's stages in them:
    // `test_on()` and the planner then read this run's stages, not the default.
    // Stages come from the message unless the caller named them.
    let mut held = crate::store::read_store()["settings"]["agentMode"].clone();
    let picked = match stages.as_deref() {
        Some(list) if !list.is_empty() => stages_in(&held, Some(list)),
        _ => Stages::from_list(&infer_stages(&goal)),
    };
    if !held.is_object() {
        held = json!({});
    }
    held["stages"] = json!(picked.list());
    held["test"] = json!(picked.test);
    hold_mode(Some(held));
    // "hi" is answered, not planned, built and verified.
    let chat = chat.unwrap_or_else(|| is_chat(&goal));
    std::thread::spawn(move || {
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if chat {
                run_chat(&app, &project_id, &folder, &goal);
            } else {
                run(&app, &project_id, &folder, &goal);
            }
        }));
        hold_mode(None);
        RUNNING.store(false, Ordering::SeqCst);
        if out.is_err() {
            // The view would otherwise sit on "running" with no way back.
            let mut task = TASK.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(t) = task.as_mut() {
                finish(
                    &app,
                    t.clone(),
                    "error",
                    Some("The run stopped unexpectedly.".into()),
                );
            }
        }
    });
    Ok(())
}

/// The thread this message joins and the context every prompt of it carries:
/// `(thread id, earlier turns, context)`. A follow-up joins the chat already
/// on screen; New chat (or another project) drops it and this becomes turn one
/// of a fresh thread. Context is viking L0/L1, the project index digest, and
/// the last turns of this chat - a Build turn after a Plan turn must see the plan.
fn open_thread(project_id: &str, folder: &str) -> (Value, Value, String) {
    let mut context = viking_load(project_id);
    if let Ok(digest) = crate::context::ide_digest(project_id) {
        if !digest.trim().is_empty() {
            context.push_str("\n\n### Project index digest\n");
            context.push_str(&truncate_chars(&digest, 4000));
        }
    }
    let prior = continuing(project_id, folder);
    let thread_id = prior
        .as_ref()
        .map_or_else(|| json!(now_ms()), |p| p["id"].clone());
    let history = prior.map_or_else(|| json!([]), |p| Value::Array(turns(&p)));
    if let Some(digest) = history.as_array().map(|h| thread_digest(h)) {
        if !digest.is_empty() {
            context.push_str("\n\n### Earlier in this chat\n");
            context.push_str(&digest);
        }
    }
    (thread_id, history, context)
}

/// The ask behind a chat turn: answer, reading the repo if that helps, change nothing.
fn chat_prompt(agent_id: &str, folder: &str, goal: &str, context: &str) -> String {
    let label = crate::acp::agent(agent_id)
        .map(|a| a.label)
        .unwrap_or(agent_id);
    format!(
        "You are {label}, {CHAT_ASK_MARK} {folder}. This message is conversation, not a \
         task: reply directly and briefly, in plain words, the way a colleague would in chat. If it is a question about the \
         project, read the files you need (read-only commands such as git status, git log, ls \
         and tests are fine) and answer from what is actually there. Do not create, edit or \
         delete any file. If the user is really asking for a change or approving earlier work, \
         say in one line what you would do and that sending it as a task (for example \"go \
         ahead and build that\") will plan, build and verify it. No headings, no preamble, no \
         summary of these instructions.\n\n\
         {}\
         ## Message\n{goal}\n",
        if context.is_empty() {
            String::new()
        } else {
            format!("## Project context (OpenViking)\n{context}\n\n")
        }
    )
}

/// One conversational turn: no prompt row, no plan, no stages - one agent
/// answers, streaming, and the reply joins the thread like any other turn.
fn run_chat(app: &tauri::AppHandle, project_id: &str, folder: &str, goal: &str) {
    let available = healthy_agents();
    let (thread_id, history, context) = open_thread(project_id, folder);
    let mut task = json!({
        "id": thread_id,
        "history": history,
        "projectId": project_id,
        "folder": folder,
        "goal": goal,
        "mode": "chat",
        "stages": [],
        "plan": Value::Null,
        "promptId": Value::Null,
        "phase": "running",
        "planner": "pipeline",
        "plannerInputTokens": 0,
        "plannerOutputTokens": 0,
        "startedAt": now_ms(),
        "finishedAt": Value::Null,
        "subtasks": [{
            "id": 1,
            "title": truncate_chars(first_line(goal), 80),
            "kind": "chat",
            "instruction": goal,
            "agent": Value::Null,
            "status": "running",
            "output": "",
            "attempts": [],
            "inputTokens": 0,
            "outputTokens": 0,
        }],
        "messages": [],
        "contextUri": viking_uri(project_id),
        "error": Value::Null,
    });
    publish(app, &task);

    let mut tried: Vec<String> = Vec::new();
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let mut last_err = String::new();
    // Routed like a plan ask: a reasoning agent answers, failing over on limits.
    while let Some(id) = pick_agent_for("plan", goal, &available, &tried, &cool, &dead, &[]) {
        if CANCEL.load(Ordering::SeqCst) {
            return finish(app, task, "cancelled", None);
        }
        let model = auto_model(id, "plan", goal);
        task["subtasks"][0]["agent"] = json!(id);
        task["subtasks"][0]["model"] = json!(model);
        publish(app, &task);
        let ask = chat_prompt(id, folder, goal, &context);
        crate::live::begin(project_id, &task["id"], 1, id);
        let out = crate::acp::prompt_agent_chat(id, folder, &ask, model.as_deref());
        crate::live::end();
        match out {
            Ok(out) => {
                record_success(id);
                task["subtasks"][0]["status"] = json!("done");
                task["subtasks"][0]["output"] = json!(out.text);
                task["subtasks"][0]["inputTokens"] = json!(out.input_tokens);
                task["subtasks"][0]["outputTokens"] = json!(out.output_tokens);
                return finish(app, task, "done", None);
            }
            Err(e) if crate::acp::is_cancel(&e) => return finish(app, task, "cancelled", None),
            Err(e) => {
                let limit = record_failure(id, &e);
                tried.push(id.to_string());
                if let Some(att) = task["subtasks"][0]["attempts"].as_array_mut() {
                    att.push(json!({ "agent": id, "error": e, "limit": limit, "at": now_ms() }));
                }
                publish(app, &task);
                last_err = e;
            }
        }
    }
    task["subtasks"][0]["status"] = json!("failed");
    finish(
        app,
        task,
        "error",
        Some(if last_err.is_empty() {
            "No agent is available to answer right now.".into()
        } else {
            last_err
        }),
    );
}

/// Run the pipeline on its own thread; every transition is published.
fn run(app: &tauri::AppHandle, project_id: &str, folder: &str, goal: &str) {
    let stages = stages_in(&agent_mode(), None);
    let mode = stages.mode();
    // Store the goal like any IDE prompt. The row id rides on the task so the
    // chat can show the run's file changes, the way the workspace shows a
    // captured prompt's.
    let mut prompt_id = Value::Null;
    if let Ok(conn) = crate::db::open() {
        // edits already on disk belong to the previous prompt of this project
        let _ = crate::track::close_open_prompts(&conn, project_id);
        if crate::db::insert(
            &conn,
            project_id,
            goal,
            "agent",
            now_ms(),
            None,
            Some(folder),
        )
        .unwrap_or(false)
        {
            let id = conn.last_insert_rowid();
            let _ = crate::track::begin_prompt(&conn, project_id, id);
            prompt_id = json!(id.to_string());
            crate::commands::mark_dirty(project_id);
        }
    }
    let available = healthy_agents();
    let (thread_id, history, context) = open_thread(project_id, folder);
    let mut task = json!({
        "id": thread_id,
        "history": history,
        "projectId": project_id,
        "folder": folder,
        "goal": goal,
        "mode": mode,
        "stages": stages.list(),
        "plan": Value::Null,
        "promptId": prompt_id,
        "phase": "planning",
        "planner": Value::Null,
        "plannerInputTokens": 0,
        "plannerOutputTokens": 0,
        "startedAt": now_ms(),
        "finishedAt": Value::Null,
        "subtasks": [],
        "messages": [],
        "contextUri": viking_uri(project_id),
        "error": Value::Null,
    });
    publish(app, &task);

    // -- @mentions win over planning: the named agents *are* the plan, in parallel --
    let team = mentioned(goal, &team_roster(project_id));
    if !team.is_empty() {
        return run_team(app, task, &team, folder, goal, &context, &available, mode);
    }

    // -- plan --
    // Plan alone is one read-only step: investigate, write the plan. With Build
    // or Test on, the Plan stage is the planner's pass: it reads the repo, writes
    // the plan, and splits it into the steps the next stages run. With Plan off
    // the goal runs as one step, unplanned.
    let (planner, mut subtasks, plan_in, plan_out, plan_text) = if mode == "plan" {
        (
            "pipeline",
            vec![json!({
                "title": format!("Plan: {}", truncate_chars(first_line(goal), 80)),
                "kind": "plan",
                "instruction": goal,
            })],
            0,
            0,
            String::new(),
        )
    } else if !stages.plan {
        (
            "pipeline",
            vec![json!({
                "title": first_line(goal),
                "kind": if stages.build { kind_of(goal) } else { "test" },
                "instruction": goal,
            })],
            0,
            0,
            String::new(),
        )
    } else {
        match plan(&task, folder, goal, &context, &available, mode) {
            Ok(v) => v,
            Err(e) => return finish(app, task, "error", Some(e)),
        }
    };
    // The Test stage always verifies what Build did, whether or not the
    // planner thought of it.
    if stages.test && stages.build && !subtasks.iter().any(|st| st["kind"] == "test") {
        subtasks.push(json!({
            "title": format!("Verify: {}", truncate_chars(first_line(goal), 70)),
            "kind": "test",
            "instruction": format!(
                "Verify the task is done and working: {goal}\nRun the existing tests and build, \
                 add the tests the change still lacks, and report PASS or FAIL with the actual \
                 output."
            ),
        }));
    }
    task["planner"] = json!(planner);
    task["plannerInputTokens"] = json!(plan_in);
    task["plannerOutputTokens"] = json!(plan_out);
    if !plan_text.is_empty() {
        task["plan"] = json!(plan_text);
    }
    // Spread assignments across the healthy roster.
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let mut used: Vec<String> = Vec::new();
    let assigned: Vec<Value> = subtasks
        .iter()
        .filter(|st| mode == "test" || test_on() || st["kind"].as_str() != Some("test"))
        .enumerate()
        .map(|(i, st)| {
            let kind = st["kind"].as_str().unwrap_or("code");
            let instruction = st["instruction"].as_str().unwrap_or(goal);
            let agent = pick_agent_for(kind, instruction, &available, &[], &cool, &dead, &used);
            if let Some(id) = agent {
                used.push(id.to_string());
            }
            json!({
                "id": i + 1,
                "title": st["title"].as_str().unwrap_or("Sub-task"),
                "kind": kind,
                "instruction": instruction,
                "agent": agent,
                "status": "pending",
                "output": "",
                "attempts": [],
                "inputTokens": 0,
                "outputTokens": 0,
            })
        })
        .collect();
    task["subtasks"] = Value::Array(assigned);
    if mode != "plan" && stages.plan {
        push_message(
            &mut task,
            planner,
            "pipeline",
            "plan",
            &format!("Planned {} sub-task(s) for: {goal}", subtasks.len()),
        );
    }
    task["phase"] = json!("running");
    publish(app, &task);

    // -- execute, relaying each result to the next agent --
    let total = task["subtasks"].as_array().map(Vec::len).unwrap_or(0);
    for i in 0..total {
        if CANCEL.load(Ordering::SeqCst) {
            return finish(app, task, "cancelled", None);
        }
        task["subtasks"][i]["status"] = json!("running");
        publish(app, &task);

        match execute(app, &mut task, i, folder, goal, &context, &available) {
            Ok((agent_id, output, input_tokens, output_tokens)) => {
                task["subtasks"][i]["agent"] = json!(agent_id);
                task["subtasks"][i]["status"] = json!("done");
                task["subtasks"][i]["output"] = json!(output);
                task["subtasks"][i]["inputTokens"] = json!(input_tokens);
                task["subtasks"][i]["outputTokens"] = json!(output_tokens);
                let to = next_agent_of(&task, i).unwrap_or("pipeline").to_string();
                let title = task["subtasks"][i]["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                push_message(
                    &mut task,
                    agent_id,
                    &to,
                    "handoff",
                    &format!("[{title}] {}", truncate_chars(&output, HANDOFF_CHARS)),
                );
            }
            Err(e) => {
                task["subtasks"][i]["status"] = json!("failed");
                let title = task["subtasks"][i]["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                push_message(
                    &mut task,
                    "pipeline",
                    "pipeline",
                    "error",
                    &format!("[{title}] every routed agent failed - {e}"),
                );
            }
        }
        publish(app, &task);
    }

    commit_and_finish(app, task, folder, project_id);
}

/// Shared tail of every run: attribute the edits, persist to viking, finish.
fn commit_and_finish(app: &tauri::AppHandle, mut task: Value, _folder: &str, project_id: &str) {
    // Attribute sub-task edits now so the diff is on screen when the run ends.
    if let Ok(conn) = crate::db::open() {
        if let Some(id) = task["promptId"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
        {
            let _ = crate::track::settle_prompt(&conn, project_id, id);
            crate::commands::scan::mark_dirty(project_id);
        } else if crate::track::scan_project(&conn, project_id).unwrap_or(0) > 0 {
            crate::commands::scan::mark_dirty(project_id);
        }
    }

    // Settle the outcome before writing: the saved JSON is read back as a chat,
    // so a transcript that still says "running" would reopen as one.
    let failed = task["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|st| st["status"] == "failed");
    task["phase"] = json!(if failed { "error" } else { "done" });
    task["finishedAt"] = json!(now_ms());
    if failed {
        task["error"] = json!("Some sub-tasks failed - see the pipeline log.");
    }

    // -- persist to OpenViking so the next session picks this up --
    match viking_commit(&task) {
        Ok(uri) => {
            // Index the new transcript on the scan loop's next tick.
            crate::commands::scan::mark_dirty(project_id);
            push_message(
                &mut task,
                "pipeline",
                "openviking",
                "context",
                &format!("Context committed to {uri}"),
            )
        }
        Err(e) => push_message(
            &mut task,
            "pipeline",
            "openviking",
            "error",
            &format!("Couldn't persist context: {e}"),
        ),
    }
    publish(app, &task);
}

// ---- @mentions: named team agents running in parallel ----

/// Lock the shared task. A panicking member thread must not wedge the whole run,
/// so a poisoned lock is taken anyway - the JSON is still structurally sound.
fn lock(m: &Mutex<Value>) -> std::sync::MutexGuard<'_, Value> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Team agents defined for this project, newest schema first (see db::team_agents).
fn team_roster(project_id: &str) -> Vec<Value> {
    crate::db::open()
        .map(|c| crate::db::list_team_agents(&c, project_id))
        .unwrap_or_default()
}

/// Lowercase and collapse whitespace so "@Frontend  Developer" matches "Frontend Developer".
fn fold_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !space {
                out.push(' ');
                space = true;
            }
        } else {
            for x in c.to_lowercase() {
                out.push(x);
            }
            space = false;
        }
    }
    out
}

/// True when `name` occurs as `@name` in `goal` on token boundaries (case-insensitive).
fn mentions(goal: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let hay = fold_ws(goal);
    let needle = format!("@{}", fold_ws(name));
    let bytes = hay.as_bytes();
    let mut from = 0;
    while let Some(rel) = hay[from..].find(&needle) {
        let at = from + rel;
        // `a@Bob` is an address, not a mention; `@Bobby` is not `@Bob`.
        let before_ok = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        let end = at + needle.len();
        let after_ok = end >= bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        from = at + 1;
    }
    false
}

/// `@Frontend` counts as "Frontend Developer" when that first word is unique on the roster.
fn unique_first_word<'a>(name: &str, roster: &'a [Value]) -> bool {
    let first = match name.split_whitespace().next() {
        Some(w) if w.len() < name.trim().len() => w,
        _ => return false,
    };
    let first_f = fold_ws(first);
    let hits = roster
        .iter()
        .filter(|o| {
            let n = fold_ws(o["name"].as_str().unwrap_or(""));
            n == first_f || n.starts_with(&format!("{first_f} "))
        })
        .count();
    hits == 1
}

/// Team agents `goal` calls out, longest name first so "@Frontend Developer"
/// wins over a separately defined "@Frontend".
fn mentioned(goal: &str, roster: &[Value]) -> Vec<Value> {
    let mut hit: Vec<Value> = roster
        .iter()
        .filter(|a| {
            let name = a["name"].as_str().unwrap_or("");
            mentions(goal, name)
                || (unique_first_word(name, roster)
                    && mentions(goal, name.split_whitespace().next().unwrap_or("")))
        })
        .cloned()
        .collect();
    hit.sort_by_key(|a| std::cmp::Reverse(a["name"].as_str().unwrap_or("").len()));
    let mut seen: Vec<String> = Vec::new();
    hit.retain(|a| {
        let n = a["name"].as_str().unwrap_or("").to_lowercase();
        // A shorter name fully inside a longer one was the same `@` token.
        let dup = seen.iter().any(|s| s.contains(&n));
        seen.push(n);
        !dup
    });
    hit
}

/// Run every mentioned team agent on `goal`, in rounds, until the goal is
/// reached. Mentions *are* the plan: round one puts everyone on the goal at
/// once; after each round a coordinator reads the reports (and the requests the
/// members addressed to each other), decides whether the goal is met, and if
/// not says who works next and on what. Plan mode is one read-only round.
#[allow(clippy::too_many_arguments)]
fn run_team(
    app: &tauri::AppHandle,
    mut task: Value,
    team: &[Value],
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&'static str],
    mode: &str,
) {
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let read_only = mode == "plan";
    let mut used: Vec<String> = Vec::new();
    let subtasks: Vec<Value> = team
        .iter()
        .enumerate()
        .map(|(i, member)| {
            let name = member["name"].as_str().unwrap_or("Agent");
            let role = member["description"].as_str().unwrap_or("");
            let remote = member["url"].as_str().unwrap_or("");
            let kind = if mode == "test" {
                "test"
            } else {
                member_kind(name, role, goal)
            };
            // The member's own agent, the way an agent definition names its
            // model in front matter. Empty falls back to the pipeline's pick,
            // which is what every member did before they could carry one.
            let own = member["model"].as_str().unwrap_or("").trim();
            let own_agent =
                stored_agent_id(own).and_then(|raw| crate::acp::agent(raw).map(|a| a.id));
            // A remote A2A agent brings its own machine; only local ones need a CLI.
            let agent = if !remote.is_empty() {
                None
            } else if let Some(id) = own_agent {
                // Named explicitly, so it is not "already used" by another member:
                // that rule spreads automatic picks, it does not override a choice.
                Some(id)
            } else {
                let a = pick_agent_for(
                    kind,
                    &format!("{role}\n{goal}"),
                    available,
                    &[],
                    &cool,
                    &dead,
                    &used,
                );
                if let Some(id) = a {
                    used.push(id.to_string());
                }
                a
            };
            // The member's own model, else what Automatic sizes for its work.
            let model = if !own.is_empty() {
                Some(own.to_string())
            } else {
                agent
                    .and_then(|id| auto_model(id, kind, &format!("{role}\n{goal}")))
                    .map(|m| format!("{}:{m}", agent.unwrap_or("")))
            };
            json!({
                "id": i + 1,
                "title": name,
                "role": role,
                "kind": kind,
                "instruction": goal,
                "agent": agent,
                // Carried onto the sub-task so the run uses this member's model
                // even when failover moves it to a different agent's turn.
                "model": model,
                "remote": (!remote.is_empty()).then(|| remote.to_string()),
                "status": "pending",
                "output": "",
                "attempts": [],
                "inputTokens": 0,
                "outputTokens": 0,
            })
        })
        .collect();
    let names: Vec<String> = team
        .iter()
        .map(|m| m["name"].as_str().unwrap_or("Agent").to_string())
        .collect();
    // Who each member starts on, so a thread does not re-pick the same first
    // choice every other thread just took.
    let assigned: Vec<Option<String>> = subtasks
        .iter()
        .map(|st| st["agent"].as_str().map(str::to_string))
        .collect();
    let kinds: Vec<String> = subtasks
        .iter()
        .map(|st| st["kind"].as_str().unwrap_or("code").to_string())
        .collect();
    // The model half of each member's `agent:model`, empty when it named only
    // an agent or nothing at all.
    let member_models: Vec<Option<String>> = subtasks
        .iter()
        .map(|st| {
            st["model"]
                .as_str()
                .and_then(stored_model)
                .map(str::to_string)
        })
        .collect();

    // -- stand the team up as A2A agents ------------------------------------
    let members: Vec<crate::a2a::Member> = team
        .iter()
        .map(|m| crate::a2a::Member {
            name: m["name"].as_str().unwrap_or("Agent").to_string(),
            persona: m["description"].as_str().unwrap_or("").to_string(),
            remote_url: m["url"]
                .as_str()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(str::to_string),
        })
        .collect();
    let base = match crate::a2a::serve(&members) {
        Ok(b) => b,
        Err(e) => return finish(app, task, "error", Some(e)),
    };
    for (i, m) in members.iter().enumerate() {
        if let Some(id) = assigned[i].as_deref() {
            crate::a2a::assign_with(
                &m.name,
                id,
                folder,
                member_models[i].as_deref(),
                &kinds[i],
                read_only,
            );
        }
    }
    // One A2A contextId per round: every member's task for the round is filed
    // under it, which is what lets a member read what its peers already did.
    let context_root = format!("openprompt-task-{}", task["id"].as_i64().unwrap_or(0));

    task["subtasks"] = Value::Array(subtasks);
    task["planner"] = json!("pipeline");
    task["team"] = json!(names);
    task["a2aContextId"] = json!(context_root);
    task["a2aBase"] = json!(base);
    task["rounds"] = json!(0);
    let max_rounds = if read_only { 1 } else { team_rounds() };
    let mut note = format!(
        "{} agent(s) called by name work together over A2A: {}",
        names.len(),
        names.join(", ")
    );
    if max_rounds > 1 {
        note.push_str(&format!(
            ". Up to {max_rounds} rounds; after each, a coordinator checks the goal and routes \
             what is left."
        ));
    }
    // Sharing one backend is legal but worth saying - the runs interleave in the
    // same folder and one agent's quota now covers everybody.
    let distinct: std::collections::BTreeSet<&String> = assigned.iter().flatten().collect();
    if distinct.len() < members.iter().filter(|m| m.remote_url.is_none()).count() {
        note.push_str(&format!(
            ". Only {} agent(s) are connected, so some of them share one - connect more in \
             Settings for real fan-out.",
            distinct.len()
        ));
    }
    push_message(&mut task, "pipeline", "pipeline", "plan", &note);
    task["phase"] = json!("running");

    // The board every member reads before it starts: goal, shared project
    // context, and who else is on this task doing what.
    let mut board = String::new();
    for m in team {
        board.push_str(&format!(
            "- {} - {}\n",
            m["name"].as_str().unwrap_or("Agent"),
            m["description"].as_str().unwrap_or("no description"),
        ));
    }

    let total = team.len();
    let shared = std::sync::Arc::new(Mutex::new(task));
    {
        let t = lock(&shared);
        publish(app, &t);
    }
    // Round one: everyone, on the goal. Later rounds: only who was asked, and
    // what they were asked - by the coordinator or by a peer.
    let mut asks: Vec<Option<String>> = vec![Some(String::new()); total];
    let mut round = 0usize;
    loop {
        round += 1;
        {
            let mut t = lock(&shared);
            t["rounds"] = json!(round);
            publish(app, &t);
        }
        let latest = run_round(
            app,
            &shared,
            RoundSetup {
                team,
                members: &members,
                board: &board,
                goal,
                context,
                mode,
                base: &base,
                context_id: &format!("{context_root}-r{round}"),
                folder,
                available,
                cool: &cool,
                dead: &dead,
                assigned: &assigned,
                member_models: &member_models,
                kinds: &kinds,
                read_only,
            },
            round,
            &asks,
        );
        if CANCEL.load(Ordering::SeqCst) {
            break;
        }
        // Requests members addressed to each other this round are messages on
        // the channel, and part of what the coordinator weighs.
        let mut requests: Vec<(String, String, String)> = Vec::new();
        {
            let mut t = lock(&shared);
            for (i, text) in latest.iter().enumerate() {
                let Some(text) = text else { continue };
                for (to, ask) in peer_requests(&names[i], text, &names) {
                    push_message(&mut t, &names[i], &to, "request", &ask);
                    requests.push((names[i].clone(), to, ask));
                }
            }
            if !requests.is_empty() {
                publish(app, &t);
            }
        }
        if round >= max_rounds {
            break;
        }
        // -- coordinate: is the goal reached, and if not who works next --
        let snapshot = lock(&shared).clone();
        let verdict = coordinate(folder, goal, &snapshot, &names, &requests, available, mode);
        let mut t = lock(&shared);
        let (done, next) = match verdict {
            Ok((agent, v)) => {
                let summary = if v.summary.trim().is_empty() {
                    if v.done {
                        "Goal reached.".to_string()
                    } else {
                        "More work is needed.".to_string()
                    }
                } else {
                    v.summary.clone()
                };
                push_message(
                    &mut t,
                    agent,
                    "pipeline",
                    "review",
                    &format!("[Round {round}] {summary}"),
                );
                t["summary"] = json!(summary);
                (v.done, v.next)
            }
            Err(e) => {
                // No coordinator: stop with the round's work rather than guess.
                push_message(
                    &mut t,
                    "pipeline",
                    "pipeline",
                    "error",
                    &format!("Coordination failed - {e}"),
                );
                (true, Vec::new())
            }
        };
        if done {
            publish(app, &t);
            break;
        }
        // Next round's asks: the coordinator's, then peers' requests, by name.
        asks = vec![None; total];
        let mut add = |to: &str, from: &str, ask: &str| {
            let Some(i) = names.iter().position(|n| n.eq_ignore_ascii_case(to.trim())) else {
                return;
            };
            let line = format!("- ({from}) {}\n", ask.trim());
            asks[i].get_or_insert_with(String::new).push_str(&line);
        };
        for (to, ask) in &next {
            add(to, "coordinator", ask);
        }
        for (from, to, ask) in &requests {
            add(to, &format!("from {from}"), ask);
        }
        if asks.iter().all(Option::is_none) {
            publish(app, &t);
            break;
        }
        let who: Vec<&str> = asks
            .iter()
            .enumerate()
            .filter(|(_, a)| a.is_some())
            .map(|(i, _)| names[i].as_str())
            .collect();
        push_message(
            &mut t,
            "pipeline",
            "pipeline",
            "plan",
            &format!("Round {} - {}", round + 1, who.join(", ")),
        );
        publish(app, &t);
    }
    let task = lock(&shared).clone();

    if CANCEL.load(Ordering::SeqCst) {
        return finish(app, task, "cancelled", None);
    }
    let project_id = task["projectId"].as_str().unwrap_or("").to_string();
    commit_and_finish(app, task, folder, &project_id);
}

/// Everything one team round needs that does not change between rounds.
struct RoundSetup<'a> {
    team: &'a [Value],
    members: &'a [crate::a2a::Member],
    board: &'a str,
    goal: &'a str,
    context: &'a str,
    mode: &'a str,
    base: &'a str,
    context_id: &'a str,
    folder: &'a str,
    available: &'a [&'static str],
    cool: &'a [String],
    dead: &'a [String],
    assigned: &'a [Option<String>],
    member_models: &'a [Option<String>],
    kinds: &'a [String],
    read_only: bool,
}

/// One round: every member with an ask runs at once; returns each member's
/// reply for the round (`None` for members that sat this one out or failed).
fn run_round(
    app: &tauri::AppHandle,
    shared: &std::sync::Arc<Mutex<Value>>,
    s: RoundSetup<'_>,
    round: usize,
    asks: &[Option<String>],
) -> Vec<Option<String>> {
    let total = s.team.len();
    // What the team has done so far, for members starting a later round.
    let progress = if round > 1 {
        let t = lock(shared);
        team_progress(&t)
    } else {
        String::new()
    };
    let handles: Vec<Option<std::thread::JoinHandle<Option<String>>>> = (0..total)
        .map(|i| {
            let request = asks[i].as_deref()?;
            let app = app.clone();
            let shared = shared.clone();
            let folder = s.folder.to_string();
            let ask = team_prompt(
                &s.team[i],
                s.board,
                s.goal,
                s.context,
                total,
                s.mode,
                round,
                request,
                &progress,
            );
            let available: Vec<&'static str> = s.available.to_vec();
            let cool = s.cool.to_vec();
            let dead = s.dead.to_vec();
            let mine = s.assigned[i].clone();
            let my_model = s.member_models[i].clone();
            let kind = s.kinds[i].clone();
            let name = s.members[i].name.clone();
            let url = crate::a2a::card_url(&s.members[i], s.base);
            let remote = s.members[i].remote_url.is_some();
            let context_id = s.context_id.to_string();
            let read_only = s.read_only;
            // The other members' agents: failover steps around them first.
            let theirs: Vec<String> = s
                .assigned
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .filter_map(|(_, a)| a.clone())
                .collect();
            Some(std::thread::spawn(move || {
                {
                    let mut t = lock(&shared);
                    t["subtasks"][i]["status"] = json!("running");
                    publish(&app, &t);
                }
                // A remote agent runs on its own machine: one call, no failover.
                if remote {
                    let r = crate::a2a::send(&url, &context_id, &ask);
                    let mut t = lock(&shared);
                    return match r {
                        Ok(text) => {
                            finish_member(&app, &mut t, i, "remote", &ask, &text, round);
                            Some(text)
                        }
                        Err(e) => {
                            fail_member(&app, &mut t, i, &e);
                            None
                        }
                    };
                }
                let mut tried: Vec<String> = Vec::new();
                let mut last_err = String::new();
                // Assigned agent first, then fail over by kind. A2A identity stays.
                let next = |tried: &[String]| {
                    if tried.is_empty() {
                        if let Some(id) = mine.as_deref().and_then(crate::acp::agent) {
                            return Some(id.id);
                        }
                    }
                    pick_agent(&kind, &available, tried, &cool, &dead, &theirs)
                        .or_else(|| pick_agent(&kind, &available, tried, &cool, &dead, &[]))
                };
                while let Some(id) = next(&tried) {
                    if CANCEL.load(Ordering::SeqCst) {
                        last_err = crate::acp::CANCELLED.into();
                        break;
                    }
                    crate::a2a::assign_with(
                        &name,
                        id,
                        &folder,
                        my_model.as_deref(),
                        &kind,
                        read_only,
                    );
                    {
                        let mut t = lock(&shared);
                        t["subtasks"][i]["agent"] = json!(id);
                        // the member's turn streams to the chat as its step
                        crate::a2a::watch(
                            &name,
                            t["projectId"].as_str().unwrap_or(""),
                            &t["id"],
                            t["subtasks"][i]["id"].as_u64().unwrap_or(i as u64 + 1),
                        );
                        publish(&app, &t);
                    }
                    match crate::a2a::send(&url, &context_id, &ask) {
                        Ok(text) => {
                            record_success(id);
                            let mut t = lock(&shared);
                            finish_member(&app, &mut t, i, id, &ask, &text, round);
                            return Some(text);
                        }
                        Err(e) if crate::acp::is_cancel(&e) => {
                            last_err = e;
                            break;
                        }
                        Err(e) => {
                            let limit = record_failure(id, &e);
                            tried.push(id.to_string());
                            let mut t = lock(&shared);
                            log_attempt(
                                id,
                                t["subtasks"][i]["title"].as_str().unwrap_or(""),
                                &e,
                            );
                            if let Some(att) = t["subtasks"][i]["attempts"].as_array_mut() {
                                att.push(
                                    json!({ "agent": id, "error": e, "limit": limit, "at": now_ms() }),
                                );
                            }
                            publish(&app, &t);
                            last_err = e;
                        }
                    }
                }
                let mut t = lock(&shared);
                fail_member(&app, &mut t, i, &last_err);
                None
            }))
        })
        .collect();
    handles
        .into_iter()
        .map(|h| h.and_then(|h| h.join().ok().flatten()))
        .collect()
}

/// Each member's latest report, for a later round's prompt and the coordinator.
fn team_progress(task: &Value) -> String {
    let mut out = String::new();
    for st in task["subtasks"].as_array().into_iter().flatten() {
        let text = st["output"].as_str().unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        // Only the newest round of an accumulated report.
        let latest = text.rsplit(ROUND_SEP).next().unwrap_or(text);
        out.push_str(&format!(
            "### {}\n{}\n\n",
            st["title"].as_str().unwrap_or("Agent"),
            truncate_chars(latest.trim(), 2500)
        ));
    }
    out
}

/// Separator between rounds inside one member's accumulated report.
const ROUND_SEP: &str = "\n\n---\n\n";

/// `@Name: ask` lines a member wrote to a peer - the inter-agent request
/// protocol. Longest name first, so "@Frontend Developer" is not "@Frontend".
fn peer_requests(from: &str, text: &str, names: &[String]) -> Vec<(String, String)> {
    let mut by_len: Vec<&String> = names
        .iter()
        .filter(|n| !n.eq_ignore_ascii_case(from))
        .collect();
    by_len.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches(['-', '*', ' ']).trim();
        let Some(rest) = line.strip_prefix('@') else {
            continue;
        };
        let Some(name) = by_len.iter().find(|n| {
            rest.len() >= n.len()
                && rest[..n.len()].eq_ignore_ascii_case(n)
                && !rest[n.len()..].starts_with(|c: char| c.is_alphanumeric())
        }) else {
            continue;
        };
        let ask = rest[name.len()..]
            .trim_start_matches([':', '-', ' '])
            .trim();
        if !ask.is_empty() {
            out.push(((*name).clone(), ask.to_string()));
        }
    }
    out
}

/// What the coordinator decided after a round.
struct Verdict {
    done: bool,
    summary: String,
    /// `(member name, what they do next)`.
    next: Vec<(String, String)>,
}

/// Lenient parse of the coordinator's JSON. An answer that is not JSON is read
/// as "done" with the text as the summary - the team stops rather than loops.
fn parse_verdict(reply: &str) -> Verdict {
    let parsed = reply
        .find('{')
        .zip(reply.rfind('}'))
        .and_then(|(s, e)| serde_json::from_str::<Value>(&reply[s..=e]).ok());
    match parsed {
        Some(v) if v.is_object() => Verdict {
            done: v["done"].as_bool().unwrap_or(true),
            summary: v["summary"].as_str().unwrap_or("").trim().to_string(),
            next: v["next"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| {
                    let agent = n["agent"].as_str()?.trim();
                    let ask = n["ask"].as_str()?.trim();
                    (!agent.is_empty() && !ask.is_empty())
                        .then(|| (agent.to_string(), ask.to_string()))
                })
                .collect(),
        },
        _ => Verdict {
            done: true,
            summary: truncate_chars(reply.trim(), 600),
            next: Vec::new(),
        },
    }
}

/// Ask the best reviewing agent whether the team reached the goal, and if not
/// who does what next. Read-only: it checks the tree, it does not change it.
fn coordinate(
    folder: &str,
    goal: &str,
    task: &Value,
    names: &[String],
    requests: &[(String, String, String)],
    available: &[&str],
    mode: &str,
) -> Result<(&'static str, Verdict), String> {
    let reqs: String = requests
        .iter()
        .map(|(from, to, ask)| format!("- {from} → {to}: {ask}\n"))
        .collect();
    let ask = format!(
        "{COORDINATOR_ASK_HEAD} \
         Each member just reported on its round; the reports and the requests they addressed \
         to each other are below. Where it is cheap, check a claim against the repository \
         (git status, git diff --stat, run the tests) instead of trusting it - you may read \
         and run tests but must not change files.\n\
         {}\n\n\
         Decide whether the goal is reached. Reply with JSON only - no prose, no code fences:\n\
         {{\"done\": true|false, \"summary\": \"2-4 plain sentences for the user: what is done, \
         what is left or failing\", \"next\": [{{\"agent\": \"<exact member name>\", \"ask\": \
         \"<one specific instruction>\"}}]}}\n\
         List only members with concrete remaining work - a failing test goes to whoever owns \
         that code, a request goes to whom it was addressed. An empty \"next\" with done=false \
         stops the run anyway. Members: {}.\n\n\
         ## Goal\n{goal}\n\n## Reports this round\n{}\n{}",
        mode_brief(mode),
        names.join(", "),
        team_progress(task),
        if reqs.is_empty() {
            String::new()
        } else {
            format!("## Requests between members\n{reqs}")
        },
    );
    let mut tried: Vec<String> = Vec::new();
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    let mut last_err = String::new();
    while let Some(id) = pick_agent("review", available, &tried, &cool, &dead, &[]) {
        if CANCEL.load(Ordering::SeqCst) {
            return Err(crate::acp::CANCELLED.into());
        }
        // Step 0 is the coordinator's slot in the live view.
        crate::live::begin(task["projectId"].as_str().unwrap_or(""), &task["id"], 0, id);
        let verdict = crate::acp::prompt_agent_task_readonly(id, folder, &ask, "review", None);
        crate::live::end();
        match verdict {
            Ok(out) => {
                record_success(id);
                return Ok((id, parse_verdict(&out.text)));
            }
            Err(e) if crate::acp::is_cancel(&e) => return Err(e),
            Err(e) => {
                record_failure(id, &e);
                tried.push(id.to_string());
                last_err = e;
            }
        }
    }
    Err(if last_err.is_empty() {
        "no agent is available to coordinate".into()
    } else {
        last_err
    })
}

/// Write one failed attempt down verbatim. The badge truncates and the task is
/// gone on the next run, so the log is the only place the full text survives.
fn log_attempt(agent: &str, title: &str, err: &str) {
    crate::paths::log_line(&format!("attempt failed [{title}] on {agent}: {err}"));
}

/// ~4 characters per token, matching the estimate acp falls back to.
fn est_tokens(s: &str) -> u64 {
    s.chars().count().div_ceil(4) as u64
}

/// Record one member's answer and put it on the shared board. A later round's
/// report is appended under a round heading, so the whole thread is kept.
fn finish_member(
    app: &tauri::AppHandle,
    t: &mut Value,
    i: usize,
    agent: &str,
    ask: &str,
    text: &str,
    round: usize,
) {
    let title = t["subtasks"][i]["title"].as_str().unwrap_or("").to_string();
    t["subtasks"][i]["agent"] = json!(agent);
    t["subtasks"][i]["status"] = json!("done");
    let earlier = t["subtasks"][i]["output"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    t["subtasks"][i]["output"] = json!(if round > 1 && !earlier.is_empty() {
        format!("{earlier}{ROUND_SEP}#### Round {round}\n\n{text}")
    } else {
        text.to_string()
    });
    t["subtasks"][i]["round"] = json!(round);
    // A2A returns the reply, not CLI meters — estimate both sides from the text.
    let tin = t["subtasks"][i]["inputTokens"].as_u64().unwrap_or(0);
    let tout = t["subtasks"][i]["outputTokens"].as_u64().unwrap_or(0);
    t["subtasks"][i]["inputTokens"] = json!(tin + est_tokens(ask));
    t["subtasks"][i]["outputTokens"] = json!(tout + est_tokens(text));
    push_message(
        t,
        agent,
        "pipeline",
        "handoff",
        &format!("[{title}] {}", truncate_chars(text, HANDOFF_CHARS)),
    );
    publish(app, t);
}

fn fail_member(app: &tauri::AppHandle, t: &mut Value, i: usize, err: &str) {
    let title = t["subtasks"][i]["title"].as_str().unwrap_or("").to_string();
    t["subtasks"][i]["status"] = json!("failed");
    if !crate::acp::is_cancel(err) {
        push_message(
            t,
            "pipeline",
            "pipeline",
            "error",
            &format!("[{title}] every routed agent failed - {err}"),
        );
    }
    publish(app, t);
}

/// One member's ask: role, mode, the shared board, project context, then the
/// goal - and from round two, what the team did and what this member is asked.
#[allow(clippy::too_many_arguments)]
fn team_prompt(
    member: &Value,
    board: &str,
    goal: &str,
    context: &str,
    total: usize,
    mode: &str,
    round: usize,
    request: &str,
    progress: &str,
) -> String {
    let name = member["name"].as_str().unwrap_or("Agent");
    let role = member["description"].as_str().unwrap_or("");
    let context = if context.is_empty() {
        String::new()
    } else {
        format!("## Persistent project context (OpenViking)\n{context}\n\n")
    };
    // Brief is already second person — don't wrap it in "Your role:".
    if round <= 1 {
        format!(
            "You are {name}, {SUBTASK_ASK_MARK}.\n\n{role}\n\n{}\n\n\
             {total} agent(s) are working on this same goal AT THE SAME TIME as you. Do only the \
             part your role covers, and stay out of the others' files and areas so your work does \
             not collide with theirs. If the goal needs nothing from your role, say so in one line \
             instead of inventing work. If you need something from another member, end your reply \
             with one line per request in the form `@<member name>: <what you need>` - it is \
             delivered to them in the next round. Reply with a concrete, self-contained account \
             of what you did - the other agents and the user read it verbatim; lead with the \
             outcome, keep it short.\n\n\
             ## The team on this task\n{board}\n\
             {context}## Goal\n{goal}\n",
            mode_brief(mode),
        )
    } else {
        format!(
            "You are {name}, {SUBTASK_ASK_MARK}.\n\n{role}\n\n{}\n\n\
             This is round {round} of a team run on the same goal. Do only what is asked of you \
             below, in the area your role covers, and stay out of the other members' files. If \
             you need something from another member, end your reply with `@<member name>: \
             <what you need>`. Reply with a concrete account of what you did this round - lead \
             with the outcome, keep it short.\n\n\
             ## Asked of you this round\n{request}\n\
             ## The team on this task\n{board}\n\
             ## What the team has done so far\n{progress}\n\
             {context}## Goal\n{goal}\n",
            mode_brief(mode),
        )
    }
}

fn finish(app: &tauri::AppHandle, mut task: Value, phase: &str, error: Option<String>) {
    task["phase"] = json!(phase);
    task["finishedAt"] = json!(now_ms());
    if let Some(e) = error {
        task["error"] = json!(e);
    }
    if let (Some(project_id), Some(id)) = (
        task["projectId"].as_str(),
        task["promptId"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok()),
    ) {
        if let Ok(conn) = crate::db::open() {
            let _ = crate::track::settle_prompt(&conn, project_id, id);
            let (tokens, model) = run_tokens(&task);
            if !tokens.is_empty() {
                let _ = crate::db::set_usage(&conn, id, &tokens, model.as_deref());
            }
        }
    }
    // Stopped and crashed runs still belong in the chat list, so New chat is
    // what leaves them, not the stop itself.
    if let Some(project_id) = task["projectId"].as_str() {
        if let Err(e) = viking_commit(&task) {
            push_message(
                &mut task,
                "pipeline",
                "openviking",
                "error",
                &format!("Couldn't persist context: {e}"),
            );
        } else {
            crate::commands::scan::mark_dirty(project_id);
        }
    }
    publish(app, &task);
}

/// A run's tokens - the planner's plus every sub-task's - and the agent that
/// wrote the most of them, for the goal's Usage tally.
fn run_tokens(task: &Value) -> (crate::usage::Tokens, Option<String>) {
    let n = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0);
    let mut t = crate::usage::Tokens::default();
    let mut by_agent: std::collections::HashMap<String, u64> = Default::default();
    let mut take = |agent: Option<&str>, input: u64, output: u64| {
        if input + output == 0 {
            return;
        }
        t.input += input;
        t.output += output;
        t.requests += 1;
        if let Some(a) = agent.filter(|a| !a.is_empty() && *a != "pipeline") {
            *by_agent.entry(a.to_string()).or_default() += output.max(1);
        }
    };
    take(
        task["planner"].as_str(),
        n(task, "plannerInputTokens"),
        n(task, "plannerOutputTokens"),
    );
    for st in task["subtasks"].as_array().into_iter().flatten() {
        take(
            st["agent"].as_str(),
            n(st, "inputTokens"),
            n(st, "outputTokens"),
        );
    }
    let model = by_agent
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(a, _)| a);
    (t, model)
}

fn push_message(task: &mut Value, from: &str, to: &str, kind: &str, text: &str) {
    if let Some(arr) = task["messages"].as_array_mut() {
        arr.push(json!({ "from": from, "to": to, "kind": kind, "text": text, "at": now_ms() }));
    }
}

/// Who gets the handoff after sub-task `i` - the next pending sub-task's agent.
fn next_agent_of(task: &Value, i: usize) -> Option<&str> {
    task["subtasks"].as_array()?.get(i + 1)?["agent"].as_str()
}

/// Best connected agent for `kind`, with the sub-task text steering the
/// Automatic pick towards the right size of model.
fn pick_agent(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
) -> Option<&'static str> {
    pick_agent_for(kind, "", available, tried, cooling, exhausted, used)
}

#[allow(clippy::too_many_arguments)]
fn pick_agent_for(
    kind: &str,
    text: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
) -> Option<&'static str> {
    pick_ranked(
        kind,
        available,
        tried,
        cooling,
        exhausted,
        used,
        preferred_agent(kind),
        pinned_from(&agent_mode(), kind),
        failover_on(),
        test_on(),
        &crate::gateway::headroom,
        &crate::gateway::recent_share,
        crate::router::complexity(kind, text),
    )
}

/// [`pick_ranked`] with no quota data and a normal-sized task - the pure core.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn pick_from_route(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
    preferred: Option<&'static str>,
    pinned: bool,
    failover: bool,
    tests: bool,
) -> Option<&'static str> {
    pick_ranked(
        kind,
        available,
        tried,
        cooling,
        exhausted,
        used,
        preferred,
        pinned,
        failover,
        tests,
        &|_| None,
        &|_| None,
        2,
    )
}

/// Rank the connected agents for one sub-task.
///
/// A pinned agent (named on the Agent page for this stage) runs every sub-task
/// of the stage, failing over along the kind's table only when it cannot.
/// Otherwise - Automatic - every candidate is scored (see `router::score`) on
/// fit for the kind, quota headroom, cost, the user's OpenPrompt preference and
/// whether it already carried work this run; the best score wins. Exhausted
/// quota is a hard skip; cooling is a penalty, so a lone cooling agent still runs.
// Every argument is a distinct filter on the same choice; a params struct would
// only move the list somewhere else.
#[allow(clippy::too_many_arguments)]
fn pick_ranked(
    kind: &str,
    available: &[&str],
    tried: &[String],
    cooling: &[String],
    exhausted: &[String],
    used: &[String],
    preferred: Option<&'static str>,
    pinned: bool,
    failover: bool,
    tests: bool,
    headroom: &dyn Fn(&str) -> Option<f64>,
    share: &dyn Fn(&str) -> Option<f64>,
    complexity: u8,
) -> Option<&'static str> {
    if kind == "test" && !tests {
        return None;
    }
    let table = route(kind);
    // Everyone connected and not over quota, preferred first then table order -
    // the order ties fall back on.
    let mut order: Vec<&'static str> = Vec::new();
    if let Some(p) = preferred {
        order.push(p);
    }
    for id in table {
        if !order.contains(id) {
            order.push(*id);
        }
    }
    let pool: Vec<&'static str> = order
        .iter()
        .filter(|id| available.contains(*id) && !exhausted.iter().any(|e| e == **id))
        .copied()
        .collect();
    let not_tried = |id: &str| !tried.iter().any(|t| t == id);

    if pinned {
        if let Some(p) = preferred.filter(|p| pool.contains(p)) {
            if not_tried(p) {
                return Some(p);
            }
        }
        // The named agent cannot run this: failover walks the table, or stops.
        if !failover {
            return None;
        }
        let is_cooling = |id: &str| cooling.iter().any(|c| c == id);
        return pool
            .iter()
            .copied()
            .filter(|id| not_tried(id))
            .find(|id| !is_cooling(id))
            .or_else(|| pool.iter().copied().find(|id| not_tried(id)));
    }

    let mut ranked: Vec<(&'static str, i32)> = pool
        .iter()
        .map(|id| {
            let c = crate::router::Candidate {
                // The hosted agent sits last in every table for cost, which the
                // score prices separately - so it ranks as a middling fit here.
                route_pos: if crate::acp::is_hosted(id) {
                    None
                } else {
                    table.iter().position(|r| r == id)
                },
                headroom: headroom(id),
                metered: crate::acp::is_hosted(id),
                preferred: preferred == Some(*id),
                used: used.iter().filter(|u| u == id).count(),
                share: share(id),
                peers: pool.len(),
                cooling: cooling.iter().any(|c| c == *id),
            };
            (*id, crate::router::score(&c, complexity))
        })
        .collect();
    // Stable sort: equal scores keep preferred-then-table order.
    ranked.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    if !failover {
        // Failover off: the best choice or nothing - never a second agent.
        return ranked.first().map(|(id, _)| *id).filter(|id| not_tried(id));
    }
    ranked.iter().map(|(id, _)| *id).find(|id| not_tried(id))
}

/// The model a sub-task should run on, when there is a reason to name one.
///
/// A model the user pinned always stands: on a CLI it is the binding's model, on
/// the hosted agent it is the `openprompt:<model>` half of the Plan/Build/Test
/// pick. Otherwise Automatic reads the ask - how hard, what kind - and picks
/// from what the agent offers. The hosted agent is metered per token, so its
/// pick is the cheapest Bedrock model that fits (`pick_model_thrifty`); a CLI
/// keeps its own default when nothing of the right tier is offered.
fn auto_model(agent_id: &str, kind: &str, text: &str) -> Option<String> {
    let complexity = crate::router::complexity(kind, text);
    if crate::acp::is_hosted(agent_id) {
        if let Some(pinned) = agent_mode()[role_key(kind)].as_str().and_then(stored_model) {
            return Some(pinned.to_string());
        }
        return crate::router::pick_model_thrifty(&crate::openprompt_agent::models(), complexity);
    }
    if crate::acp::bound_model(agent_id).is_some() {
        return None;
    }
    crate::router::pick_model(&crate::acp::offered_models(agent_id), complexity)
}

/// Ask the planning agent to decompose the goal, the way `mode` needs it.
/// `task` is the run being planned - the live view streams the planner's
/// reading of the repo as its step 0.
fn plan(
    task: &Value,
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&str],
    mode: &str,
) -> Result<(&'static str, Vec<Value>, u64, u64, String), String> {
    let decompose = if mode == "test" {
        "This run VERIFIES the task, it does not build it. Break the verification into 1-4 \
         minimal, ordered sub-tasks of kind \"test\" (run the existing tests and build, write \
         the tests the task still lacks, check behaviour) or \"review\" (read the code for \
         defects against the task). Plan no feature work and no refactoring."
            .to_string()
    } else {
        format!(
            "Then break the task into 1-5 minimal, ordered sub-tasks. For each pick the kind that \
             fits best: \"reasoning\" (analysis, design), \"code\" (edits, implementation), \
             {} \"review\" (checking work), \"docs\" (writing prose), \
             \"research\" (looking things up).",
            if test_on() {
                "\"test\" (verification),"
            } else {
                "Do not include test sub-tasks."
            },
        )
    };
    let ask = format!(
        "{PLAN_ASK_HEAD} where Claude, Codex, Cursor and \
         Antigravity collaborate on one task.\n\
         First read the repo you are in to establish what is *already implemented* - the \
         context below records what was asked before, not what landed, and a previous task \
         may have been planned, blocked or reverted. If the task says \"next\", \"continue\" \
         or refers to a list (a roadmap, a doc, a checklist), open that list, check each item \
         against the actual code, and plan the first item that is genuinely not done yet. \
         Never re-plan work the code already contains. If the chat's earlier turn produced a \
         plan, the sub-tasks are that plan's steps.\n\
         {decompose}\n\
         Name the concrete target in each title and instruction (file, function, list item), \
         so the executing agent doesn't have to guess which item you meant. Keep titles under \
         eight words.\n\
         Reply with the plan in at most five short lines (what is already there, what will \
         change and where), then the JSON array on its own - no code fences:\n\
         [{{\"title\":\"…\",\"kind\":\"…\",\"instruction\":\"…\"}}]\n\n\
         {}\
         Task: {goal}",
        if context.is_empty() {
            String::new()
        } else {
            format!("## Persistent context (OpenViking)\n{context}\n\n")
        }
    );
    let mut tried: Vec<String> = Vec::new();
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    while let Some(id) = pick_agent_for("plan", goal, available, &tried, &cool, &dead, &[]) {
        crate::live::begin(task["projectId"].as_str().unwrap_or(""), &task["id"], 0, id);
        let reply = crate::acp::prompt_agent_plan(id, folder, &ask);
        crate::live::end();
        match reply {
            Ok(reply) => {
                record_success(id);
                if let Some(list) = parse_plan(&reply.text) {
                    return Ok((
                        id,
                        coerce_kinds(list, mode),
                        reply.input_tokens,
                        reply.output_tokens,
                        plan_prose(&reply.text),
                    ));
                }
                // an answer that isn't a plan: run the goal as one sub-task
                return Ok((
                    id,
                    vec![json!({
                        "title": first_line(goal),
                        "kind": if mode == "test" { "test" } else { kind_of(goal) },
                        "instruction": goal,
                    })],
                    reply.input_tokens,
                    reply.output_tokens,
                    truncate_chars(reply.text.trim(), 1500),
                ));
            }
            Err(e) => {
                let limit = record_failure(id, &e);
                tried.push(id.to_string());
                if !limit && tried.len() >= available.len() {
                    return Err(format!("Planning failed: {e}"));
                }
            }
        }
    }
    Err("Planning failed: every available agent is out of quota.".into())
}

/// Hold the plan to the mode: a Test run only verifies, whatever the planner
/// called a step, so anything that is not a review becomes a test.
fn coerce_kinds(list: Vec<Value>, mode: &str) -> Vec<Value> {
    if mode != "test" {
        return list;
    }
    list.into_iter()
        .map(|mut st| {
            if st["kind"] != "review" {
                st["kind"] = json!("test");
            }
            st
        })
        .collect()
}

/// The planner's words ahead of its JSON array: the plan the Plan stage shows.
fn plan_prose(reply: &str) -> String {
    let head = reply.find('[').map_or(reply, |i| &reply[..i]);
    let head = head
        .trim()
        .trim_end_matches("```json")
        .trim_end_matches("```")
        .trim();
    truncate_chars(head, 1500)
}

/// Pull the JSON array from a reply that may be wrapped in prose or fences.
fn parse_plan(reply: &str) -> Option<Vec<Value>> {
    let start = reply.find('[')?;
    let end = reply.rfind(']')?;
    let list: Vec<Value> = serde_json::from_str(&reply[start..=end]).ok()?;
    let list: Vec<Value> = list
        .into_iter()
        .filter(|v| v["instruction"].as_str().or(v["title"].as_str()).is_some())
        .take(5)
        .collect();
    (!list.is_empty()).then_some(list)
}

/// Run sub-task `i`, failing over along its route.
fn execute(
    app: &tauri::AppHandle,
    task: &mut Value,
    i: usize,
    folder: &str,
    goal: &str,
    context: &str,
    available: &[&str],
) -> Result<(&'static str, String, u64, u64), String> {
    let kind = task["subtasks"][i]["kind"]
        .as_str()
        .unwrap_or("code")
        .to_string();
    let instruction = task["subtasks"][i]["instruction"]
        .as_str()
        .unwrap_or(goal)
        .to_string();
    // Plan mode reads; nothing in the run may edit.
    let read_only = task["mode"] == "plan";
    let mut tried: Vec<String> = Vec::new();
    let mut last_err = String::new();
    // Agents already used this run (spread work; failover ignores this).
    let used = agents_used(task, i);
    let cool = crate::gateway::cooling();
    let dead = crate::gateway::exhausted();
    while let Some(id) = pick_agent_for(&kind, &instruction, available, &tried, &cool, &dead, &used)
    {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        let ask = subtask_prompt(task, i, id, goal, context);
        // Automatic sizes the model to the step; a pinned model is left alone.
        let model = auto_model(id, &kind, &instruction);
        task["subtasks"][i]["agent"] = json!(id);
        task["subtasks"][i]["model"] = json!(model);
        publish(app, task);
        // Stream this step - text, tools, files - to the chat while it runs.
        crate::live::begin(
            task["projectId"].as_str().unwrap_or(""),
            &task["id"],
            task["subtasks"][i]["id"].as_u64().unwrap_or(i as u64 + 1),
            id,
        );
        // Task-sized budget; answer-sized prompt_agent would kill at 120s.
        let result = if read_only {
            crate::acp::prompt_agent_task_readonly(id, folder, &ask, &kind, model.as_deref())
        } else {
            crate::acp::prompt_agent_task_on(id, folder, &ask, &kind, model.as_deref())
        };
        crate::live::end();
        match result {
            Ok(out) => {
                record_success(id);
                return Ok((id, out.text, out.input_tokens, out.output_tokens));
            }
            Err(e) if crate::acp::is_cancel(&e) => return Err(e),
            Err(e) => {
                let limit = record_failure(id, &e);
                tried.push(id.to_string());
                let title = task["subtasks"][i]["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
                log_attempt(id, &title, &e);
                if let Some(att) = task["subtasks"][i]["attempts"].as_array_mut() {
                    att.push(json!({ "agent": id, "error": e, "limit": limit, "at": now_ms() }));
                }
                // failover: ignore `used` so the next healthy agent is free to take over
                if let Some(next) = pick_agent(&kind, available, &tried, &cool, &dead, &[]) {
                    push_message(
                        task,
                        id,
                        next,
                        "failover",
                        &if limit {
                            format!(
                                "[{title}] {id} hit its usage limit - continuing on {next} \
                                 with the full context. Nothing was lost."
                            )
                        } else {
                            format!("[{title}] {id} failed ({e}) - retrying on {next}.")
                        },
                    );
                    publish(app, task);
                }
                last_err = e;
            }
        }
    }
    Err(if last_err.is_empty() {
        "No agent is available for this sub-task.".into()
    } else {
        last_err
    })
}

/// Agents already assigned to earlier sub-tasks (done or still running), used
fn agents_used(task: &Value, skip: usize) -> Vec<String> {
    task["subtasks"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(i, st)| {
            *i != skip
                && matches!(
                    st["status"].as_str(),
                    Some("done") | Some("running") | Some("pending")
                )
        })
        .filter_map(|(_, st)| st["agent"].as_str().map(str::to_string))
        .collect()
}

/// Executor prompt: context, goal, prior handoffs, then this instruction.
fn subtask_prompt(task: &Value, i: usize, agent_id: &str, goal: &str, context: &str) -> String {
    let label = crate::acp::agent(agent_id)
        .map(|a| a.label)
        .unwrap_or(agent_id);
    let st = &task["subtasks"][i];
    let mut messages = String::new();
    for m in task["messages"].as_array().into_iter().flatten() {
        if m["kind"] == "handoff" || m["kind"] == "failover" {
            messages.push_str(&format!(
                "[{} → {}] {}\n\n",
                m["from"].as_str().unwrap_or("-"),
                m["to"].as_str().unwrap_or("-"),
                m["text"].as_str().unwrap_or("")
            ));
        }
    }
    let mode = task["mode"].as_str().unwrap_or("build");
    format!(
        "You are {label}, {SUBTASK_ASK_MARK}. Earlier sub-tasks were done by other \
         agents; their handoff messages are below. Do ONLY your sub-task, then reply with your \
         result. Be concrete and self-contained - the next agent sees your reply verbatim, and \
         so does the user: lead with the outcome, keep it short, no preamble.\n\n\
         {}\n\n\
         {}## Overall goal\n{goal}\n\n\
         {}## Your sub-task ({} of {}, kind: {})\n{}\n",
        mode_brief(mode),
        if context.is_empty() {
            String::new()
        } else {
            format!("## Persistent project context (OpenViking)\n{context}\n\n")
        },
        if messages.is_empty() {
            String::new()
        } else {
            format!("## Agent-to-agent messages so far\n{messages}")
        },
        i + 1,
        task["subtasks"].as_array().map(Vec::len).unwrap_or(0),
        st["kind"].as_str().unwrap_or("code"),
        st["instruction"].as_str().unwrap_or(goal),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(
        kind: &str,
        available: &[&str],
        tried: &[String],
        cooling: &[String],
        exhausted: &[String],
        used: &[String],
    ) -> Option<&'static str> {
        pick_from_route(
            kind, available, tried, cooling, exhausted, used, None, false, true, true,
        )
    }

    /// The message says which stages it runs through.
    #[test]
    fn stages_from_goal() {
        let plan = vec!["plan"];
        let test = vec!["test"];
        let build = vec!["build"];
        let pb = vec!["plan", "build"];
        let pbt = vec!["plan", "build", "test"];
        for (goal, want) in [
            ("plan the migration to postgres", &plan),
            ("Outline how you'd split the auth module", &plan),
            ("how should we structure the api layer?", &plan),
            (
                "design a schema for teams, don't change anything yet",
                &plan,
            ),
            (
                "add caching to the api - no code changes, just a plan",
                &plan,
            ),
            ("run the tests", &test),
            ("test the login flow", &test),
            ("check that the build passes on main", &test),
            ("verify the export works with an empty project", &test),
            ("cargo test", &test),
            ("go ahead", &build),
            ("ok do it", &build),
            ("fix typo in README", &build),
            ("rename foo to bar in store.ts", &build),
            ("remove the unused import", &build),
            ("bump tauri to 2.1", &build),
            ("fix the failing tests", &vec!["build", "test"]),
            ("add a login page", &pb),
            ("add caching to the api", &pb),
            ("plan and build the login page", &pb),
            ("fix the flaky upload and add a retry", &pb),
            ("add a login page and make sure it works", &pbt),
            ("implement retries with tests", &pbt),
            ("check if the api returns 500 on empty body and fix it", &pb),
            (
                "we need a settings page where the user can pick a theme, a default agent and a \
                 folder, persisted to the store, with the sidebar reflecting the theme change \
                 right away and the agent pane using the default",
                &pbt,
            ),
        ] {
            assert_eq!(&infer_stages(goal), want, "{goal:?}");
        }
    }

    /// Small talk and questions are chat; anything asking for work is a task.
    #[test]
    fn chat_or_task() {
        for chat in [
            "hi",
            "Hi!",
            "hello there",
            "hey, how are you?",
            "thanks a lot!",
            "ok",
            "cool, nice work",
            "what can you do?",
            "who are you",
            "how does the enhance flow work?",
            "what does this repo do?",
            "why is the build failing?",
            "explain how routing works",
            "can you explain the pipeline?",
            "is the login page done?",
            "how do I run the tests?",
            "does this make sense?",
            "help",
            "one sec",
            "...",
        ] {
            assert!(is_chat(chat), "should be chat: {chat:?}");
        }
        for task in [
            "add a login page",
            "hi, add a button to the header",
            "can you add a login page?",
            "please fix the failing build",
            "fix the failing build",
            "write tests for auth",
            "refactor `agents.rs` into modules",
            "update src/store.ts to export the new type",
            "go ahead",
            "ok go ahead and build it",
            "continue",
            "next",
            "yes build it",
            "help me fix the build",
            "@QA run the e2e suite",
            "test the login flow",
            "explain and then fix the bug in the router",
            "Implement the roadmap item about tray theming, then run the test suite \
             and report which tests were added and what changed in the app shell.",
        ] {
            assert!(!is_chat(task), "should be task: {task:?}");
        }
    }

    /// @mentions: token boundaries, case-insensitive, longest name wins.
    #[test]
    fn mention_matching() {
        let roster = vec![
            json!({ "name": "Frontend Developer", "description": "UI" }),
            json!({ "name": "Frontend", "description": "also UI" }),
            json!({ "name": "QA", "description": "tests" }),
        ];
        let names = |g: &str| -> Vec<String> {
            mentioned(g, &roster)
                .iter()
                .map(|a| a["name"].as_str().unwrap().to_string())
                .collect()
        };
        // longest name wins; the shorter one inside it is the same @ token
        assert_eq!(
            names("@Frontend Developer add a button"),
            ["Frontend Developer"]
        );
        assert_eq!(names("@frontend only"), ["Frontend"]);
        // both, when genuinely two tokens
        let mut both = names("@QA and @Frontend Developer ship it");
        both.sort();
        assert_eq!(both, ["Frontend Developer", "QA"]);
        // not a mention
        assert!(names("email bob@qa about it").is_empty());
        assert!(names("@QAX is not QA").is_empty());
        assert!(names("just build the thing").is_empty());

        // Two-word name alone: `@Frontend` and extra spaces still resolve to it.
        let two_word = vec![json!({ "name": "Frontend Developer", "description": "UI" })];
        let two = |g: &str| -> Vec<String> {
            mentioned(g, &two_word)
                .iter()
                .map(|a| a["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(
            two("@Frontend Developer add a button"),
            ["Frontend Developer"]
        );
        assert_eq!(
            two("@Frontend  Developer add a button"),
            ["Frontend Developer"]
        );
        assert_eq!(two("@frontend please"), ["Frontend Developer"]);
        assert!(two("email frontend@dev about it").is_empty());
    }

    /// Every kind has a failover chain; pick skips already-tried agents.
    #[test]
    fn routing_and_failover_order() {
        assert_eq!(route("code")[0], "cursor");
        assert_eq!(route("code")[1], "antigravity"); // Gemini before Claude when Cursor fails
        assert_eq!(route("test")[0], "antigravity");
        assert_eq!(route("reasoning")[0], "claude");
        assert_eq!(route("docs")[0], "antigravity");
        assert_eq!(route("unknown-kind")[0], "claude");
        for (kind, r) in ROUTES {
            assert_eq!(
                r.len(),
                crate::acp::AGENTS.len(),
                "{kind} routes every agent"
            );
            // Hosted agent is last resort; a local CLI is free.
            assert_eq!(
                r[r.len() - 1],
                "openprompt",
                "{kind} must prefer local CLIs"
            );
        }
        // …and with no CLI connected at all, it is still a complete roster.
        assert_eq!(
            pick("code", &["openprompt"], &[], &[], &[], &[]),
            Some("openprompt")
        );

        let avail = ["claude", "codex", "cursor", "antigravity"];
        let none: &[String] = &[];
        assert_eq!(pick("code", &avail, &[], none, none, none), Some("cursor"));
        assert_eq!(
            pick("code", &avail, &["cursor".into()], none, none, none),
            Some("antigravity")
        );
        assert_eq!(
            pick(
                "code",
                &avail,
                &["cursor".into(), "antigravity".into()],
                none,
                none,
                none
            ),
            Some("codex")
        );
        assert_eq!(
            pick(
                "code",
                &avail,
                &[
                    "cursor".into(),
                    "antigravity".into(),
                    "codex".into(),
                    "claude".into()
                ],
                none,
                none,
                none
            ),
            None
        );
        assert_eq!(
            pick("code", &["antigravity"], &[], none, none, none),
            Some("antigravity")
        );
    }

    /// Build pick wins; failover-off refuses to switch; Test off skips that kind.
    #[test]
    fn preferred_and_failover_follow_agent_page() {
        let avail = ["claude", "codex", "cursor", "antigravity"];
        let none: &[String] = &[];
        assert_eq!(
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                none,
                none,
                Some("claude"),
                true,
                true,
                true
            ),
            Some("claude")
        );
        assert_eq!(
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                none,
                none,
                Some("claude"),
                true,
                false,
                true
            ),
            Some("claude")
        );
        assert_eq!(
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                &["claude".into()],
                none,
                Some("claude"),
                true,
                false,
                true
            ),
            None
        );
        assert_eq!(
            pick_from_route("test", &avail, none, none, none, none, None, false, true, false),
            None
        );
    }

    /// The reported bug: every message opened a new chat. A follow-up now joins
    /// the thread, and the thread keeps its first goal as the title.
    #[test]
    fn a_follow_up_becomes_a_second_turn_of_the_same_thread() {
        let first = json!({
            "id": 100, "projectId": "p1", "folder": "/code", "goal": "add a button",
            "phase": "done", "startedAt": 100, "subtasks": [], "messages": [],
        });
        // What `run` carries forward when the live slot holds a finished chat.
        let second = json!({
            "id": 100, "history": turns(&first), "projectId": "p1", "folder": "/code",
            "goal": "now make it blue", "phase": "done", "startedAt": 200,
            "subtasks": [], "messages": [],
        });

        let all = turns(&second);
        assert_eq!(all.len(), 2, "both turns are in the thread");
        assert!(
            all[1]["history"].is_null(),
            "a turn does not nest the thread"
        );

        let body: String = all
            .iter()
            .enumerate()
            .map(|(i, t)| turn_markdown(t, i))
            .collect();
        assert_eq!(
            task_goal(&body),
            "add a button",
            "the thread keeps its title"
        );
        assert!(
            body.contains("now make it blue"),
            "the follow-up is transcribed"
        );
    }

    /// The reported bug: Build was set to one agent, and the second sub-task ran
    /// on another - the roster spread rotated past the agent the user named.
    #[test]
    fn a_named_agent_runs_every_sub_task_of_its_stage() {
        let avail = ["claude", "codex", "cursor"];
        let none: &[String] = &[];
        let ran_already = vec!["claude".to_string()];
        let pick = |used: &[String], pinned: bool| {
            pick_from_route(
                "code",
                &avail,
                none,
                none,
                none,
                used,
                Some("claude"),
                pinned,
                true,
                true,
            )
        };

        assert_eq!(pick(none, true), Some("claude"), "first sub-task");
        assert_eq!(pick(&ran_already, true), Some("claude"), "and the next one");
        // Automatic still spreads: nothing was named, so sharing the work is fine.
        assert_ne!(pick(&ran_already, false), Some("claude"));
        assert!(pinned_from(&json!({ "build": "claude" }), "code"));
        assert!(!pinned_from(&json!({ "preferOpenPrompt": true }), "code"));
    }

    /// The reported bug: picking a model while a task ran moved the sub-tasks
    /// still to come onto it, metered ones included.
    #[test]
    fn a_running_pipeline_keeps_the_models_it_started_with() {
        let automatic = json!({});
        let hosted = json!({ "build": "openprompt:claude-sonnet-4-6" });
        // Nothing held: whatever the store says, which is the between-runs case.
        hold_mode(None);
        assert_eq!(preferred_from(&automatic, "code", false), None);

        hold_mode(Some(automatic));
        // The Agent page writes the new pick to the store mid-run...
        let picked_mid_run = preferred_from(&agent_mode(), "code", false);
        assert_eq!(picked_mid_run, None, "the run still routes by its snapshot");

        hold_mode(Some(hosted));
        assert_eq!(
            preferred_from(&agent_mode(), "code", false),
            Some(crate::openprompt_agent::AGENT_ID),
            "the next run picks the change up"
        );
        hold_mode(None);
    }

    /// The chat ask, as sent, is dropped by the capture - with or without context.
    #[test]
    fn chat_ask_is_not_captured() {
        for ctx in ["", "# Saved context: TestRepo"] {
            let ask = chat_prompt("cursor", "/Users/me/TestRepo", "hi", ctx);
            let line = json!({ "role": "user", "message": { "content": ask } });
            assert!(crate::capture::parse::extract_prompt("cursor", &line).is_none());
        }
    }

    /// Renames persist per thread, and clearing one leaves the others alone.
    #[test]
    fn chat_titles_round_trip() {
        let dir = std::env::temp_dir().join(format!("op-titles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        assert!(read_titles(&dir).is_empty());
        write_title(&dir, 1, Some("Login work")).unwrap();
        write_title(&dir, 2, Some("Docs")).unwrap();
        write_title(&dir, 1, Some("Auth flow")).unwrap();
        let titles = read_titles(&dir);
        assert_eq!(titles["1"], "Auth flow");
        assert_eq!(titles["2"], "Docs");

        write_title(&dir, 2, None).unwrap();
        assert!(read_titles(&dir).get("2").is_none());
        write_title(&dir, 1, None).unwrap();
        assert!(!dir.join(TITLES_FILE).exists(), "no names, no file");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_title_is_one_trimmed_line() {
        assert_eq!(
            clean_title("  Fix\n the   login "),
            Some("Fix the login".into())
        );
        assert_eq!(clean_title(" \t\n "), None);
        assert_eq!(
            clean_title(&"x".repeat(500)).unwrap().chars().count(),
            TITLE_MAX_CHARS
        );
    }

    /// New chat, another project, or a run still going: none of those continue.
    #[test]
    fn only_this_projects_finished_chat_is_continued() {
        let set = |v: Option<Value>| *TASK.lock().unwrap_or_else(|e| e.into_inner()) = v;
        let task = |project: &str, folder: &str, phase: &str| json!({ "id": 1, "projectId": project, "folder": folder, "phase": phase });

        set(Some(task("p1", "/code", "done")));
        assert!(continuing("p1", "/code").is_some());
        assert!(continuing("p2", "/code").is_none(), "another project");
        assert!(continuing("p1", "/other").is_none(), "another folder");

        set(Some(task("p1", "/code", "running")));
        assert!(continuing("p1", "/code").is_none(), "still running");

        set(None); // what New chat leaves behind
        assert!(continuing("p1", "/code").is_none());
    }

    /// Automatic mode reads the prompt (and team role) instead of always using `code`.
    #[test]
    fn automatic_kind_follows_the_prompt() {
        assert_eq!(kind_of("add a login form with Tailwind"), "code");
        assert_eq!(kind_of("write tests for the login form"), "test");
        assert_eq!(kind_of("update the README with setup steps"), "docs");
        assert_eq!(kind_of("review the auth change"), "review");
        assert_eq!(kind_of("research compare options for queues"), "research");
        assert_eq!(kind_of("architect the billing service"), "reasoning");
        assert_eq!(
            member_kind("QA", "You test the API.", "build a calculator"),
            "test"
        );
        assert_eq!(
            member_kind("Frontend", "You own the UI.", "build a calculator"),
            "code"
        );
        assert_eq!(
            member_kind("Reviewer", "You review PRs.", "build a calculator"),
            "review"
        );
    }

    /// Prioritize OpenPrompt prefers hosted; an explicit Build pick wins.
    #[test]
    fn prefer_openprompt_when_automatic() {
        assert_eq!(preferred_from(&json!({}), "code", true), Some("openprompt"));
        assert_eq!(
            preferred_from(&json!({ "preferOpenPrompt": false }), "code", true),
            None
        );
        assert_eq!(preferred_from(&json!({}), "code", false), None);
        assert_eq!(
            preferred_from(&json!({ "build": "claude" }), "code", true),
            Some("claude")
        );
        assert_eq!(
            preferred_from(
                &json!({ "build": "openprompt:claude-sonnet-4-6" }),
                "code",
                true
            ),
            Some("openprompt")
        );
        assert_eq!(
            preferred_from(
                &json!({ "testAgent": "openprompt:qwen3-coder" }),
                "test",
                true
            ),
            Some("openprompt")
        );
    }

    /// A team agent carries its own model the way an agent definition names one
    /// in front matter: `agent`, `agent:model`, or nothing at all.
    #[test]
    fn a_team_agent_can_name_its_own_agent_and_model() {
        // Agent only, agent + model, and the model half on its own.
        assert_eq!(stored_agent_id("claude"), Some("claude"));
        assert_eq!(stored_model("claude"), None, "no colon names no model");

        assert_eq!(stored_agent_id("claude:opus"), Some("claude"));
        assert_eq!(stored_model("claude:opus"), Some("opus"));

        assert_eq!(
            stored_agent_id("openprompt:qwen3-coder"),
            Some("openprompt")
        );
        assert_eq!(stored_model("openprompt:qwen3-coder"), Some("qwen3-coder"));

        // Nothing chosen leaves the pipeline in charge, which is what every
        // member did before they could carry one.
        assert_eq!(stored_agent_id(""), None);
        assert_eq!(stored_model(""), None);
        assert_eq!(stored_model("claude:"), None, "a bare colon is not a model");
        assert_eq!(stored_model("claude:  "), None);

        // And a named agent has to resolve to a real row, or it is ignored.
        assert!(crate::acp::agent("claude").is_some());
        assert!(crate::acp::agent("nope").is_none());
    }

    /// Plan is its own stage: unset means Automatic, never "same as Build".
    #[test]
    fn plan_is_automatic_until_it_is_given_an_agent() {
        // No planner chosen: Automatic, i.e. the hosted-first rule - and
        // explicitly *not* whatever Build happens to be set to.
        assert_eq!(preferred_from(&json!({}), "plan", true), Some("openprompt"));
        assert_eq!(preferred_from(&json!({}), "plan", false), None);
        assert_eq!(
            preferred_from(&json!({ "preferOpenPrompt": false }), "plan", true),
            None
        );
        let build_only = json!({ "build": "claude" });
        assert_eq!(preferred_from(&build_only, "code", true), Some("claude"));
        assert_eq!(
            preferred_from(&build_only, "plan", true),
            Some("openprompt"),
            "an unset planner is Automatic, not a copy of Build"
        );

        // Chosen: plan goes its own way and build is untouched.
        let split = json!({ "planAgent": "codex", "build": "claude" });
        assert_eq!(preferred_from(&split, "plan", true), Some("codex"));
        assert_eq!(preferred_from(&split, "code", true), Some("claude"));
        assert_eq!(preferred_from(&split, "test", true), Some("openprompt"));

        // A hosted planner alongside a CLI builder.
        let hosted_plan = json!({ "planAgent": "openprompt:qwen3-coder", "build": "cursor" });
        assert_eq!(
            preferred_from(&hosted_plan, "plan", true),
            Some("openprompt")
        );
        assert_eq!(preferred_from(&hosted_plan, "code", true), Some("cursor"));

        // An empty string is not a pick - it falls through to Automatic.
        let blank = json!({ "planAgent": "", "build": "claude" });
        assert_eq!(preferred_from(&blank, "plan", true), Some("openprompt"));
    }

    /// Cooldown steers around; exhausted quota is a hard skip.
    #[test]
    fn cooldown_steers_exhausted_is_hard_skip() {
        let avail = ["claude", "codex", "cursor", "antigravity"];
        let cool = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let none: &[String] = &[];

        assert_eq!(
            pick("code", &avail, &[], &cool(&["cursor"]), none, none),
            Some("antigravity")
        );
        // provider says Claude is over → never pick it, even as last resort
        assert_eq!(
            pick(
                "code",
                &avail,
                &["cursor".into(), "antigravity".into(), "codex".into()],
                none,
                &cool(&["claude"]),
                none
            ),
            None
        );
        // everyone cooling (error cooldown, not exhausted): best still runs
        assert_eq!(
            pick(
                "code",
                &avail,
                &[],
                &cool(&["cursor", "codex", "claude", "antigravity"]),
                none,
                none
            ),
            Some("cursor")
        );
        // spread: Cursor already used → Antigravity takes the next code task
        assert_eq!(
            pick("code", &avail, &[], none, none, &["cursor".into()]),
            Some("antigravity")
        );
    }

    /// Model replies arrive dressed up; the plan still has to come out.
    #[test]
    fn plan_parsing_is_lenient() {
        let fenced = "Here you go:\n```json\n[{\"title\":\"A\",\"kind\":\"code\",\"instruction\":\"do a\"}]\n```";
        let list = parse_plan(fenced).expect("plan");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["kind"], "code");

        assert!(parse_plan("no json here").is_none());
        assert!(parse_plan("[]").is_none());
        // more than five sub-tasks is over-decomposition - capped
        let many: Vec<String> = (0..8)
            .map(|i| format!("{{\"title\":\"t{i}\",\"kind\":\"code\",\"instruction\":\"x\"}}"))
            .collect();
        assert_eq!(
            parse_plan(&format!("[{}]", many.join(","))).unwrap().len(),
            5
        );
    }

    /// Relay prompt carries goal, context, and prior handoffs.
    #[test]
    fn subtask_prompt_carries_the_relay() {
        let mut task = json!({
            "subtasks": [
                { "id": 1, "title": "Design", "kind": "reasoning", "instruction": "design it" },
                { "id": 2, "title": "Build", "kind": "code", "instruction": "build it" },
            ],
            "messages": [],
        });
        push_message(
            &mut task,
            "claude",
            "cursor",
            "handoff",
            "[Design] use a queue",
        );
        let p = subtask_prompt(
            &task,
            1,
            "cursor",
            "ship feature X",
            "### Abstract (L0)\n- prior task",
        );
        assert!(p.contains("ship feature X"));
        assert!(p.contains("use a queue"), "handoff relayed");
        assert!(p.contains("Persistent project context (OpenViking)"));
        assert!(p.contains("kind: code"));
    }

    /// Stages are what the composer picked, else the settings default, else all
    /// three - and the combination sets the mode the agents are briefed in.
    #[test]
    fn stages_follow_the_composer_then_settings_and_set_the_mode() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let s = json!({ "stages": ["plan", "test"] });
        assert_eq!(stages_in(&s, Some(&list(&["plan"]))).mode(), "plan");
        assert_eq!(
            stages_in(&s, Some(&list(&[]))),
            Stages {
                plan: true,
                build: false,
                test: true
            },
            "an empty pick falls to the default"
        );
        assert_eq!(stages_in(&s, None).mode(), "test");
        assert_eq!(
            stages_in(&json!({}), None),
            Stages::DEFAULT,
            "default is Plan and Build"
        );
        assert_eq!(stages_in(&json!({}), None).mode(), "build");
        assert_eq!(
            stages_in(&json!({}), Some(&list(&["nonsense"]))),
            Stages::DEFAULT,
            "nothing recognisable is not a run: Plan and Build"
        );
        assert_eq!(
            stages_in(&json!({}), Some(&list(&["build", "test"]))).mode(),
            "build"
        );
        assert_eq!(stages_in(&json!({}), Some(&list(&["test"]))).mode(), "test");
        assert_eq!(
            stages_in(&json!({}), Some(&list(&["Build"]))).list(),
            vec!["build"]
        );
        // a settings file from before stages named one mode
        assert_eq!(
            stages_in(&json!({ "workMode": "plan" }), None).list(),
            vec!["plan"]
        );
        assert_eq!(
            stages_in(&json!({ "workMode": "test" }), None).list(),
            vec!["plan", "test"]
        );
        // every mode has a brief the agents are told, and they differ
        let briefs: std::collections::BTreeSet<&str> =
            STAGES.iter().map(|m| mode_brief(m)).collect();
        assert_eq!(briefs.len(), 3);
        assert!(mode_brief("plan").contains("read-only"));
        assert!(mode_brief("test").contains("do not build"));
    }

    /// The planner's words ahead of its JSON are the plan the Plan stage shows.
    #[test]
    fn plan_prose_is_the_text_before_the_steps() {
        let reply = "Auth lives in src/auth.rs; the refresh path is missing.\n\
                     Add it and a test.\n\n[{\"title\":\"Add refresh\",\"kind\":\"code\",\"instruction\":\"x\"}]";
        assert_eq!(
            plan_prose(reply),
            "Auth lives in src/auth.rs; the refresh path is missing.\nAdd it and a test."
        );
        assert_eq!(plan_prose("```json\n[]"), "");
        assert_eq!(plan_prose("[]"), "");
    }

    /// A Test run only verifies: the planner's kinds are held to test / review.
    #[test]
    fn test_mode_holds_the_plan_to_verification() {
        let list = vec![
            json!({ "title": "a", "kind": "code" }),
            json!({ "title": "b", "kind": "review" }),
            json!({ "title": "c", "kind": "docs" }),
        ];
        let held = coerce_kinds(list.clone(), "test");
        assert_eq!(held[0]["kind"], "test");
        assert_eq!(held[1]["kind"], "review");
        assert_eq!(held[2]["kind"], "test");
        assert_eq!(
            coerce_kinds(list, "build")[0]["kind"],
            "code",
            "Build keeps the plan"
        );
    }

    /// The mode is in every executor's ask, so it shows in what the agent does.
    #[test]
    fn subtask_prompt_carries_the_mode() {
        let task = json!({
            "mode": "plan",
            "subtasks": [{ "id": 1, "title": "Plan", "kind": "plan", "instruction": "plan it" }],
            "messages": [],
        });
        let p = subtask_prompt(&task, 0, "claude", "ship X", "");
        assert!(p.contains("MODE: PLAN"));
        let mut build = task.clone();
        build["mode"] = json!("build");
        assert!(subtask_prompt(&build, 0, "claude", "ship X", "").contains("MODE: BUILD"));
    }

    /// A Build turn after a Plan turn sees the plan: the thread digest carries it.
    #[test]
    fn thread_digest_carries_the_last_turns() {
        let history = vec![
            json!({ "mode": "plan", "goal": "plan the login", "subtasks": [
                { "title": "Plan", "status": "done", "output": "1. add LoginForm.tsx" }
            ]}),
            json!({ "mode": "build", "goal": "unrelated", "subtasks": [
                { "title": "Step", "status": "failed", "output": "nope" }
            ]}),
        ];
        let d = thread_digest(&history);
        assert!(d.contains("PLAN turn - plan the login"));
        assert!(d.contains("add LoginForm.tsx"));
        assert!(
            !d.contains("nope"),
            "failed steps are not carried as results"
        );
        assert_eq!(thread_digest(&[]), "");
    }

    /// Automatic weighs quota: a fresh agent a step down the table beats a
    /// drained first choice, and a metered hosted agent only leads when preferred.
    #[test]
    fn automatic_ranks_by_fit_quota_and_cost() {
        let avail = ["claude", "codex", "cursor", "antigravity", "openprompt"];
        let none: &[String] = &[];
        let pick = |headroom: &dyn Fn(&str) -> Option<f64>, preferred, used: &[String]| {
            pick_ranked(
                "code",
                &avail,
                none,
                none,
                none,
                used,
                preferred,
                false,
                true,
                true,
                headroom,
                &|_| None,
                2,
            )
        };
        // nothing known: table order, and free CLIs ahead of metered tokens
        assert_eq!(pick(&|_| None, None, none), Some("cursor"));
        // Cursor nearly out of quota: the next fit with room takes it
        let drained = |id: &str| (id == "cursor").then_some(4.0);
        assert_eq!(pick(&drained, None, none), Some("antigravity"));
        // Prioritize OpenPrompt: hosted leads while it has quota…
        assert_eq!(
            pick(&|_| None, Some("openprompt"), none),
            Some("openprompt")
        );
        // …spreads once it has carried a step, so connected CLIs get used…
        assert_eq!(
            pick(&|_| None, Some("openprompt"), &["openprompt".into()]),
            Some("cursor")
        );
        // …and yields when its pool is nearly spent
        let spent = |id: &str| (id == "openprompt").then_some(10.0);
        assert_eq!(pick(&spent, Some("openprompt"), none), Some("cursor"));
        // Balance across runs: the agent that took every recent call yields the
        // next step to the runner-up, however well it fits.
        let hog = |id: &str| (id == "cursor").then_some(1.0);
        let balanced = pick_ranked(
            "code",
            &avail,
            none,
            none,
            none,
            none,
            None,
            false,
            true,
            true,
            &|_| None,
            &hog,
            2,
        );
        assert_ne!(balanced, Some("cursor"), "a hog yields");
        // Spread inside a run: one step each before anyone gets a second.
        let two: &[String] = &["cursor".into(), "cursor".into()];
        assert_ne!(pick(&|_| None, None, two), Some("cursor"));
        // Automatic sizes the model to the step; the hosted agent is server-side
        // hosted: signed out here, so no catalog and no pick - the slot's model answers
        if !crate::openprompt_agent::available() {
            assert_eq!(auto_model("openprompt", "code", "x"), None);
        }
    }

    /// The coordinator's JSON, and the graceful read of an answer that isn't.
    #[test]
    fn verdict_parsing_is_lenient() {
        let v = parse_verdict(
            "Sure:\n```json\n{\"done\": false, \"summary\": \"Tests fail.\", \
             \"next\": [{\"agent\": \"Backend\", \"ask\": \"fix the 500\"}, {\"agent\": \"\", \"ask\": \"x\"}]}\n```",
        );
        assert!(!v.done);
        assert_eq!(v.summary, "Tests fail.");
        assert_eq!(
            v.next,
            vec![("Backend".to_string(), "fix the 500".to_string())]
        );
        let prose = parse_verdict("Looks good to me.");
        assert!(prose.done, "not JSON: stop rather than loop");
        assert_eq!(prose.summary, "Looks good to me.");
        assert!(parse_verdict("{\"done\": true}").next.is_empty());
    }

    /// `@Name: ask` lines are the request protocol between members.
    #[test]
    fn peer_requests_are_read_from_a_report() {
        let names = vec![
            "Frontend Developer".to_string(),
            "Frontend".to_string(),
            "QA".to_string(),
        ];
        let text = "Done with the form.\n\n- @QA: please run the e2e suite\n@Frontend Developer - wire the button\n@Frontend: not this one\n@qa please also check mobile\nemail bob@qa.dev";
        let got = peer_requests("Backend", text, &names);
        assert_eq!(
            got,
            vec![
                ("QA".to_string(), "please run the e2e suite".to_string()),
                (
                    "Frontend Developer".to_string(),
                    "wire the button".to_string()
                ),
                ("Frontend".to_string(), "not this one".to_string()),
                ("QA".to_string(), "please also check mobile".to_string()),
            ]
        );
        // a member does not request from itself, and unknown names are ignored
        assert!(peer_requests("QA", "@QA: me\n@Nobody: hi", &names).is_empty());
    }

    /// Later rounds append under a heading; progress reads only the newest.
    #[test]
    fn team_progress_reads_the_latest_round() {
        let task = json!({ "subtasks": [
            { "title": "QA", "output": format!("round one{ROUND_SEP}#### Round 2\n\nall green") },
            { "title": "Idle", "output": "" },
        ]});
        let p = team_progress(&task);
        assert!(p.contains("### QA") && p.contains("all green"));
        assert!(!p.contains("round one"));
        assert!(!p.contains("Idle"));
    }

    #[test]
    fn transcript_roundtrips_token_counts() {
        assert_eq!(parse_in_out("800 in / 400 out"), Some((800, 400)));
        let body = "# Task 1\n\nGoal: ship it\n\nPlanner tokens: 10 in / 5 out\n\n## Sub-tasks\n\n\
             ### 1 - Build (done)\nAgent: openprompt\nTokens: 800 in / 400 out\n\nchanged a.rs\n";
        let t = parse_task_transcript("p", 1, body);
        assert_eq!(t["plannerInputTokens"], 10);
        assert_eq!(t["plannerOutputTokens"], 5);
        assert_eq!(t["subtasks"][0]["inputTokens"], 800);
        assert_eq!(t["subtasks"][0]["outputTokens"], 400);
    }
}
