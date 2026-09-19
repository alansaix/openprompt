//! VS Code's screen reader optimized mode, which Enhance needs on Windows.
//!
//! VS Code's chat box is a Monaco editor, and Monaco only puts its text in
//! the accessibility tree in screen reader optimized mode. Otherwise the
//! focused node is a placeholder that says "The editor is not accessible at
//! this time" and nothing names it the chat input, so there is no draft to read
//! and no label that marks it as a chat box.
//!
//! On a Mac the watcher never sees that: setting `AXManualAccessibility` makes
//! Electron report an assistive client, and VS Code (`accessibilitySupport:
//! auto`) switches the mode on by itself. Electron on Windows asks only the
//! system-wide screen reader flag, once per window, and an IAccessible2 or UIA
//! client does not move it. What is left is VS Code's own setting - the one
//! Shift+Alt+F1 writes. The watcher turns it on the first time it meets the
//! hidden chat box, so Windows behaves as a Mac does without a trip to
//! Settings; the switch there turns it back off, and that choice is kept.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// The VS Code setting, as it is spelled in `settings.json`.
pub const SETTING: &str = "editor.accessibilitySupport";

/// The (lowercased) name VS Code gives a Monaco editor - its chat box
/// included - while screen reader optimized mode is off.
#[cfg_attr(not(windows), allow(dead_code))]
pub const INACCESSIBLE: &str = "not accessible at this time";

/// The watcher saw VS Code's placeholder since the mode was last turned on.
static BLOCKED: AtomicBool = AtomicBool::new(false);

/// Record that VS Code hid its chat box; true the first time, for one log line.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn note_blocked() -> bool {
    !BLOCKED.swap(true, Ordering::Relaxed)
}

/// VS Code let a chat box be read, so whatever blocked it is gone.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn note_readable() {
    BLOCKED.store(false, Ordering::Relaxed);
}

pub fn blocked() -> bool {
    BLOCKED.load(Ordering::Relaxed)
}

/// The user `settings.json` of every VS Code build that has run here:
/// Stable and Insiders keep separate ones.
fn settings_files() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let Some(appdata) = std::env::var_os("APPDATA") else {
            return vec![];
        };
        let appdata = PathBuf::from(appdata);
        ["Code", "Code - Insiders"]
            .iter()
            .map(|build| appdata.join(build).join("User"))
            .filter(|dir| dir.is_dir())
            .map(|dir| dir.join("settings.json"))
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

/// The user's own choice from Settings: `"on"`, `"off"`, or nothing yet.
const CHOICE_KEY: &str = "vscodeA11y";

fn choice() -> Option<String> {
    crate::store::read_store()["settings"][CHOICE_KEY]
        .as_str()
        .map(str::to_string)
}

/// Turn the mode on for the watcher, unless the user switched it off in
/// Settings. True when it is on afterwards.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn enable_automatically() -> Result<bool, String> {
    if choice().as_deref() == Some("off") {
        return Ok(false);
    }
    set(true)
}

/// The Settings switch: apply it and remember it, so an "off" is not undone
/// the next time the watcher meets the hidden chat box.
pub fn choose(on: bool) -> Result<bool, String> {
    let now = set(on)?;
    let value = if on { "on" } else { "off" };
    crate::store::update(|store| {
        store["settings"][CHOICE_KEY] = serde_json::Value::from(value);
        Ok(())
    })?;
    Ok(now)
}

/// Whether there is a VS Code to switch the mode on for.
pub fn installed() -> bool {
    !settings_files().is_empty()
}

/// On when every VS Code build here has the mode on.
pub fn is_on() -> bool {
    let files = settings_files();
    !files.is_empty()
        && files.iter().all(|f| {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            value_of(&text).as_deref() == Some("on")
        })
}

/// Turn the mode on (`"on"`) or give it back to VS Code (`"auto"`) in every
/// build's settings. VS Code watches the file, so it applies without a restart.
pub fn set(on: bool) -> Result<bool, String> {
    let files = settings_files();
    if files.is_empty() {
        return Err("VS Code has not been run on this computer yet.".into());
    }
    for file in &files {
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("Could not read {}: {e}", file.display())),
        };
        let next = if on {
            with_value(&text, "on")?
        } else if value_of(&text).as_deref() == Some("on") {
            with_value(&text, "auto")?
        } else {
            continue;
        };
        if next != text {
            std::fs::write(file, next)
                .map_err(|e| format!("Could not write {}: {e}", file.display()))?;
        }
    }
    // BLOCKED is left for the watcher to clear when it reads the chat box:
    // VS Code takes a moment to switch, and clearing it here made the watcher
    // take the same notice for news, log it and write the file again.
    Ok(is_on())
}

// ---- settings.json, edited as text ----
//
// It is JSONC: comments and trailing commas are allowed, and a user's file is
// theirs. A parse and re-serialize would drop every comment, so this finds the
// one key and changes only the characters of its value, or adds one line.

/// A top-level string property of a JSONC object: byte ranges of the key's
/// contents and of the value's contents (both without quotes).
struct Prop {
    key: std::ops::Range<usize>,
    value: Option<std::ops::Range<usize>>,
}

/// The significant tokens of `text`, skipping comments: the position of the
/// top-level object's `{`, and every top-level property whose value is a string.
fn scan(text: &str) -> (Option<usize>, Vec<Prop>) {
    let b = text.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    let mut open = None;
    let mut props: Vec<Prop> = vec![];
    // A top-level key string just read, waiting for its `:` and value.
    let mut pending_key: Option<std::ops::Range<usize>> = None;
    let mut after_colon = false;

    let read_string = |start: usize| -> usize {
        // `start` is the opening quote; returns the index of the closing one.
        let mut j = start + 1;
        while j < b.len() {
            match b[j] {
                b'\\' => j += 2,
                b'"' => return j,
                _ => j += 1,
            }
        }
        b.len()
    };

    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            b'"' => {
                let end = read_string(i);
                if depth == 1 {
                    if after_colon {
                        if let Some(key) = pending_key.take() {
                            props.push(Prop {
                                key,
                                value: Some(i + 1..end),
                            });
                        }
                        after_colon = false;
                    } else if pending_key.is_none() {
                        pending_key = Some(i + 1..end);
                    }
                }
                i = end + 1;
                continue;
            }
            b':' if depth == 1 => after_colon = pending_key.is_some(),
            b'{' | b'[' => {
                if depth == 0 && b[i] == b'{' && open.is_none() {
                    open = Some(i);
                }
                if depth == 1 && after_colon {
                    // An object or array value: the key is not a string setting.
                    if let Some(key) = pending_key.take() {
                        props.push(Prop { key, value: None });
                    }
                    after_colon = false;
                }
                depth += 1;
            }
            b'}' | b']' => {
                // The last property's value was a number, boolean or null.
                if depth == 1 {
                    if let Some(key) = pending_key.take() {
                        props.push(Prop { key, value: None });
                    }
                    after_colon = false;
                }
                depth = depth.saturating_sub(1);
            }
            b',' if depth == 1 => {
                // A number, boolean or null value ended.
                if let Some(key) = pending_key.take() {
                    props.push(Prop { key, value: None });
                }
                after_colon = false;
            }
            _ => {}
        }
        i += 1;
    }
    (open, props)
}

/// The setting's value in `text`, if it is there as a string.
fn value_of(text: &str) -> Option<String> {
    let (_, props) = scan(text);
    props
        .iter()
        .find(|p| &text[p.key.clone()] == SETTING)
        .and_then(|p| p.value.clone())
        .map(|v| text[v].to_string())
}

/// `text` with the setting set to `value`: its value replaced where it is
/// already a string, or a line added at the top of the object.
fn with_value(text: &str, value: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Ok(format!("{{\n    \"{SETTING}\": \"{value}\"\n}}\n"));
    }
    let (open, props) = scan(text);
    if let Some(p) = props.iter().find(|p| &text[p.key.clone()] == SETTING) {
        let Some(v) = p.value.clone() else {
            return Err(format!(
                "\"{SETTING}\" in VS Code's settings.json is not a string; set it to \"{value}\" there."
            ));
        };
        return Ok(format!("{}{value}{}", &text[..v.start], &text[v.end..]));
    }
    let Some(open) = open else {
        return Err("VS Code's settings.json is not a JSON object.".into());
    };
    // Match the file's indent; add a comma unless the object is empty.
    let rest = &text[open + 1..];
    let indent = rest
        .lines()
        .skip(1)
        .find(|l| !l.trim().is_empty())
        .map(|l| &l[..l.len() - l.trim_start().len()])
        .filter(|i| !i.is_empty())
        .unwrap_or("    ");
    let empty = props.is_empty() && rest.trim_start().starts_with('}');
    let comma = if empty { "" } else { "," };
    Ok(format!(
        "{}\n{indent}\"{SETTING}\": \"{value}\"{comma}{}",
        &text[..open + 1],
        rest
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_gets_just_the_setting() {
        let out = with_value("", "on").unwrap();
        assert_eq!(value_of(&out).as_deref(), Some("on"));
        assert!(serde_json::from_str::<serde_json::Value>(&out).is_ok());
    }

    #[test]
    fn the_setting_is_added_at_the_top_keeping_everything_else() {
        let text = "{\n    // mine\n    \"workbench.startupEditor\": \"none\"\n}";
        let out = with_value(text, "on").unwrap();
        assert_eq!(
            out,
            "{\n    \"editor.accessibilitySupport\": \"on\",\n    // mine\n    \"workbench.startupEditor\": \"none\"\n}"
        );
        assert_eq!(value_of(&out).as_deref(), Some("on"));
    }

    #[test]
    fn an_empty_object_gets_no_trailing_comma() {
        let out = with_value("{}", "on").unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&out).is_ok());
        assert_eq!(value_of(&out).as_deref(), Some("on"));
    }

    #[test]
    fn tabs_stay_tabs() {
        let out = with_value("{\n\t\"a\": 1\n}", "on").unwrap();
        assert!(out.contains("\n\t\"editor.accessibilitySupport\": \"on\","));
    }

    #[test]
    fn an_existing_value_is_replaced_in_place() {
        let text = "{\n  \"editor.accessibilitySupport\": \"off\", // why\n  \"x\": [1, {\"editor.accessibilitySupport\": \"nested\"}]\n}";
        assert_eq!(value_of(text).as_deref(), Some("off"));
        let out = with_value(text, "on").unwrap();
        assert_eq!(out, text.replacen("\"off\"", "\"on\"", 1));
        assert!(out.contains("\"nested\""), "only the top-level key moves");
    }

    #[test]
    fn keys_inside_comments_and_nested_objects_are_ignored() {
        let text = "{\n  // \"editor.accessibilitySupport\": \"on\"\n  /* \"editor.accessibilitySupport\": \"on\" */\n  \"a\": {\"editor.accessibilitySupport\": \"on\"}\n}";
        assert_eq!(value_of(text), None);
        let out = with_value(text, "on").unwrap();
        assert_eq!(value_of(&out).as_deref(), Some("on"));
    }

    #[test]
    fn values_after_other_kinds_of_values_are_found() {
        let text = "{\"n\": 3, \"b\": true, \"o\": {\"k\": \"v\"}, \"editor.accessibilitySupport\": \"auto\"}";
        assert_eq!(value_of(text).as_deref(), Some("auto"));
    }

    #[test]
    fn a_non_string_value_is_refused_rather_than_clobbered() {
        assert!(with_value("{\"editor.accessibilitySupport\": 1}", "on").is_err());
    }
}
