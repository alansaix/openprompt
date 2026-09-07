//! Shared IDE names / chat-vs-editor label hints for Enhance watchers.
#![cfg_attr(target_os = "macos", allow(dead_code))]

/// (frontmost process / window name match, source tag)
pub const WATCHED: [(&str, &str); 3] = [
    ("Claude", "claude"),
    ("Cursor", "cursor"),
    ("Antigravity", "antigravity"),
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

pub const EDITOR_HINTS: [&str; 6] = [
    "monaco",
    "minimap",
    "terminal",
    "codemirror",
    "suggest-widget",
    "code editor",
];

/// Claude = chat-only app. Cursor/Antigravity = chat-hint filter.
pub fn is_prompt_box(app_name: &str, label: &str) -> bool {
    let label = label.to_lowercase();
    if EDITOR_HINTS.iter().any(|k| label.contains(k)) {
        return false;
    }
    app_name.eq_ignore_ascii_case("Claude") || CHAT_HINTS.iter().any(|k| label.contains(k))
}

pub fn match_watched(front_name: &str) -> Option<&'static str> {
    let lower = front_name.to_lowercase();
    WATCHED
        .iter()
        .find(|(n, _)| lower.contains(&n.to_lowercase()))
        .map(|(n, _)| *n)
}

/// One line from the Linux AT-SPI helper: `pid \t app \t role+name \t text`,
/// with newlines in the draft escaped so a turn stays on one line.
///
/// `None` for the helper's idle line and for anything focused in an app we do
/// not watch - the draft of a browser or a terminal is not ours to read.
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
}
