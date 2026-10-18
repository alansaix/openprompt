//! Team rules: what a team's owner lets this seat holder do.
//!
//! The owner sets them on openprompt.tech (Team rules). The sign-in trigger
//! puts a member's effective rules in their ID token, `/api/desktop/account`
//! hands them back as `rules`, and the account sync lands them here. The
//! contract is openprompt-web `lib/shared/team-rules.ts`.
//!
//! Each rule is enforced in the command it guards - a delete refused, a
//! connect refused, a folder that is not an allowed repository refused - so a
//! UI that forgot to hide a button still cannot do it. The UI reads `status`
//! to lock the controls first.
//!
//! The last rules seen are kept on disk with the account they came from.
//! Signing out does not lift them, and neither does signing in as someone
//! else: another account's rules replace them, but only the account they came
//! from can report "none" (its seat was taken back, or its team lifted them).
//! This is a policy the app keeps, not a sandbox: someone with administrator
//! rights on the machine can edit any app's files.

use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::paths::app_data_dir;

/// One switch the owner can turn off. Keys are the wire format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    DeleteChats,
    DeletePrompts,
    DeleteNotes,
    DeleteProjects,
    CreateChats,
    CreateNotes,
    ManageTeamAgents,
    ConnectAgents,
    ConnectGitHub,
    ConnectApps,
    PauseProjects,
    ChangeCapture,
}

impl Rule {
    pub fn key(self) -> &'static str {
        match self {
            Rule::DeleteChats => "deleteChats",
            Rule::DeletePrompts => "deletePrompts",
            Rule::DeleteNotes => "deleteNotes",
            Rule::DeleteProjects => "deleteProjects",
            Rule::CreateChats => "createChats",
            Rule::CreateNotes => "createNotes",
            Rule::ManageTeamAgents => "manageTeamAgents",
            Rule::ConnectAgents => "connectAgents",
            Rule::ConnectGitHub => "connectGitHub",
            Rule::ConnectApps => "connectApps",
            Rule::PauseProjects => "pauseProjects",
            Rule::ChangeCapture => "changeCapture",
        }
    }

    /// What is off, as it reads after "Your team has turned off".
    fn doing(self) -> &'static str {
        match self {
            Rule::DeleteChats => "deleting chats",
            Rule::DeletePrompts => "deleting captured prompts",
            Rule::DeleteNotes => "deleting notes",
            Rule::DeleteProjects => "deleting projects",
            Rule::CreateChats => "starting new chats",
            Rule::CreateNotes => "creating notes",
            Rule::ManageTeamAgents => "changing team agents",
            Rule::ConnectAgents => "connecting agents and changing their models",
            Rule::ConnectGitHub => "connecting a GitHub account",
            Rule::ConnectApps => "connecting apps (the IDE integration and remote agents)",
            Rule::PauseProjects => "pausing monitoring",
            Rule::ChangeCapture => "turning capture and usage sync off",
        }
    }
}

/// A member's effective rules. Absent (`None` from [`current`]) is no rules at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub deny: Vec<String>,
    /// Agent ids that may run; `None` is any.
    pub agents: Option<Vec<String>>,
    /// `owner/repo` (lower-case) a project folder must be a clone of; `None` is any folder.
    pub repos: Option<Vec<String>>,
}

impl Rules {
    /// Rules from the account route's `rules`; `None` when it restricts nothing.
    fn from_json(v: &Value) -> Option<Rules> {
        if !v.is_object() {
            return None;
        }
        let strings = |v: &Value| -> Option<Vec<String>> {
            v.as_array().map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
        };
        let rules = Rules {
            deny: strings(&v["deny"]).unwrap_or_default(),
            agents: strings(&v["agents"]),
            repos: strings(&v["repos"])
                .map(|r| r.iter().filter_map(|x| normalize_repo(x)).collect()),
        };
        (!rules.deny.is_empty() || rules.agents.is_some() || rules.repos.is_some()).then_some(rules)
    }

    pub fn allows(&self, r: Rule) -> bool {
        !self.deny.iter().any(|d| d == r.key())
    }

    pub fn agent_allowed(&self, id: &str) -> bool {
        self.agents
            .as_ref()
            .is_none_or(|a| a.iter().any(|x| x == id))
    }

    pub fn repo_allowed(&self, repo: &str) -> bool {
        match (&self.repos, normalize_repo(repo)) {
            (None, _) => true,
            (Some(list), Some(r)) => list.contains(&r),
            (Some(_), None) => false,
        }
    }
}

fn path() -> PathBuf {
    app_data_dir().join("team-rules.json")
}

/// The rules in force and the account (`sub`, and its email to show) whose
/// token carried them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Held {
    rules: Option<Rules>,
    by: String,
    email: String,
}

impl Held {
    /// What a signed-in account's report does to what is held: its own rules
    /// replace them; its "none" lifts them only if they were its own.
    fn after_report(&self, incoming: Option<Rules>, sub: &str, email: &str) -> Held {
        match incoming {
            Some(rules) => Held {
                rules: Some(rules),
                by: sub.to_string(),
                email: email.to_string(),
            },
            None if self.rules.is_some() && self.by != sub => self.clone(),
            None => Held::default(),
        }
    }
}

/// `Some(held)` once loaded from disk.
static CURRENT: Mutex<Option<Held>> = Mutex::new(None);

fn load() -> Held {
    let v = std::fs::read_to_string(path())
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_default();
    Held {
        rules: Rules::from_json(&v["rules"]),
        by: v["by"].as_str().unwrap_or_default().to_string(),
        email: v["email"].as_str().unwrap_or_default().to_string(),
    }
}

fn held() -> Held {
    let mut guard = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    guard.get_or_insert_with(load).clone()
}

/// The rules in force now.
pub fn current() -> Option<Rules> {
    held().rules
}

/// A signed-in account's snapshot arrived; see [`Held::after_report`].
pub fn remember(snapshot: &Value) {
    let who = crate::auth::status();
    let sub = who["sub"].as_str().unwrap_or_default();
    let email = who["email"].as_str().unwrap_or_default();
    let mut guard = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    let was = guard.get_or_insert_with(load).clone();
    let next = was.after_report(Rules::from_json(&snapshot["rules"]), sub, email);
    if next == was {
        return;
    }
    // Only a replacement gets here, so the report's own `rules` are what is held.
    let body = json!({
        "rules": snapshot["rules"],
        "by": next.by,
        "email": next.email,
        "at": crate::store::now_ms(),
    });
    let p = path();
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, body.to_string()).is_ok() {
        let _ = std::fs::rename(tmp, &p);
    }
    let changed = was.rules != next.rules;
    *guard = Some(next);
    drop(guard);
    if changed {
        crate::paths::log_line("team rules changed");
    }
}

const ASK: &str = "Ask your team owner if you need it.";
const ONLY_LISTED: &str = "Your team only allows its listed GitHub repositories as projects";

/// The checks themselves, over a given set of rules - what the public
/// functions below run against the rules in force.
impl Rules {
    fn refuse(&self, r: Rule) -> Result<(), String> {
        if self.allows(r) {
            Ok(())
        } else {
            Err(format!("Your team has turned off {}. {ASK}", r.doing()))
        }
    }

    fn refuse_agent(&self, id: &str) -> Result<(), String> {
        if self.agent_allowed(id) {
            return Ok(());
        }
        let allowed: Vec<&str> = self
            .agents
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|a| label_of(a))
            .collect();
        Err(if allowed.is_empty() {
            format!("Your team doesn't allow any agent CLI. {ASK}")
        } else {
            format!(
                "Your team doesn't allow {}. It allows {}.",
                label_of(id),
                allowed.join(", ")
            )
        })
    }

    fn refuse_clone(&self, repo: &str) -> Result<(), String> {
        if self.repo_allowed(repo) {
            return Ok(());
        }
        Err(format!(
            "{ONLY_LISTED}, and {} isn't one of them. {ASK}",
            normalize_repo(repo).unwrap_or_else(|| repo.trim().to_string())
        ))
    }

    fn refuse_new_repository(&self) -> Result<(), String> {
        match self.repos {
            Some(_) => Err(format!(
                "{ONLY_LISTED}, so a new repository can't become one. Clone a listed repository instead."
            )),
            None => Ok(()),
        }
    }

    /// Each folder must have a remote that is a listed repository.
    fn refuse_folders(
        &self,
        folders: &[String],
        remotes: impl Fn(&str) -> Vec<String>,
    ) -> Result<(), String> {
        if self.repos.is_none() {
            return Ok(());
        }
        for f in folders {
            if !remotes(f).iter().any(|u| self.repo_allowed(u)) {
                return Err(format!(
                    "{ONLY_LISTED}, and \"{f}\" isn't a clone of one. Clone a listed repository                      from New project instead."
                ));
            }
        }
        Ok(())
    }

    /// Turning a switch off is `ChangeCapture`; turning one on never is.
    fn refuse_switches(
        &self,
        current: &Value,
        next: &serde_json::Map<String, Value>,
    ) -> Result<(), String> {
        let turned_off = next
            .iter()
            .any(|(k, v)| v == &json!(false) && current[k.as_str()] != json!(false));
        if turned_off {
            self.refuse(Rule::ChangeCapture)
        } else {
            Ok(())
        }
    }
}

/// Refuse `r` when the team has turned it off.
pub fn check(r: Rule) -> Result<(), String> {
    current().map_or(Ok(()), |rules| rules.refuse(r))
}

/// May agent `id` run (and be connected)?
pub fn agent_allowed(id: &str) -> bool {
    current().is_none_or(|r| r.agent_allowed(id))
}

/// Refuse connecting an agent the team does not allow.
pub fn check_agent(id: &str) -> Result<(), String> {
    current().map_or(Ok(()), |rules| rules.refuse_agent(id))
}

fn label_of(id: &str) -> &str {
    match id {
        "copilot" => "GitHub Copilot",
        _ => crate::acp::AGENTS
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.label)
            .unwrap_or(id),
    }
}

/// `owner/repo`, lower-case, from `owner/repo`, a github.com URL or an SSH remote.
pub fn normalize_repo(input: &str) -> Option<String> {
    let mut s = input.trim().trim_end_matches('/').to_string();
    for prefix in [
        "git@github.com:",
        "ssh://git@github.com/",
        "https://github.com/",
        "http://github.com/",
        "github.com/",
    ] {
        if s.to_lowercase().starts_with(prefix) {
            s = s[prefix.len()..].to_string();
            break;
        }
    }
    // a remote with credentials in it: https://user:token@github.com/owner/repo
    if let Some(at) = s.find("@github.com/") {
        if s.starts_with("https://") || s.starts_with("http://") {
            s = s[at + "@github.com/".len()..].to_string();
        }
    }
    if s.to_lowercase().ends_with(".git") {
        s.truncate(s.len() - 4);
    }
    let parts: Vec<&str> = s.split('/').collect();
    let seg_ok = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (parts.len() == 2 && parts.iter().all(|p| seg_ok(p)))
        .then(|| format!("{}/{}", parts[0], parts[1]).to_lowercase())
}

/// Refuse cloning a repository the team has not listed.
pub fn check_clone(repo: &str) -> Result<(), String> {
    current().map_or(Ok(()), |rules| rules.refuse_clone(repo))
}

/// Refuse starting a new repository when only listed ones may be projects.
pub fn check_new_repository() -> Result<(), String> {
    current().map_or(Ok(()), |rules| rules.refuse_new_repository())
}

/// Refuse project folders that are not a clone of a listed repository.
pub fn check_folders(folders: &[String]) -> Result<(), String> {
    current().map_or(Ok(()), |rules| {
        rules.refuse_folders(folders, crate::git::remote_urls)
    })
}

/// `current` and `next` are `{key: bool}` switch maps where a missing key means on.
pub fn check_switches(
    current: &Value,
    next: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    self::current().map_or(Ok(()), |rules| rules.refuse_switches(current, next))
}

/// What the UI needs to lock its controls before anyone reaches for them.
pub fn status() -> Value {
    let h = held();
    match h.rules {
        None => {
            json!({ "managed": false, "deny": [], "agents": null, "repos": null, "from": null })
        }
        Some(r) => json!({
            "managed": true,
            "deny": r.deny,
            "agents": r.agents,
            "repos": r.repos,
            "from": (!h.email.is_empty()).then_some(h.email),
        }),
    }
}

