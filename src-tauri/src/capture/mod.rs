//! Capture engine: watch IDE transcript JSONL files (`engines.disk`).

mod antigravity;
mod claude;
mod codex;
mod copilot;
mod cursor;
mod cursor_usage;
pub mod own_asks;
pub mod parse;
mod rescan;
mod tokens;
mod vscode;
mod watch;

pub use cursor_usage::spawn as spawn_cursor_usage;
pub use rescan::rescan;
pub use watch::{seed_offsets_to_eof, spawn};
