//! Primary capture engine (all platforms): watch IDE transcript JSONL files.
//!
//! Submodules:
//! - [`parse`] — dispatcher + shared types/filters over the per-tool modules
//! - [`claude`], [`cursor`], [`antigravity`] — one module per tool's format
//! - [`watch`] — notify + reconcile file follower
//!
//! Toggled by Settings `engines.disk` (default on).

mod antigravity;
mod claude;
mod cursor;
pub mod parse;
mod watch;

pub use watch::{seed_offsets_to_eof, spawn};
