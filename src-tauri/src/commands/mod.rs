//! Tauri commands for the dashboard. Heavy work must be `async` (not main thread).

pub(crate) mod account;
pub(crate) mod agent;
pub(crate) mod context;
pub(crate) mod notes;
pub(crate) mod projects;
pub(crate) mod repo;
pub(crate) mod scan;
pub(crate) mod settings;
pub(crate) mod system;
pub(crate) mod terminal;
pub(crate) mod usage;

pub use account::*;
pub use agent::*;
pub use context::*;
pub use notes::*;
pub use projects::*;
pub use repo::*;
pub use scan::*;
pub use settings::*;
pub use system::*;
pub use terminal::*;
pub use usage::*;

pub(crate) use crate::paths::log_line;

pub(super) static INDEXING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
