//! Capture engine: watch IDE transcript JSONL files (`engines.disk`).

mod antigravity;
mod claude;
mod codex;
mod cursor;
pub mod parse;
mod tokens;
mod vscode;
mod watch;

pub use watch::{seed_offsets_to_eof, spawn};
