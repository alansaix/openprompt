//! Capture engine: watch IDE transcript JSONL files (`engines.disk`).

mod antigravity;
mod claude;
mod codex;
mod copilot;
mod cursor;
#[cfg(test)]
mod golden;
pub mod parse;
mod rescan;
mod tokens;
mod vscode;
mod watch;

pub use rescan::rescan;
pub use watch::{seed_offsets_to_eof, spawn};
