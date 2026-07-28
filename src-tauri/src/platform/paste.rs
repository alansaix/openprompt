//! Cross-platform select-all + paste (Enhance write-back fallback).
//!
//! macOS: CGEvent + pbcopy — safe from a background thread.
//! Windows/Linux: enigo (Control+A / Control+V).

/// Replace the focused field by Select-All + Paste, restoring the clipboard after.
pub fn paste_replace(text: &str) {
    #[cfg(target_os = "macos")]
    paste_replace_macos(text);
    #[cfg(not(target_os = "macos"))]
    paste_replace_enigo(text);
}

#[cfg(target_os = "macos")]
fn paste_replace_macos(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let saved = Command::new("pbpaste")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }

    // ⌘A then ⌘V via CGEvent — must NOT use enigo here: TSM APIs assert
    // main-queue and crash when called from the enhance worker thread.
    key_with_cmd(0); // A
    std::thread::sleep(std::time::Duration::from_millis(40));
    key_with_cmd(9); // V
    std::thread::sleep(std::time::Duration::from_millis(120));

    if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(saved.as_bytes());
        }
        let _ = child.wait();
    }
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

    let mut saved = String::new();
    if let Ok(mut cb) = Clipboard::new() {
        saved = cb.get_text().unwrap_or_default();
        let _ = cb.set_text(text);
    }
    std::thread::sleep(std::time::Duration::from_millis(40));
    if let Ok(mut enigo) = Enigo::new(&Settings::default()) {
        let _ = enigo.key(Key::Control, Direction::Press);
        let _ = enigo.key(Key::Unicode('a'), Direction::Click);
        let _ = enigo.key(Key::Control, Direction::Release);
        std::thread::sleep(std::time::Duration::from_millis(40));
        let _ = enigo.key(Key::Control, Direction::Press);
        let _ = enigo.key(Key::Unicode('v'), Direction::Click);
        let _ = enigo.key(Key::Control, Direction::Release);
    }
    std::thread::sleep(std::time::Duration::from_millis(120));
    if let Ok(mut cb) = Clipboard::new() {
        let _ = cb.set_text(&saved);
    }
}
