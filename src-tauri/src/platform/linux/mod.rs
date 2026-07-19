//! Linux Enhance: AT-SPI via Python/gi when available, paste write-back.

use crate::enhance;
use crate::platform::shared::{is_prompt_box, match_watched};
use crate::store::read_store;

/// Read focused accessible text through pygobject Atspi (optional system dep).
fn focused_draft() -> Option<(i32, String, String, String)> {
    const PY: &str = r#"
import sys
try:
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
except Exception:
    sys.exit(0)
Atspi.init()
acc = Atspi.get_focus()
if acc is None:
    sys.exit(0)
app = acc.get_application()
app_name = (app.get_name() if app else '') or ''
role = (acc.get_role_name() or '')
name = (acc.get_name() or '')
text = ''
try:
    ti = acc.get_text_iface()
    if ti is not None:
        n = ti.get_character_count()
        text = ti.get_text(0, n) or ''
except Exception:
    pass
if not text:
    try:
        text = acc.get_text(0, -1) or ''
    except Exception:
        pass
pid = 0
try:
    pid = int(app.get_process_id()) if app else 0
except Exception:
    pass
label = (role + ' ' + name).replace('\n', ' ')
print(f"{pid}\t{app_name.replace(chr(9),' ').replace(chr(10),' ')}\t{label}\t{text.replace(chr(10),'\\n')}")
"#;
    let out = std::process::Command::new("python3")
        .args(["-c", PY])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut parts = line.splitn(4, '\t');
    let pid: i32 = parts.next()?.parse().ok()?;
    let app_raw = parts.next()?.to_string();
    let label = parts.next()?.to_lowercase();
    let text = parts.next()?.replace("\\n", "\n");
    let app_key = match_watched(&app_raw)?;
    Some((pid, app_key.to_string(), text, label))
}

pub fn spawn_watcher(handle: tauri::AppHandle) {
    fn refresh_if(changed: bool, handle: &tauri::AppHandle) {
        if changed {
            crate::tray::refresh(handle);
        }
    }
    std::thread::spawn(move || {
        let mut miss: u8 = 0;
        let mut warned = false;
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
                    if miss == 20 && !warned {
                        warned = true;
                        // once: help diagnose missing python/atspi
                        let p = crate::paths::app_data_dir().join("mcp.log");
                        if let Ok(mut f) = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(p)
                        {
                            use std::io::Write;
                            let _ = writeln!(
                                f,
                                "{} enhance linux: no AT-SPI focus (install python3-gi gir1.2-atspi-2.0)",
                                crate::store::now_ms()
                            );
                        }
                    }
                    if miss >= 4 {
                        refresh_if(enhance::disarm(), &handle);
                    }
                }
            }
        }
    });
}
