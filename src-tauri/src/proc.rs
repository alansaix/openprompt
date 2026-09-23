//! Child processes that don't flash a console window.

use std::ffi::{OsStr, OsString};
use std::path::Path;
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
    let program = launch_program(program.as_ref());
    // A `.cmd` shim is cmd.exe. Connecting an agent runs several of them
    // (`--version`, then the adapter), and each one paints a console for a
    // frame even with CREATE_NO_WINDOW. The shim's only job is to run node
    // on a script, so do that directly and cmd.exe never starts.
    #[allow(unused_mut)]
    let mut cmd = match node_from_shim(Path::new(&program)) {
        Some((node, script)) => {
            let mut cmd = Command::new(node);
            cmd.arg(script);
            cmd
        }
        None => Command::new(program),
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.stdin(Stdio::null());
    }
    cmd
}

/// Program to actually spawn. On Windows, npm and nvm lay a Unix script with
/// no extension next to `name.cmd`. CreateProcess on that script fails with
/// os error 193 (`%1 is not a valid Win32 application`). The `.cmd` sibling
/// is the launcher.
fn launch_program(program: &OsStr) -> OsString {
    #[cfg(windows)]
    {
        return runnable(program);
    }
    #[cfg(not(windows))]
    {
        program.to_os_string()
    }
}

/// If `program` is an extensionless file and a `.cmd` / `.bat` / `.exe`
/// sibling exists, return that sibling. Otherwise return `program`.
pub(crate) fn runnable(program: &OsStr) -> OsString {
    let path = Path::new(program);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("exe")
        || ext.eq_ignore_ascii_case("cmd")
        || ext.eq_ignore_ascii_case("bat")
        || !path.is_file()
    {
        return program.to_os_string();
    }
    for ext in ["cmd", "bat", "exe"] {
        let sibling = path.with_extension(ext);
        if sibling.is_file() {
            return sibling.into_os_string();
        }
    }
    program.to_os_string()
}

/// npm / nvm `.cmd` shims are a few lines of cmd that run `node.exe` on a
/// `.js` file. Returns `(node, script)` when that is what the file does.
fn node_from_shim(program: &Path) -> Option<(OsString, OsString)> {
    let ext = program.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("cmd") && !ext.eq_ignore_ascii_case("bat") {
        return None;
    }
    let dir = program.parent()?;
    let text = String::from_utf8_lossy(&std::fs::read(program).ok()?).into_owned();
    let mut dp0 = dir.to_string_lossy().into_owned();
    if !dp0.ends_with(std::path::MAIN_SEPARATOR) {
        dp0.push(std::path::MAIN_SEPARATOR);
    }
    let script = quoted_js(&text)?;
    let script = script
        .replace("%~dp0%", &dp0)
        .replace("%~dp0", &dp0)
        .replace("%dp0%", &dp0);
    let script = collapse_seps(&script.replace('\\', std::path::MAIN_SEPARATOR_STR));
    let script = Path::new(&script);
    if !script.is_file() {
        return None;
    }
    let node = dir.join("node.exe");
    let node = if node.is_file() {
        node.into_os_string()
    } else {
        OsString::from("node")
    };
    Some((node, script.as_os_str().to_os_string()))
}

/// Last quoted path ending in `.js` — the line the shim actually runs.
fn quoted_js(text: &str) -> Option<String> {
    let mut last = None;
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('"') else { break };
        let inner = &rest[..end];
        if inner.len() > 3 && inner.to_ascii_lowercase().ends_with(".js") {
            last = Some(inner.to_string());
        }
        rest = &rest[end + 1..];
    }
    last
}

fn collapse_seps(path: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    let mut out = String::with_capacity(path.len());
    let mut prev = false;
    for c in path.chars() {
        if c == '/' || c == '\\' {
            if !prev {
                out.push(sep);
            }
            prev = true;
        } else {
            out.push(c);
            prev = false;
        }
    }
    out
}

#[cfg(test)]
mod runnable_tests {
    use super::runnable;
    use std::ffi::OsStr;

    /// nvm-windows installs `claude-agent-acp` (a shell script) beside
    /// `claude-agent-acp.cmd`. Spawning the script is os error 193.
    #[test]
    fn an_extensionless_shim_uses_its_cmd_sibling() {
        let dir = std::env::temp_dir().join(format!("op-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude-agent-acp");
        let cmd = dir.join("claude-agent-acp.cmd");
        std::fs::write(&script, "#!/usr/bin/env node\n").unwrap();
        std::fs::write(&cmd, "@echo off\r\n").unwrap();
        assert_eq!(runnable(script.as_os_str()), OsStr::new(&cmd));
        assert_eq!(runnable(cmd.as_os_str()), OsStr::new(&cmd));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The shim OpenPrompt used to hand to CreateProcess, which opens cmd.exe.
    #[test]
    fn a_cmd_shim_is_node_and_its_script() {
        let dir = std::env::temp_dir().join(format!("op-cmd-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let js = dir.join("node_modules").join("pkg").join("bin.js");
        std::fs::create_dir_all(js.parent().unwrap()).unwrap();
        std::fs::write(&js, "console.log(1)\n").unwrap();
        std::fs::write(dir.join("node.exe"), "").unwrap();
        let cmd = dir.join("claude-agent-acp.cmd");
        std::fs::write(
            &cmd,
            "@ECHO off\r\n\"%_prog%\" \"%dp0%\\node_modules\\pkg\\bin.js\" %*\r\n",
        )
        .unwrap();
        let (node, script) = super::node_from_shim(&cmd).unwrap();
        assert_eq!(node, dir.join("node.exe").as_os_str());
        assert_eq!(script, js.as_os_str());
        let _ = std::fs::remove_dir_all(&dir);
    }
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
