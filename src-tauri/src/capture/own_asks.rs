//! Prompts OpenPrompt itself once sent through a tool's CLI.
//!
//! OpenPrompt no longer sends anything through a CLI, but the transcripts earlier versions
//! wrote into still hold these asks as user turns. A rescan reads those
//! transcripts again, so the markers stay: without them every old commit
//! message request and pipeline step would be filed as a prompt the user typed.

/// Opening line of the commit-message ask.
pub const COMMIT: &str = "Write a git commit message for the changes below.";
/// Opening line of the Enhance ask.
pub const ENHANCE: &str = "Rewrite the prompt below so a coding agent can act on it:";
/// Opening line of the team-agent role rewrite.
pub const ROLE: &str =
    "Rewrite the role description below into the system prompt that agent is given";
/// Opening line of the planning ask.
pub const PLAN: &str = "You are the planning agent in a multi-agent pipeline";
/// Phrase inside every sub-task ask.
pub const SUBTASK: &str = "one agent in a collaborative multi-agent pipeline";
/// Phrase inside every chat ask.
pub const CHAT: &str = "the assistant in OpenPrompt's Agent Mode for the repository at";
/// Opening line of the team coordinator's ask.
pub const COORDINATOR: &str =
    "You coordinate a team of AI coding agents working in this repository on one goal.";
/// Opening line of an ask sent to a team member over A2A.
pub const A2A: &str = "You are working over the Agent2Agent protocol as";
/// Phrase in every Build-mode session ask.
pub const SESSION_BUILD: &str =
    "Build mode: you may read, edit, and run commands to complete the request.";
/// Phrase in every Plan-mode session ask.
pub const SESSION_PLAN: &str =
    "Plan mode: investigate and answer. Do not create, edit, or delete any file. Read-only commands are fine.";

const ALL: [&str; 10] = [
    COMMIT,
    ENHANCE,
    ROLE,
    PLAN,
    SUBTASK,
    CHAT,
    COORDINATOR,
    A2A,
    SESSION_BUILD,
    SESSION_PLAN,
];

/// Whether a user turn is one of OpenPrompt's own asks rather than the user's.
// ponytail: substring match on the marker phrase of each ask.
pub fn contains(text: &str) -> bool {
    ALL.iter().any(|mark| text.contains(mark))
}
