//! Linux Enhance: AT-SPI via Python/gi when available, paste write-back.

use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdout, Command, Stdio};

use crate::enhance;
use crate::platform::shared::{is_prompt_box, parse_atspi_line, source_of};
use crate::store::read_store;

/// How often the helper reports, matching the macOS and Windows watchers.
const TICK_MS: u64 = 250;
/// How long to wait before trying again once AT-SPI has proven unavailable.
/// Without this the watcher spawned a doomed process four times a second for
/// the whole life of the app.
const RETRY_SECS: u64 = 30;

/// A long-lived reader of the focused accessible text.
///
/// It loops inside Python and prints one line per tick, rather than being
/// spawned per poll: a process, a `gi` import and an `Atspi.init()` four times a
/// second is a core's worth of work to learn that the user is in their browser.
/// macOS and Windows get the same answer from a library call.
const PY: &str = r#"
import sys, time
try:
    import gi
    gi.require_version('Atspi', '2.0')
    from gi.repository import Atspi
except Exception as e:
    print('ERR install python3-gi and gir1.2-atspi-2.0 (%s)' % e, flush=True)
    sys.exit(0)
try:
    Atspi.init()
except Exception as e:
    print('ERR Atspi.init failed - is an accessibility bus running? (%s)' % e, flush=True)
    sys.exit(0)

TAB, NL = chr(9), chr(10)

def clean(s):
    return (s or '').replace(TAB, ' ').replace(NL, ' ')

def focused():
    acc = Atspi.get_focus()
    if acc is None:
        return ''
    app = acc.get_application()
    text = ''
    try:
        ti = acc.get_text_iface()
        if ti is not None:
            text = ti.get_text(0, ti.get_character_count()) or ''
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
    label = clean((acc.get_role_name() or '') + ' ' + (acc.get_name() or ''))
    app_name = clean(app.get_name() if app else '')
    # The draft is last, so tabs inside it need no escaping; newlines do.
    return TAB.join([str(pid), app_name, label, text.replace(NL, '\\n')])

while True:
    try:
        line = focused()
    except Exception as e:
        # One bad read must not end the session; the watcher logs it once.
        line = 'ERR %s' % e
    print(line, flush=True)
    time.sleep(%TICK%)
"#;

fn helper_script() -> String {
    PY.replace("%TICK%", &format!("{:.2}", TICK_MS as f64 / 1000.0))
}

fn start_helper() -> Option<(Child, BufReader<ChildStdout>)> {
    let mut child = Command::new("python3")
        .args(["-c", &helper_script()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    Some((child, BufReader::new(out)))
}

fn log_once(warned: &mut bool, msg: &str) {
    if *warned {
        return;
    }
    *warned = true;
    use std::io::Write;
    let p = crate::paths::app_data_dir().join("openprompt.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{} enhance linux: {msg}", crate::store::now_ms());
    }
}

pub fn spawn_watcher(handle: tauri::AppHandle) {
    fn refresh_if(changed: bool, handle: &tauri::AppHandle) {
        if changed {
            crate::tray::refresh(handle);
        }
    }
    std::thread::spawn(move || {
        let mut helper: Option<(Child, BufReader<ChildStdout>)> = None;
        let mut warned = false;
        loop {
            let ax_on = read_store()["settings"]["engines"]["ax"].as_bool() != Some(false);
            if !ax_on {
                // Engine off: stop reading anyone's screen until it is back on.
                if let Some((mut c, _)) = helper.take() {
                    let _ = c.kill();
                }
                refresh_if(enhance::disarm(), &handle);
                std::thread::sleep(std::time::Duration::from_millis(TICK_MS));
                continue;
            }

            let Some((_, reader)) = helper.as_mut() else {
                match start_helper() {
                    Some(h) => helper = Some(h),
                    None => {
                        log_once(
                            &mut warned,
                            "python3 not found - Enhance needs it for AT-SPI",
                        );
                        std::thread::sleep(std::time::Duration::from_secs(RETRY_SECS));
                    }
                }
                continue;
            };

            let mut line = String::new();
            // Blocks until the helper's next tick, so this loop needs no sleep.
            let read = reader.read_line(&mut line).unwrap_or(0);
            if read == 0 {
                // EOF: it exited, which is how it reports that AT-SPI is absent.
                if let Some((mut c, _)) = helper.take() {
                    let _ = c.kill();
                }
                refresh_if(enhance::disarm(), &handle);
                std::thread::sleep(std::time::Duration::from_secs(RETRY_SECS));
                continue;
            }
            let line = line.trim_end_matches('\n');
            if let Some(err) = line.strip_prefix("ERR ") {
                log_once(&mut warned, err);
                refresh_if(enhance::disarm(), &handle);
                continue;
            }

            // Nothing focused, or focused somewhere we do not read.
            let Some((pid, app, label, text)) = parse_atspi_line(line) else {
                refresh_if(enhance::disarm(), &handle);
                continue;
            };
            let text = if is_prompt_box(app, &label) {
                text.trim().to_string()
            } else {
                String::new()
            };
            if text.len() >= enhance::MIN_CHARS && !text.starts_with('/') {
                refresh_if(enhance::arm(pid, source_of(app), &text), &handle);
            } else {
                refresh_if(enhance::disarm(), &handle);
            }
        }
    });
}
