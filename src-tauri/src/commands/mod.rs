//! Tauri commands for the dashboard. Heavy work must be `async` (not main thread).

pub(crate) mod context;
pub(crate) mod pit;
pub(crate) mod pithub;
pub(crate) mod projects;
pub(crate) mod repo;
pub(crate) mod scan;
pub(crate) mod settings;
pub(crate) mod skills;
pub(crate) mod system;
pub(crate) mod usage;

pub use context::*;
pub use pit::*;
pub use pithub::*;
pub use projects::*;
pub use repo::*;
pub use scan::*;
pub use settings::*;
pub use skills::*;
pub use system::*;
pub use usage::*;

pub(crate) use crate::paths::log_line;

pub(super) static INDEXING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
