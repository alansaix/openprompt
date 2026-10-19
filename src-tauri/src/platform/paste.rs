//! Cross-platform select-all + paste for Enhance write-back.

/// Replace the focused field by Select-All + Paste, restoring the clipboard after.
pub fn paste_replace(text: &str) {
    #[cfg(target_os = "macos")]
    paste_replace_macos(text);
    #[cfg(not(target_os = "macos"))]
    paste_replace_enigo(text);
}

/// Leave `text` on the clipboard for the user to paste themselves - the
/// write-back when the IDE would not come forward, where ⌘A/⌘V into whatever
/// was in front instead would have been worse than doing nothing.
pub fn copy_text(text: &str) {
    #[cfg(target_os = "macos")]
    pbcopy(text);
    #[cfg(not(target_os = "macos"))]
    {
        let text = text.to_owned();
        std::thread::spawn(move || {
            let Ok(mut cb) = arboard::Clipboard::new() else {
                return;
            };
            // X11 serves the selection from the owning process, so this has to
            // stay alive until the user has pasted and something else takes the
            // clipboard over; `wait()` blocks for exactly that long.
            #[cfg(target_os = "linux")]
            {
                use arboard::SetExtLinux;
                let _ = cb.set().wait().text(text);
            }
            #[cfg(not(target_os = "linux"))]
            let _ = cb.set_text(text);
        });
    }
}

#[cfg(target_os = "macos")]
fn pbcopy(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
}

#[cfg(target_os = "macos")]
fn paste_replace_macos(text: &str) {
    let saved = std::process::Command::new("pbpaste")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    pbcopy(text);

    // ⌘A/⌘V via CGEvent, not enigo: TSM APIs crash off the main queue.
    key_with_cmd(0); // A
    std::thread::sleep(std::time::Duration::from_millis(40));
    key_with_cmd(9); // V
    std::thread::sleep(std::time::Duration::from_millis(120));

    pbcopy(&saved);
}

#[cfg(target_os = "macos")]
fn key_with_cmd(keycode: u16) {
    use std::ffi::c_void;
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            keycode: u16,
            keydown: bool,
        ) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CFRelease(cf: *const c_void);
    }
    const CMD_FLAG: u64 = 1 << 20; // kCGEventFlagMaskCommand
    unsafe {
        for down in [true, false] {
            let ev = CGEventCreateKeyboardEvent(std::ptr::null(), keycode, down);
            if ev.is_null() {
                continue;
            }
            CGEventSetFlags(ev, CMD_FLAG);
            CGEventPost(0, ev); // kCGHIDEventTap
            CFRelease(ev);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn paste_replace_enigo(text: &str) {
    use arboard::Clipboard;
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    // One `Clipboard`, held across the paste. On X11 the selection is served by
    // the owning process: dropping it hands off to a clipboard manager, and on a
    // desktop without one the text is simply gone before Ctrl+V reads it.
    let Ok(mut cb) = Clipboard::new() else { return };
    let saved = cb.get_text().unwrap_or_default();
    if cb.set_text(text).is_err() {
        return; // nothing to paste; leave the field alone rather than clearing it
    }
    std::thread::sleep(std::time::Duration::from_millis(40));
    if let Ok(mut enigo) = Enigo::new(&Settings::default()) {
        let _ = enigo.key(Key::Control, Direction::Press);
        let _ = enigo.key(select_all_key(), Direction::Click);
        let _ = enigo.key(Key::Control, Direction::Release);
        std::thread::sleep(std::time::Duration::from_millis(40));
        let _ = enigo.key(Key::Control, Direction::Press);
        let _ = enigo.key(paste_key(), Direction::Click);
        let _ = enigo.key(Key::Control, Direction::Release);
    }
    std::thread::sleep(std::time::Duration::from_millis(120));
    // Put the user's clipboard back before this owner goes away.
    let _ = cb.set_text(&saved);
}

/// `Key::A` / `Key::V` exist only on Windows. Linux takes the character.
#[cfg(target_os = "windows")]
fn select_all_key() -> enigo::Key {
    enigo::Key::A
}
#[cfg(all(unix, not(target_os = "macos")))]
fn select_all_key() -> enigo::Key {
    enigo::Key::Unicode('a')
}
#[cfg(target_os = "windows")]
fn paste_key() -> enigo::Key {
    enigo::Key::V
}
#[cfg(all(unix, not(target_os = "macos")))]
fn paste_key() -> enigo::Key {
    enigo::Key::Unicode('v')
}
