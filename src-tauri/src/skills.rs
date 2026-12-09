//! Project skills: named, reusable instructions written once per project and
//! followed by every agent tool that works in the project's folders.
//!
//! A skill is a `name` agents call it by, a `description` of the tasks it is
//! for, and the `instructions` themselves. It is either applied to every task
//! (`always`) or only when the task matches its description, and it can be
//! switched off without deleting it.
//!
//! Skills live on the project in `~/.openprompt/store.json` (`skills`) and are
//! edited on the project's Skills tab. They reach agents only through the MCP
//! server (`mcp.rs`), so Claude Code, Cursor, Codex, VS Code, Antigravity and
//! the Copilot CLI read one definition and nothing is written into the repo:
//!
//! - `project_context` opens with them: the always-on ones whole, the rest by
//!   name and description ([`brief`]);
//! - the server's instructions carry the same block, for the clients that
//!   show a model those;
//! - the `project_skill` tool's description lists them ([`catalog`]), and the
//!   tool hands one over whole ([`tool_answer`]);
//! - each is an MCP prompt too, which Claude Code and VS Code offer as a
//!   slash command.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::store::now_ms;

/// Keep in sync with `MAX_SKILLS` and the other limits in `src/store.ts`.
pub const MAX_SKILLS: usize = 30;
pub const MAX_NAME: usize = 64;
pub const MAX_DESCRIPTION: usize = 300;
pub const MAX_INSTRUCTIONS: usize = 20_000;

/// Always-on instructions one answer carries whole; past this the rest are
/// named, for `project_skill` to fetch, so one long skill cannot crowd out the
/// context that follows it.
const ALWAYS_BUDGET: usize = 8_000;

/// One skill as the store keeps it and the Skills tab shows it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub id: String,
    /// What agents call it: lower case, words joined by hyphens ([`slug`]).
    pub name: String,
    /// The tasks it is for - what an agent decides by.
    pub description: String,
    pub instructions: String,
    /// Switched off, agents don't get it; it stays on the page.
    #[serde(default = "on")]
    pub enabled: bool,
    /// Applied to every task, not only to tasks matching the description.
    #[serde(default)]
    pub always: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

fn on() -> bool {
    true
}

/// A skill as the Skills tab sends it: without `id`, a new one.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInput {
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub enabled: Option<bool>,
    pub always: Option<bool>,
}

/// `name` as agents call it: `Write Tests!` → `write-tests`. ASCII letters
/// and digits only, lower case, every other run of characters one hyphen - a
/// name every client takes as a prompt or slash-command name.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn project<'a>(store: &'a Value, project_id: &str) -> Option<&'a Value> {
    store["projects"]
        .as_array()?
        .iter()
        .find(|p| p["id"].as_str() == Some(project_id))
}

fn parse(list: &Value) -> Vec<Skill> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value(v.clone()).ok())
        .collect()
}

/// Every skill of the project, in the order they were added.
pub fn all(store: &Value, project_id: &str) -> Vec<Skill> {
    project(store, project_id)
        .map(|p| parse(&p["skills"]))
        .unwrap_or_default()
}

/// The skills agents get: the ones switched on.
pub fn active(store: &Value, project_id: &str) -> Vec<Skill> {
    all(store, project_id)
        .into_iter()
        .filter(|s| s.enabled)
        .collect()
}

/// Changes whenever what agents are told about the project's skills does, so
/// the MCP server knows to announce new tool descriptions.
pub fn signature(store: &Value, project_id: &str) -> String {
    active(store, project_id)
        .iter()
        .map(|s| format!("{}:{}:{}", s.id, s.updated_at, s.always))
        .collect::<Vec<_>>()
        .join(",")
}

/// `input` checked and tidied, or what is wrong with it in words for the page.
fn clean(input: &SkillInput) -> Result<(String, String, String), String> {
    let name = slug(&input.name);
    if name.is_empty() {
        return Err("Give the skill a name, using the letters a-z or digits.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!(
            "A skill name must be {MAX_NAME} characters or fewer."
        ));
    }
    let description = input
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if description.is_empty() {
        return Err(
            "Say what the skill is for: agents decide when to apply it from its description."
                .into(),
        );
    }
    if description.chars().count() > MAX_DESCRIPTION {
        return Err(format!(
            "A skill description must be {MAX_DESCRIPTION} characters or fewer."
        ));
    }
    let instructions = input.instructions.trim().replace("\r\n", "\n");
    if instructions.is_empty() {
        return Err("Write the skill's instructions.".into());
    }
    if instructions.chars().count() > MAX_INSTRUCTIONS {
        return Err(format!(
            "Skill instructions must be {MAX_INSTRUCTIONS} characters or fewer."
        ));
    }
    Ok((name, description, instructions))
}

/// Run `f` on the project's skills under the store lock and write them back.
fn edit(
    project_id: &str,
    f: impl FnOnce(&mut Vec<Skill>) -> Result<(), String>,
) -> Result<Vec<Skill>, String> {
    crate::store::update(|store| {
        let proj = store["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(project_id))
            .ok_or("Project not found")?;
        let mut list = parse(&proj["skills"]);
        // An entry this build cannot read (written by a newer one, or edited
        // by hand) is not shown, and is not thrown away by the next save.
        let unread: Vec<Value> = proj["skills"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| serde_json::from_value::<Skill>((*v).clone()).is_err())
            .cloned()
            .collect();
        f(&mut list)?;
        let mut kept: Vec<Value> = list.iter().map(|s| json!(s)).collect();
        kept.extend(unread);
        proj["skills"] = Value::Array(kept);
        Ok(list)
    })
}

/// Add a skill (no `id`) or change one; every skill of the project after.
pub fn save(project_id: &str, input: SkillInput) -> Result<Vec<Skill>, String> {
    let (name, description, instructions) = clean(&input)?;
    let now = now_ms();
    edit(project_id, |list| {
        let id = input.id.as_deref().filter(|id| !id.is_empty());
        if list
            .iter()
            .any(|s| s.name == name && Some(s.id.as_str()) != id)
        {
            return Err(format!(
                "This project already has a skill named \"{name}\"."
            ));
        }
        match id {
            Some(id) => {
                let skill = list
                    .iter_mut()
                    .find(|s| s.id == id)
                    .ok_or("That skill was deleted.")?;
                skill.name = name;
                skill.description = description;
                skill.instructions = instructions;
                if let Some(enabled) = input.enabled {
                    skill.enabled = enabled;
                }
                if let Some(always) = input.always {
                    skill.always = always;
                }
                skill.updated_at = now;
            }
            None => {
                if list.len() >= MAX_SKILLS {
                    return Err(format!("A project can have at most {MAX_SKILLS} skills."));
                }
                // Milliseconds are unique enough; two saves in one only collide here.
                let mut n = now;
                while list.iter().any(|s| s.id == n.to_string()) {
                    n += 1;
                }
                list.push(Skill {
                    id: n.to_string(),
                    name,
                    description,
                    instructions,
                    enabled: input.enabled.unwrap_or(true),
                    always: input.always.unwrap_or(false),
                    created_at: now,
                    updated_at: now,
                });
            }
        }
        Ok(())
    })
}

/// Delete one skill; every skill of the project after.
pub fn delete(project_id: &str, skill_id: &str) -> Result<Vec<Skill>, String> {
    edit(project_id, |list| {
        list.retain(|s| s.id != skill_id);
        Ok(())
    })
}

fn project_name(store: &Value, project_id: &str) -> String {
    project(store, project_id)
        .and_then(|p| p["name"].as_str())
        .unwrap_or(project_id)
        .to_string()
}

/// `- review-checklist (always): Checks every change before it is called done.`
fn line(skill: &Skill) -> String {
    format!(
        "- {}{}: {}\n",
        skill.name,
        if skill.always { " (always)" } else { "" },
        skill.description
    )
}

/// One skill whole, as `project_skill` and an MCP prompt hand it over.
pub fn render(skill: &Skill) -> String {
    format!(
        "# Project skill: {}\n\nUse it for: {}\n\n{}\n",
        skill.name, skill.description, skill.instructions
    )
}

/// The project's skills for the `project_skill` tool's description: one line
/// each. Empty when it has none.
pub fn catalog(store: &Value, project_id: &str) -> String {
    let skills = active(store, project_id);
    if skills.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "Skills of the OpenPrompt project \"{}\" - follow the ones marked (always) on every \
         task; before a task one of the others covers, call this tool with its `name`:\n",
        project_name(store, project_id)
    );
    for s in &skills {
        out.push_str(&line(s));
    }
    out
}

/// What an agent is told about the project's skills before it starts: the
/// always-on ones whole, while they fit, and every other one by name and what
/// it is for. Opens `project_context` and the server's instructions. Empty
/// when the project has none.
pub fn brief(store: &Value, project_id: &str) -> String {
    let skills = active(store, project_id);
    if skills.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "## Project skills\n\nThe user wrote these skills in OpenPrompt for how work is done in \
         this project; every agent tool gets the same ones. Follow them while you work here.\n",
    );
    let mut left = ALWAYS_BUDGET;
    let mut later: Vec<&Skill> = vec![];
    let always: Vec<&Skill> = skills.iter().filter(|s| s.always).collect();
    if !always.is_empty() {
        out.push_str("\n### Apply on every task\n");
        for s in always {
            let size = s.instructions.chars().count();
            if size > left {
                later.push(s);
                continue;
            }
            left -= size;
            out.push_str(&format!(
                "\n#### {}\n\n{}\n\n{}\n",
                s.name, s.description, s.instructions
            ));
        }
    }
    let rest: Vec<&Skill> = skills.iter().filter(|s| !s.always).collect();
    if !later.is_empty() {
        out.push_str(
            "\nAlso on every task - too long to include here; read each with `project_skill`:\n",
        );
        for s in later {
            out.push_str(&line(s));
        }
    }
    if !rest.is_empty() {
        out.push_str(
            "\n### Apply when the task matches\n\nBefore a task one of these covers, call \
             `project_skill` with its `name` and follow what it says:\n\n",
        );
        for s in rest {
            out.push_str(&line(s));
        }
    }
    out
}

/// The skill called `name` - in any spelling [`slug`] makes the same.
pub fn find(store: &Value, project_id: &str, name: &str) -> Option<Skill> {
    let want = slug(name);
    active(store, project_id)
        .into_iter()
        .find(|s| s.name == want)
}

/// The `project_skill` tool: the skill called `name`, or - no `name` - the
/// list. A name the project has no skill for is the agent's mistake to hear
/// about, with the names there are.
pub fn tool_answer(store: &Value, project_id: &str, name: &str) -> Result<String, String> {
    let skills = active(store, project_id);
    let project = project_name(store, project_id);
    if skills.is_empty() {
        return Ok(format!(
            "The OpenPrompt project \"{project}\" has no skills. The user adds them in \
             OpenPrompt, on the project's Skills tab."
        ));
    }
    if name.trim().is_empty() {
        let mut out = format!("Skills of the OpenPrompt project \"{project}\":\n");
        for s in &skills {
            out.push_str(&line(s));
        }
        out.push_str("\nCall `project_skill` with a `name` to get its instructions.");
        return Ok(out);
    }
    find(store, project_id, name)
        .map(|s| render(&s))
        .ok_or_else(|| {
            format!(
                "The OpenPrompt project \"{project}\" has no skill named \"{}\". Its skills: {}.",
                name.trim(),
                skills
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

/// The project's skills as MCP prompts (`prompts/list`).
pub fn prompts(store: &Value, project_id: &str) -> Vec<Value> {
    active(store, project_id)
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "title": s.name,
                "description": s.description,
                "arguments": [{
                    "name": "task",
                    "description": "What to do with this skill. Leave it out to apply it to \
                        the task at hand.",
                    "required": false,
                }],
            })
        })
        .collect()
}

/// One MCP prompt (`prompts/get`): the skill whole, then the task.
pub fn prompt(store: &Value, project_id: &str, name: &str, task: &str) -> Option<Value> {
    let skill = find(store, project_id, name)?;
    let task = task.trim();
    let ask = if task.is_empty() {
        "Apply this project skill to the task at hand.".to_string()
    } else {
        format!("Apply this project skill to this task:\n\n{task}")
    };
    Some(json!({
        "description": skill.description,
        "messages": [{
            "role": "user",
            "content": { "type": "text", "text": format!("{}\n{ask}", render(&skill)) },
        }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, always: bool, enabled: bool, instructions: &str) -> Value {
        json!({
            "id": name,
            "name": name,
            "description": format!("For {name} work."),
            "instructions": instructions,
            "enabled": enabled,
            "always": always,
        })
    }

    fn store(skills: Vec<Value>) -> Value {
        json!({ "projects": [{ "id": "p1", "name": "Shop", "skills": skills }] })
    }

    #[test]
    fn names_are_what_agents_can_type() {
        assert_eq!(slug("Write Tests!"), "write-tests");
        assert_eq!(slug("  API -- review  "), "api-review");
        assert_eq!(slug("already-a-slug"), "already-a-slug");
        assert_eq!(slug("?!"), "");
    }

    #[test]
    fn switched_off_skills_reach_no_agent() {
        let s = store(vec![
            skill("tests", false, true, "Run the tests."),
            skill("old", false, false, "Ignore me."),
        ]);
        assert_eq!(active(&s, "p1").len(), 1);
        assert!(!brief(&s, "p1").contains("old"));
        assert!(tool_answer(&s, "p1", "old").is_err());
        assert_eq!(prompts(&s, "p1").len(), 1);
    }

    #[test]
    fn always_on_skills_go_whole_the_rest_by_name() {
        let s = store(vec![
            skill("style", true, true, "Use tabs."),
            skill("release", false, true, "Bump the version first."),
        ]);
        let b = brief(&s, "p1");
        assert!(b.contains("Use tabs."));
        assert!(b.contains("- release: For release work."));
        assert!(!b.contains("Bump the version first."));
        // The tool hands the other one over whole, whatever its spelling.
        let one = tool_answer(&s, "p1", "Release").unwrap();
        assert!(one.contains("Bump the version first."));
    }

    #[test]
    fn a_long_always_on_skill_is_named_not_inlined() {
        let long = "x".repeat(ALWAYS_BUDGET + 1);
        let s = store(vec![skill("huge", true, true, &long)]);
        let b = brief(&s, "p1");
        assert!(!b.contains(&long));
        assert!(b.contains("- huge (always)"));
    }

    #[test]
    fn a_project_without_skills_says_nothing_up_front() {
        let s = store(vec![]);
        assert!(brief(&s, "p1").is_empty());
        assert!(catalog(&s, "p1").is_empty());
        assert!(tool_answer(&s, "p1", "").unwrap().contains("has no skills"));
    }

    #[test]
    fn input_is_checked_before_it_is_saved() {
        let input = |name: &str, description: &str, instructions: &str| SkillInput {
            id: None,
            name: name.into(),
            description: description.into(),
            instructions: instructions.into(),
            enabled: None,
            always: None,
        };
        assert!(clean(&input("!!", "d", "i")).is_err());
        assert!(clean(&input("ok", "  ", "i")).is_err());
        assert!(clean(&input("ok", "d", "\n ")).is_err());
        let (name, description, instructions) =
            clean(&input("Code Review", " Before  a\nPR ", "Check it.\r\n")).unwrap();
        assert_eq!(name, "code-review");
        assert_eq!(description, "Before a PR");
        assert_eq!(instructions, "Check it.");
    }
}
