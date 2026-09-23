//! Shared IDE names / chat-vs-editor label hints for Enhance watchers, and the
//! arming step the three OS watchers feed.

/// How often the watchers look at the focused field.
pub const TICK: std::time::Duration = std::time::Duration::from_millis(200);

/// A watched IDE in front: its process and where it sits in [`WATCHED`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrontApp {
    pub pid: i32,
    idx: usize,
}

impl FrontApp {
    /// The `WATCHED` name: "Cursor", "Code"…
    pub fn name(&self) -> &'static str {
        WATCHED[self.idx].0
    }

    /// The prompt-source tag: "cursor", "vscode"…
    pub fn source(&self) -> &'static str {
        WATCHED[self.idx].1
    }
}

/// The frontmost (pid, process name) resolved to a watched IDE, or None when
/// something else - including our own tray and popup - is in front.
pub fn watched_front(front: Option<(i32, String)>) -> Option<FrontApp> {
    let (pid, name) = front?;
    let matched = match_watched(&name)?;
    let idx = WATCHED.iter().position(|(n, _)| *n == matched)?;
    Some(FrontApp { pid, idx })
}

/// A draft worth arming Enhance for: read from a chat box, past the minimum,
/// and not a "/" command palette. Empty when it is none of those.
pub fn armable<'a>(app_name: &str, label: &str, text: &'a str) -> Option<&'a str> {
    if !is_prompt_box(app_name, label) {
        return None;
    }
    let text = text.trim();
    // A "/" palette, or a draft that is only a file path. Opening the IDE or
    // clicking a file reads that path out of the focused node.
    (text.len() >= crate::enhance::MIN_CHARS && !text.starts_with('/') && !is_path_like(text))
        .then_some(text)
}

/// Arm or disarm Enhance for the focused `(text, label)` of `app`, and rebuild
/// the tray only when availability flipped. Off while the engine is off.
pub fn report_draft(handle: &tauri::AppHandle, app: FrontApp, text: &str, label: &str) {
    let flipped = match armable(app.name(), label, text) {
        Some(text) if crate::store::engine_on("ax") => {
            crate::enhance::arm(app.pid, app.source(), text)
        }
        _ => crate::enhance::disarm(),
    };
    if flipped {
        crate::tray::refresh(handle);
    }
}

/// Drop the armed draft, rebuilding the tray if there was one.
pub fn disarm(handle: &tauri::AppHandle) {
    if crate::enhance::disarm() {
        crate::tray::refresh(handle);
    }
}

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

pub const CHAT_HINTS: [&str; 17] = [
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
    "copilot",
];

/// The label mark of a Monaco editor surface - Cursor's, VS Code's and
/// Antigravity's chat boxes included. Its hidden textarea takes an AX / UIA
/// SetValue without the editor showing it, so those boxes are pasted into.
pub const MONACO: &str = "monaco";

/// The class of the node a Monaco editor focuses once it runs on the
/// EditContext API, as VS Code now does. Its label no longer says "monaco",
/// and a UI Automation SetValue on it misses the editor just the same.
pub const EDIT_CONTEXT: &str = "native-edit-context";

/// Accessibility SetValue updates a hidden node, not the composer the user
/// sees. Those boxes get select-all + paste instead.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
pub fn skip_ax_set(label: &str) -> bool {
    let label = label.to_lowercase();
    [
        MONACO,
        EDIT_CONTEXT,
        "prosemirror",
        "tiptap",
        "editor-content",
    ]
    .iter()
    .any(|k| label.contains(k))
}

/// Codex Desktop (ChatGPT.app) is a web composer. AX/UIA SetValue reports
/// success while the typed prompt stays on screen — same miss as Monaco.
pub fn paste_writeback(source: &str) -> bool {
    source.eq_ignore_ascii_case("codex")
}

pub const EDITOR_HINTS: [&str; 8] = [
    MONACO,
    "minimap",
    "terminal",
    "xterm",
    "codemirror",
    "suggest-widget",
    "code editor",
    // VS Code's code editor announces "Press Alt+F1 for Accessibility Options"
    "accessibility options",
];

/// Labels that are a chat box beyond doubt, even where the box is itself a
/// Monaco editor (VS Code's "Chat Input") and would trip [`EDITOR_HINTS`].
const CHAT_SURE: [&str; 12] = [
    "chat input",
    "chatinput",
    "chat-input",
    "prompt input",
    "promptinput",
    "@ for context",
    "inline chat",
    "composer",
    "aislash",
    "tiptap",
    "prosemirror",
    "editor-content",
];

/// A click that is not the prompt: search, breadcrumbs, the file tab.
const NOT_PROMPT: [&str; 6] = [
    "search",
    "breadcrumb",
    "go to file",
    "quick open",
    "file name",
    "filename",
];

/// Claude / Codex Desktop / ChatGPT.app are chat UIs. Cursor / Antigravity /
/// VS Code still need a chat-hint so the code editor does not arm Enhance.
pub fn is_prompt_box(app_name: &str, label: &str) -> bool {
    let label = label.to_lowercase();
    // Integrated terminal first: its hidden field is `xterm-helper-textarea`,
    // and "textarea" is also a chat hint. Checking chat hints first armed
    // Enhance on whatever was typed in the terminal.
    if is_terminal(&label) {
        return false;
    }
    // A file path is not a chat box, even when the path contains "prompt" or
    // "agent" (this repo, `agent-setup.tsx`). That read is what armed Enhance
    // on opening the IDE or clicking a file, with the path as the draft.
    let fileish = label_is_fileish(&label);
    if !fileish && CHAT_SURE.iter().any(|k| hint_in(&label, k)) {
        return true;
    }
    if fileish || EDITOR_HINTS.iter().any(|k| label.contains(k)) {
        return false;
    }
    if NOT_PROMPT.iter().any(|k| hint_in(&label, k)) {
        return false;
    }
    if CHAT_HINTS.iter().any(|k| hint_in(&label, k)) {
        return true;
    }
    is_chat_only(app_name)
}

/// `hint` matches a whole word, unless it is a phrase (`chat input`,
/// `chat-input`). Substring matching made `prompt` hit `openprompt` and
/// `ask` hit `task`.
fn hint_in(label: &str, hint: &str) -> bool {
    if hint.contains(' ') || hint.contains('-') || hint.contains('@') {
        label.contains(hint)
    } else {
        label
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == hint)
    }
}

fn label_is_fileish(label: &str) -> bool {
    if label.contains('\\') || label.contains("file:") || has_path_slash(label) {
        return true;
    }
    label.split_whitespace().any(|tok| {
        let tok =
            tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != '-' && c != '_');
        looks_like_filename(tok)
    })
}

/// A slash that joins a path (`src/components`, `/Users/x`), not the
/// placeholder "/ for commands".
fn has_path_slash(label: &str) -> bool {
    let b = label.as_bytes();
    let path_char = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'~');
    (b.len() >= 2 && b[0] == b'/' && path_char(b[1]))
        || b.windows(3)
            .any(|w| w[1] == b'/' && path_char(w[0]) && path_char(w[2]))
}

/// The whole draft is a path or a filename, not a sentence that mentions one.
fn is_path_like(text: &str) -> bool {
    let t = text.trim().trim_matches(|c| matches!(c, '"' | '\'' | '`'));
    if t.is_empty() {
        return false;
    }
    if t.starts_with('/')
        || t.starts_with('\\')
        || t.starts_with('~')
        || t.starts_with("file:")
        || t.starts_with("vscode-file:")
        || t.starts_with("vscode://")
    {
        return true;
    }
    let b = t.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
    {
        return true;
    }
    if !t.chars().any(char::is_whitespace) {
        return t.contains('/') || t.contains('\\') || looks_like_filename(t);
    }
    // Breadcrumb: `src / components / agent-setup.tsx`, `src › components › file.tsx`.
    let parts: Vec<&str> = t
        .split(|c| matches!(c, '/' | '\\' | '›' | '»' | '>' | '|'))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            !p.chars().any(char::is_whitespace)
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        })
}

fn looks_like_filename(tok: &str) -> bool {
    const EXTS: &[&str] = &[
        "ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "java", "json", "md", "css",
        "html", "vue", "svelte", "toml", "yaml", "yml", "txt", "xml", "swift", "kt", "c", "h",
        "cpp", "hpp", "rb", "php", "sh", "sql", "scss", "less", "lock", "cs", "gradle",
    ];
    let Some((name, ext)) = tok.rsplit_once('.') else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    !name.is_empty()
        && name.chars().any(|c| c.is_ascii_alphanumeric())
        && EXTS.contains(&ext.as_str())
}

fn is_terminal(label: &str) -> bool {
    label.contains("terminal") || label.contains("xterm")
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

/// One line from the Linux AT-SPI helper: `pid \t app \t role+name \t text`,
/// with newlines in the draft escaped so a turn stays on one line.
///
/// `None` for the helper's idle line and for anything focused in an app we do
/// not watch - the draft of a browser or a terminal is not ours to read.
// Only the Linux AT-SPI watcher calls this; tests use it everywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_atspi_line(line: &str) -> Option<(FrontApp, String, String)> {
    let mut parts = line.splitn(4, '\t');
    let pid: i32 = parts.next()?.trim().parse().ok()?;
    let app = watched_front(Some((pid, parts.next()?.to_string())))?;
    let label = parts.next()?.to_lowercase();
    // Last field, so a tab typed into the draft survives the split.
    let text = parts.next()?.replace("\\n", "\n");
    Some((app, label, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atspi_lines_split_into_a_watched_app_and_its_draft() {
        let (app, label, text) =
            parse_atspi_line("4242\tCursor\tTextbox chat-input\tfix login\\nand logout")
                .expect("a watched app parses");
        assert_eq!(app.pid, 4242);
        assert_eq!(app.name(), "Cursor");
        assert_eq!(app.source(), "cursor");
        assert!(is_prompt_box(app.name(), &label));
        assert_eq!(text, "fix login\nand logout");

        // The draft is the last field, so a tab in it is not a field break.
        assert_eq!(
            parse_atspi_line("1\tClaude\tentry\ta\tb").map(|t| t.2),
            Some("a\tb".to_string())
        );
        // Someone else's text box, and the helper's idle line.
        assert!(parse_atspi_line("1\tFirefox\tentry\thello").is_none());
        assert!(parse_atspi_line("").is_none());
    }

    /// Labels as the Windows watcher builds them from VS Code 1.10x on
    /// UI Automation: name, then class, lowercased.
    #[test]
    fn vscode_on_windows_arms_only_once_it_names_the_chat_box() {
        let long = "create an ios like calendar with a rest backend";
        // Screen reader optimized mode on: the chat box says what it is.
        let chat = "chat input (agent), edit files in your workspace. press enter to send                     out the request. use alt+f1 for chat accessibility help. native-edit-context edit";
        assert_eq!(armable("Code", chat, long), Some(long));
        // Off: the same node is an anonymous notice, in the chat and the editor alike.
        let hidden = "the editor is not accessible at this time. to enable screen reader                       optimized mode, use shift+alt+f1 native-edit-context edit";
        assert!(hidden.contains(crate::platform::vscode::INACCESSIBLE));
        assert_eq!(armable("Code", hidden, hidden), None);
        // The code editor in that mode still never arms.
        let editor =
            "editor content;press alt+f1 for accessibility options. native-edit-context edit";
        assert_eq!(armable("Code", editor, long), None);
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

        let front = |name: &str| watched_front(Some((7, name.to_string())));
        assert_eq!(front("Code").map(|a| a.source()), Some("vscode"));
        assert_eq!(front("Codex").map(|a| a.source()), Some("codex"));
        assert_eq!(front("ChatGPT").map(|a| a.source()), Some("codex"));
        assert_eq!(front("Nope"), None);
        assert_eq!(watched_front(None), None);
    }

    #[test]
    fn a_draft_arms_only_from_a_chat_box_past_the_minimum() {
        let long = "please fix the login redirect loop";
        assert_eq!(armable("Cursor", "chat input", long), Some(long));
        assert_eq!(
            armable("Cursor", "chat input", &format!("  {long}  ")),
            Some(long)
        );
        // The code editor never arms, however long the selection.
        assert_eq!(armable("Cursor", "monaco editor", long), None);
        // Short drafts and "/" palettes stay disarmed.
        assert_eq!(armable("Claude", "text entry", "hi there"), None);
        assert_eq!(
            armable("Claude", "text entry", "/model claude-opus-4"),
            None
        );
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
        // Cursor's agent/composer box is Monaco. Rejecting monaco before the
        // chat hint left Enhance armed in Claude and dead in Cursor.
        assert!(is_prompt_box("Cursor", "Prompt Input monaco-editor"));
        assert!(is_prompt_box(
            "Cursor",
            "Plan, @ for context, / for commands monaco-mouse-cursor-text"
        ));
        assert!(is_prompt_box("Cursor", "composer monaco-editor"));
        assert!(is_prompt_box("Antigravity", "chat-input monaco"));
        assert!(is_prompt_box("Code", "Copilot Chat Input monaco-editor"));
    }

    #[test]
    fn a_file_path_is_not_a_prompt_even_when_its_name_contains_a_chat_word() {
        let path = "/Users/shan/Documents/GitHub/openprompt/src/components/agent-setup.tsx";
        let relative = "src/components/agent-setup.tsx";
        let crumb = "src › components › agent-setup.tsx";
        let win = r"C:\Users\shan\Documents\GitHub\openprompt\src\components\agent-setup.tsx";
        // Opening the IDE, or clicking the editor / a file, focuses this path.
        // "prompt" and "agent" in the path used to count as the chat box.
        assert!(!is_prompt_box("Cursor", &format!("{path} monaco-editor")));
        assert!(!is_prompt_box("Code", &format!("{path} editor")));
        assert!(!is_prompt_box("Cursor", "agent-setup.tsx"));
        assert!(!is_prompt_box("Codex", relative));
        assert!(!is_prompt_box("Claude", path));
        assert_eq!(armable("Cursor", "monaco editor", path), None);
        assert_eq!(armable("Cursor", "Prompt Input monaco-editor", path), None);
        assert_eq!(armable("Cursor", "chat input", relative), None);
        assert_eq!(armable("Code", "chat input", crumb), None);
        assert_eq!(armable("Cursor", "chat input", win), None);
        assert_eq!(armable("Claude", "text field", "agent-setup.tsx"), None);
        // A real sentence that mentions a file still arms.
        let said = "please fix the bug in src/components/agent-setup.tsx";
        assert_eq!(
            armable("Cursor", "Prompt Input monaco-editor", said),
            Some(said)
        );
        assert_eq!(armable("Claude", "text entry", said), Some(said));
    }

    #[test]
    fn the_integrated_terminal_is_not_a_prompt_box() {
        let long = "please fix the login redirect loop";
        // VS Code / Cursor: xterm's hidden textarea is an AXTextArea whose
        // class contains "textarea", which is also a chat hint.
        assert!(!is_prompt_box("Cursor", "xterm-helper-textarea"));
        assert!(!is_prompt_box(
            "Cursor",
            "terminal 2, zsh xterm-helper-textarea"
        ));
        assert!(!is_prompt_box("Code", "terminal 1 textarea"));
        assert!(!is_prompt_box("Code", "terminal input text entry"));
        assert_eq!(armable("Cursor", "xterm-helper-textarea", long), None);
        assert_eq!(armable("Code", "Terminal 1 text area", long), None);
        // Chat boxes that mention monaco still arm.
        assert_eq!(
            armable("Cursor", "Prompt Input monaco-editor", long),
            Some(long)
        );
    }

    #[test]
    fn web_composers_are_pasted_into_not_setvalue() {
        assert!(skip_ax_set("Prompt Input monaco-editor"));
        assert!(skip_ax_set("native-edit-context edit"));
        assert!(skip_ax_set("message input ProseMirror"));
        assert!(skip_ax_set("tiptap editor-content"));
        assert!(!skip_ax_set("text field"));
        assert!(paste_writeback("codex"));
        assert!(paste_writeback("Codex"));
        assert!(!paste_writeback("claude"));
        assert!(!paste_writeback("cursor"));
        assert!(!paste_writeback("vscode"));
    }
}
