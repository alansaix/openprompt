//! Agent Mode pipeline leftovers (session.rs is the runner).
//! Kept for roster/cancel/viking helpers the session still calls.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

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

/// Sub-task kind → connected agents in preference order.
const ROUTES: &[(&str, &[&str])] = &[
    (
        "plan",
        &["claude", "antigravity", "codex", "copilot", "cursor"],
    ),
    (
        "reasoning",
        &["claude", "antigravity", "codex", "copilot", "cursor"],
    ),
    (
        "review",
        &["claude", "antigravity", "codex", "copilot", "cursor"],
    ),
    (
        "code",
        &["cursor", "antigravity", "codex", "copilot", "claude"],
    ),
    (
        "test",
        &["antigravity", "cursor", "codex", "copilot", "claude"],
    ),
    (
        "docs",
        &["antigravity", "claude", "copilot", "codex", "cursor"],
    ),
    (
        "research",
        &["antigravity", "codex", "claude", "copilot", "cursor"],
    ),
];

/// Pipeline settings for the run in flight. They are read per sub-task, so
/// without this a model picked on the Agent page mid-run moved the sub-tasks
/// still to come onto it. A change now steers the next run instead.
static MODE: Mutex<Option<Value>> = Mutex::new(None);

fn agent_mode() -> Value {
    if let Some(held) = MODE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return held;
    }
    crate::store::read_store()["settings"]["agentMode"].clone()
}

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

pub(crate) fn truncate_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let cut: String = s.chars().take(n).collect();
    format!("{cut}\n… (truncated)")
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

/// Drop the in-memory conversation; persisted OpenViking context stays.
pub fn new_chat() -> Result<(), String> {
    if RUNNING.load(Ordering::SeqCst) {
        return Err("A task is running - stop it before starting a new chat.".into());
    }
    *TASK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// A deleted project's Agent Mode transcripts, and its chat if it is the one
/// in memory. Nothing re-indexes them: the project is gone.
pub fn drop_project(project_id: &str) {
    let _ = std::fs::remove_dir_all(viking_session_dir(project_id));
    let mut task = TASK.lock().unwrap_or_else(|e| e.into_inner());
    if task
        .as_ref()
        .is_some_and(|t| t["projectId"].as_str() == Some(project_id))
    {
        *task = None;
    }
}

/// Drop the transcripts of every project not in `keep`. Returns how many.
pub fn drop_orphan_sessions(keep: &[String]) -> usize {
    let Some(sessions) = viking_session_dir("x").parent().map(PathBuf::from) else {
        return 0;
    };
    let mut n = 0;
    for entry in std::fs::read_dir(&sessions).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir()
            && !keep.contains(&name)
            && std::fs::remove_dir_all(entry.path()).is_ok()
        {
            n += 1;
        }
    }
    n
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

/// Agents this machine may start. Disk-only CLIs without a `cli:` grant fail.
pub(crate) fn runnable_agents() -> Vec<&'static str> {
    crate::acp::available_agent_ids()
        .into_iter()
        .filter(|id| crate::permissions::granted(&format!("cli:{id}")))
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

#[cfg(test)]
mod tests {
    use super::*;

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

    /// Stages are what the composer picked, else the settings default.
    #[test]
    fn stages_follow_the_composer_then_settings() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let s = json!({ "stages": ["plan", "test"] });
        assert_eq!(stages_in(&s, Some(&list(&["plan"]))).list(), vec!["plan"]);
        assert_eq!(
            stages_in(&s, Some(&list(&[]))),
            Stages {
                plan: true,
                build: false,
                test: true
            },
            "an empty pick falls to the default"
        );
        assert_eq!(
            stages_in(&json!({}), None),
            Stages::DEFAULT,
            "default is Plan and Build"
        );
        assert_eq!(
            stages_in(&json!({}), Some(&list(&["nonsense"]))),
            Stages::DEFAULT,
            "nothing recognisable is not a run: Plan and Build"
        );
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
    }
}
