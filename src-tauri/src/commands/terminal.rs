//! Agent CLIs in terminal tabs beside the OpenPrompt chat.

use serde_json::Value;
use tauri::ipc::Channel;

/// Start `agent`'s CLI in `cwd`; its output streams to `output`, then `{exit}`.
/// With `login`, the CLI's own sign-in runs instead of its prompt.
#[tauri::command(async)]
pub fn terminal_open(
    agent: String,
    cwd: String,
    cols: u16,
    rows: u16,
    login: Option<bool>,
    output: Channel,
) -> Result<Value, String> {
    crate::pty::open(&agent, &cwd, cols, rows, login.unwrap_or(false), output)
}

#[tauri::command(async)]
pub fn terminal_write(id: u32, data: String) -> Result<(), String> {
    crate::pty::write(id, &data)
}

#[tauri::command(async)]
pub fn terminal_resize(id: u32, cols: u16, rows: u16) -> Result<(), String> {
    crate::pty::resize(id, cols, rows)
}

#[tauri::command(async)]
pub fn terminal_close(id: u32) {
    crate::pty::close(id)
}
