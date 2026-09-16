//! Shared IDE names / chat-vs-editor label hints for Enhance watchers.

/// (frontmost process / window name match, source tag)
pub const WATCHED: [(&str, &str); 6] = [
    ("Claude", "claude"),
    ("Cursor", "cursor"),
    ("Antigravity", "antigravity"),
    // Codex Desktop used to ship as Codex.app; the unified app is ChatGPT.app
    // with bundle id com.openai.codex. The Codex VS Code extension is "Code".
    ("Codex", "codex"),
    ("ChatGPT", "codex"),
    // VS Code: Copilot Chat and every other chat participant, Codex included.
    ("Code", "vscode"),
];

pub const CHAT_HINTS: [&str; 16] = [
    "chat",
    "ask",
    "plan",
    "composer",
    "agent",
    "prompt",
    "aislash",
    "message input",
    "message",
    "tiptap",
    "prosemirror",
    "editor-content",
    "chatinput",
    "chat-input",
    "text entry",
    "textarea",
];

pub const EDITOR_HINTS: [&str; 7] = [
    "monaco",
    "minimap",
    "terminal",
    "codemirror",
    "suggest-widget",
    "code editor",
    // VS Code's code editor announces "Press Alt+F1 for Accessibility Options"
    "accessibility options",
];

/// Labels that are a chat box beyond doubt, even where the box is itself a
/// Monaco editor (VS Code's "Chat Input") and would trip [`EDITOR_HINTS`].
const CHAT_SURE: [&str; 2] = ["chat input", "chatinput"];

/// Claude / Codex Desktop / ChatGPT.app are chat UIs. Cursor / Antigravity /
/// VS Code still need a chat-hint so the code editor does not arm Enhance.
pub fn is_prompt_box(app_name: &str, label: &str) -> bool {
    let label = label.to_lowercase();
    if CHAT_SURE.iter().any(|k| label.contains(k)) {
        return true;
    }
    if EDITOR_HINTS.iter().any(|k| label.contains(k)) {
        return false;
    }
    is_chat_only(app_name) || CHAT_HINTS.iter().any(|k| label.contains(k))
}

fn is_chat_only(app_name: &str) -> bool {
    matches!(
        app_name.to_ascii_lowercase().as_str(),
        "claude" | "codex" | "chatgpt"
    )
}

/// The watched app a frontmost process / window name belongs to. Matched on
/// whole words, so "Code - Insiders" and "code.exe" are VS Code while "Xcode"
/// and "Codex" are not.
pub fn match_watched(front_name: &str) -> Option<&'static str> {
    let lower = front_name.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    WATCHED
        .iter()
        .find(|(n, _)| words.iter().any(|w| *w == n.to_lowercase()))
        .map(|(n, _)| *n)
}

/// The prompt-source tag for a watched app name.
// Only the Linux AT-SPI watcher calls this; tests use it everywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn source_of(app_name: &str) -> &'static str {
    WATCHED
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(app_name))
        .map(|(_, s)| *s)
        .unwrap_or("")
}

/// One line from the Linux AT-SPI helper: `pid \t app \t role+name \t text`,
/// with newlines in the draft escaped so a turn stays on one line.
///
/// `None` for the helper's idle line and for anything focused in an app we do
/// not watch - the draft of a browser or a terminal is not ours to read.
// Only the Linux AT-SPI watcher calls this; tests use it everywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_atspi_line(line: &str) -> Option<(i32, &'static str, String, String)> {
    let mut parts = line.splitn(4, '\t');
    let pid: i32 = parts.next()?.trim().parse().ok()?;
    let app = match_watched(parts.next()?)?;
    let label = parts.next()?.to_lowercase();
    // Last field, so a tab typed into the draft survives the split.
    let text = parts.next()?.replace("\\n", "\n");
    Some((pid, app, label, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atspi_lines_split_into_a_watched_app_and_its_draft() {
        let (pid, app, label, text) =
            parse_atspi_line("4242\tCursor\tTextbox chat-input\tfix login\\nand logout")
                .expect("a watched app parses");
        assert_eq!(pid, 4242);
        assert_eq!(app, "Cursor");
        assert!(is_prompt_box(app, &label));
        assert_eq!(text, "fix login\nand logout");

        // The draft is the last field, so a tab in it is not a field break.
        assert_eq!(
            parse_atspi_line("1\tClaude\tentry\ta\tb").map(|t| t.3),
            Some("a\tb".to_string())
        );
        // Someone else's text box, and the helper's idle line.
        assert!(parse_atspi_line("1\tFirefox\tentry\thello").is_none());
        assert!(parse_atspi_line("").is_none());
    }

    #[test]
    fn watched_names_match_whole_words() {
        assert_eq!(match_watched("Code"), Some("Code"));
        assert_eq!(match_watched("Code - Insiders"), Some("Code"));
        assert_eq!(match_watched("code.exe"), Some("Code"));
        assert_eq!(match_watched("Codex"), Some("Codex"));
        assert_eq!(match_watched("ChatGPT"), Some("ChatGPT"));
        assert_eq!(match_watched("ChatGPT.exe"), Some("ChatGPT"));
        assert_eq!(match_watched("Cursor Helper (Renderer)"), Some("Cursor"));
        assert_eq!(match_watched("Xcode"), None);
        assert_eq!(match_watched("Firefox"), None);
        assert_eq!(source_of("Code"), "vscode");
        assert_eq!(source_of("Codex"), "codex");
        assert_eq!(source_of("ChatGPT"), "codex");
        assert_eq!(source_of("Nope"), "");
    }

    #[test]
    fn vscode_chat_input_is_a_prompt_box_and_its_editor_is_not() {
        assert!(is_prompt_box("Code", "Chat Input monaco-editor"));
        assert!(!is_prompt_box(
            "Code",
            "Editor content;Press Alt+F1 for Accessibility Options."
        ));
        assert!(is_prompt_box("Codex", "message input"));
        assert!(is_prompt_box("ChatGPT", "text field"));
        assert!(is_prompt_box("Codex", "text field"));
        assert!(!is_prompt_box("ChatGPT", "monaco editor"));
        assert!(!is_prompt_box("Cursor", "monaco editor"));
    }
}
