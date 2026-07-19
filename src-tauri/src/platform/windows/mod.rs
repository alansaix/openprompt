//! Windows Enhance: UI Automation focused text + paste fallback.

use crate::enhance;
use crate::platform::shared::{is_prompt_box, match_watched};
use crate::store::read_store;

/// Try to set the focused element's value via UI Automation.
pub fn set_focused_value(text: &str) -> bool {
    set_focused_value_inner(text).unwrap_or(false)
}

fn set_focused_value_inner(text: &str) -> Result<bool, ()> {
    use uiautomation::patterns::UIValuePattern;
    use uiautomation::UIAutomation;
    let automation = UIAutomation::new().map_err(|_| ())?;
    let el = automation.get_focused_element().map_err(|_| ())?;
    let pattern: UIValuePattern = el.get_pattern().map_err(|_| ())?;
    pattern.set_value(text).map_err(|_| ())?;
    Ok(true)
}

fn focused_draft() -> Option<(i32, String, String, String)> {
    use uiautomation::patterns::UIValuePattern;
    use uiautomation::types::ControlType;
    use uiautomation::UIAutomation;

    let automation = UIAutomation::new().ok()?;
    let el = automation.get_focused_element().ok()?;
    let pid = el.get_process_id().ok()? as i32;
    let app = process_name(pid)?;
    let app_key = match_watched(&app)?;

    let mut label = String::new();
    if let Ok(n) = el.get_name() {
        label.push_str(&n);
        label.push(' ');
    }
    if let Ok(aid) = el.get_automation_id() {
        label.push_str(&aid);
        label.push(' ');
    }
    if let Ok(ct) = el.get_control_type() {
        label.push_str(&format!("{ct:?}"));
    }
    let label = label.to_lowercase();

    let mut text = String::new();
    if let Ok(pattern) = el.get_pattern::<UIValuePattern>() {
        text = pattern.get_value().unwrap_or_default();
    }
    if text.is_empty() {
        // some editors expose LegacyIAccessible value via name only
        text = el.get_name().unwrap_or_default();
    }
    // skip pure control-type-only labels with empty value
    let role_ok = matches!(
        el.get_control_type().ok(),
        Some(ControlType::Edit) | Some(ControlType::Document) | Some(ControlType::Text)
    );
    if text.trim().is_empty() && !role_ok {
        return None;
    }
    Some((pid, app_key.to_string(), text, label))
}

fn process_name(pid: i32) -> Option<String> {
    let out = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!("(Get-Process -Id {pid} -ErrorAction SilentlyContinue).ProcessName"),
        ])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Poll focused chat draft and arm/disarm the tray Enhance item.
pub fn spawn_watcher(handle: tauri::AppHandle) {
    fn refresh_if(changed: bool, handle: &tauri::AppHandle) {
        if changed {
            crate::tray::refresh(handle);
        }
    }
    std::thread::spawn(move || {
        let mut miss: u8 = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let ax_on = read_store()["settings"]["engines"]["ax"].as_bool() != Some(false);
            if !ax_on {
                refresh_if(enhance::disarm(), &handle);
                continue;
            }
            match focused_draft() {
                Some((pid, app, text, label)) => {
                    miss = 0;
                    let text = if is_prompt_box(&app, &label) {
                        text.trim().to_string()
                    } else {
                        String::new()
                    };
                    let eligible =
                        text.len() >= enhance::MIN_CHARS && !text.starts_with('/');
                    if eligible {
                        refresh_if(enhance::arm(pid, &text), &handle);
                    } else {
                        refresh_if(enhance::disarm(), &handle);
                    }
                }
                None => {
                    miss = miss.saturating_add(1);
                    // keep sticky draft through brief focus blips (tray click)
                    if miss >= 4 {
                        refresh_if(enhance::disarm(), &handle);
                    }
                }
            }
        }
    });
}
