//! Child processes that don't flash a console window.

use std::ffi::OsStr;
use std::process::Command;

/// `CREATE_NO_WINDOW` - the child gets no console of its own.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A [`Command`] that runs without opening a console window.
///
/// OpenPrompt is a GUI process and has no console. Windows hands a
/// console-*subsystem* child one anyway and puts it on screen: `git.exe`,
/// `agy.exe`, and every npm `.cmd` shim (which runs through `cmd.exe`). The
/// Agent and Applications tabs ask each installed CLI for its `--version` and
/// poll git as they open, so that arrived as a burst of windows flashing open
/// and shut.
///
/// The flag suppresses only the console. Stdio is still piped or inherited
/// exactly as the caller sets it, so output capture is unaffected - which is
/// why this is safe to use for every spawn rather than only the noisy ones.
/// Off Windows it is a plain `Command::new`.
///
/// On Windows, stdin starts as null. A GUI process has no console; leaving
/// stdin inherited makes Windows allocate one for `cmd.exe`, `git.exe`, and
/// npm `.cmd` shims even with `CREATE_NO_WINDOW`, which is the window that
/// flashes open and shut. `output()` still captures stdout and stderr.
/// Callers that need a pipe set it afterwards.
///
/// Use this instead of `Command::new` for anything that can run on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.stdin(Stdio::null());
    }
    cmd
}

#[cfg(all(test, windows))]
mod tests {
    use std::process::Stdio;

    /// The flag must not disturb stdio: these processes are spawned for their
    /// output, and a silent regression here would be worse than the flashing.
    #[test]
    fn output_is_still_captured() {
        let out = super::command("cmd")
            .args(["/C", "echo", "hello"])
            .stdin(Stdio::null())
            .output()
            .expect("spawns");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello");
    }

    /// And a failure still reports through stderr and the exit status.
    #[test]
    fn failures_still_surface() {
        let out = super::command("cmd")
            .args(["/C", "exit", "3"])
            .stdin(Stdio::null())
            .output()
            .expect("spawns");
        assert_eq!(out.status.code(), Some(3));
    }
}
