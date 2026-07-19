//! Primary capture engine (all platforms): watch IDE transcript JSONL files.
//!
//! Submodules:
//! - [`parse`] — turn a JSONL line into prompt text
//! - [`watch`] — notify + reconcile file follower
//!
//! Toggled by Settings `engines.disk` (default on).

mod parse;
mod watch;

pub use watch::{seed_offsets_to_eof, spawn};
