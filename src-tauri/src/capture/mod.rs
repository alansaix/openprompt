//! Primary capture engine (all platforms): watch IDE transcript JSONL files.
//!
//! Submodules:
//! - [`parse`] — turn a JSONL line into prompt text or reported file edits
//! - [`watch`] — notify + reconcile file follower
//!
//! Toggled by Settings `engines.disk` (default on).

pub mod parse;
mod watch;

pub use watch::{seed_offsets_to_eof, spawn};
