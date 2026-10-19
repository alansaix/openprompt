// No console window on Windows, in debug builds too. This binary is also the
// Claude Code hook (`--openprompt-claude-hook`), and Cursor runs those hooks
// for its own agent: a console-subsystem debug build opened a console window
// on every tool call. `tauri dev` still shows output - cargo hands the child
// its stdout/stderr handles, and a GUI-subsystem process writes to them.
#![windows_subsystem = "windows"]

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some(openprompt_lib::CLAUDE_HOOK_FLAG) => {
            openprompt_lib::run_claude_hook(args.next());
            return;
        }
        Some(openprompt_lib::MCP_FLAG) => {
            openprompt_lib::run_mcp_server(args);
            return;
        }
        _ => {}
    }
    openprompt_lib::run()
}
