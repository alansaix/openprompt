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
