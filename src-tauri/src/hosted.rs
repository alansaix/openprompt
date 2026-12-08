//! Enhance and commit messages, written by the model on Pithub: two queries on
//! its data API (`enhanceWithContext`, `generateCommitMessage`; see
//! `docs/api-contract.md`), asked with the Pithub session Push uses. Pithub limits
//! how many each account may ask for; over the limit it answers an error that
//! says when to try again, returned here like any other.

use serde_json::{json, Value};

/// Pithub cuts longer text itself; cut here too so a huge context is not sent.
const MAX_CONTEXT_CHARS: usize = 40_000;
const MAX_DIFF_CHARS: usize = 60_000;

/// What the user is told when Pithub is not connected.
pub const SIGN_IN_REQUIRED: &str =
    "Connect OpenPrompt web in Settings → Connections to use Enhance and commit messages.";

fn clip(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

/// Ask one of Pithub's model queries; its answer is `{ text, … }` as JSON.
fn ask(query: &str, field: &str, variables: Value) -> Result<String, String> {
    // Only "not connected" asks for a sign-in. Offline, or the token service
    // down, says so: connecting again would not help.
    let s = crate::pithub::session().map_err(|e| match e.as_str() {
        crate::pithub::NOT_CONNECTED => SIGN_IN_REQUIRED.to_string(),
        _ => e,
    })?;
    let v = crate::pithub_sync::graphql(&s, query, variables)?;
    if let Some(e) = v["errors"][0]["message"].as_str() {
        return Err(format!("OpenPrompt: {e}"));
    }
    let raw = v["data"][field]
        .as_str()
        .ok_or("OpenPrompt returned nothing. Is its backend deployed with Enhance?")?;
    let reply: Value = serde_json::from_str(raw)
        .map_err(|_| "OpenPrompt's model answer was not JSON.".to_string())?;
    let text = reply["text"].as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Err("The model returned an empty result.".into());
    }
    Ok(text)
}

/// Rewrite a prompt, with the project's context as a separate field.
/// `mode` is `wording` for Quick Enhance (no context), else `full`.
pub fn enhance(
    prompt: &str,
    context: &str,
    target_words: usize,
    mode: &str,
) -> Result<String, String> {
    ask(
        "query Enhance($prompt: String, $context: String, $language: String, $targetWords: Int, $mode: String) {
  enhanceWithContext(prompt: $prompt, context: $context, language: $language, targetWords: $targetWords, mode: $mode)
}",
        "enhanceWithContext",
        json!({
            "prompt": prompt,
            "context": clip(context, MAX_CONTEXT_CHARS),
            "language": "English",
            "targetWords": target_words,
            "mode": mode,
        }),
    )
}

/// Write a commit message from a diff: its summary line and the rest.
pub fn commit_message(diff: &str) -> Result<(String, String), String> {
    let text = ask(
        "query Commit($diff: String) { generateCommitMessage(diff: $diff) }",
        "generateCommitMessage",
        json!({ "diff": clip(diff, MAX_DIFF_CHARS) }),
    )?;
    let (summary, description) = split_commit_message(&text);
    if summary.is_empty() {
        return Err("The model returned an empty result.".into());
    }
    Ok((summary, description))
}

/// Write a `pit commit` message, one line, from the prompts it takes (oldest
/// first) and the diff of what they changed. The prompts lead, so a long diff
/// is what gets cut.
pub fn pit_commit_message(prompts: &[String], diff: &str) -> Result<String, String> {
    const PER_PROMPT: usize = 2_000;
    const ALL_PROMPTS: usize = 20_000;
    let mut text = String::from(
        "These are the prompts a developer gave an AI coding agent, oldest first. \
         Write one commit message for all of them together: what they did, judged by \
         the diff of the files they changed, below them.\n",
    );
    for (i, prompt) in prompts.iter().enumerate() {
        if text.len() > ALL_PROMPTS {
            text.push_str(&format!("\n({} more prompts)\n", prompts.len() - i));
            break;
        }
        text.push_str(&format!(
            "\nPrompt {}:\n{}\n",
            i + 1,
            clip(prompt.trim(), PER_PROMPT)
        ));
    }
    if diff.trim().is_empty() {
        text.push_str("\nNo file changes were recorded for them.\n");
    } else {
        text.push_str("\nDiff:\n");
        text.push_str(diff);
    }
    commit_message(&text).map(|(summary, _)| summary)
}

/// The model's reply as the commit form's two fields. A lead-in line ("Here is
/// the commit message:") and code fences are not the message.
fn split_commit_message(reply: &str) -> (String, String) {
    let mut lines: Vec<&str> = reply.trim().lines().collect();
    if lines
        .first()
        .is_some_and(|l| l.trim_end().ends_with(':') && l.len() < 80)
    {
        lines.remove(0);
    }
    let mut body: Vec<&str> = vec![];
    for line in lines {
        let t = line.trim();
        if body.is_empty() && (t.is_empty() || t.starts_with("```")) {
            continue;
        }
        if !body.is_empty() && t.starts_with("```") {
            break;
        }
        body.push(line);
    }
    let summary = body
        .first()
        .map(|l| l.trim().trim_matches(['"', '`']).trim().to_string())
        .unwrap_or_default();
    let description = body.get(1..).unwrap_or(&[]).join("\n").trim().to_string();
    (summary, description)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_reply_splits_into_summary_and_description() {
        assert_eq!(
            split_commit_message(
                "Here is the commit message:\n```\nAdd retry\n\n- Retry login\n```"
            ),
            ("Add retry".into(), "- Retry login".into())
        );
        assert_eq!(
            split_commit_message("\"Fix typo\""),
            ("Fix typo".into(), String::new())
        );
        assert_eq!(clip("héllo", 2), "hé");
    }
}
