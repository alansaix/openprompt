//! Tauri commands for the dashboard webview. Heavy work must be `async` (not main thread).

pub(crate) mod account;
pub(crate) mod agent;
pub(crate) mod context;
pub(crate) mod notes;
pub(crate) mod projects;
pub(crate) mod repo;
pub(crate) mod scan;
pub(crate) mod settings;
pub(crate) mod system;

pub use account::*;
pub use agent::*;
pub use context::*;
pub use notes::*;
pub use projects::*;
pub use repo::*;
pub use scan::*;
pub use settings::*;
pub use system::*;

pub(super) fn log_line(msg: &str) {
    use crate::store::now_ms;
    use std::io::Write;
    let p = crate::paths::app_data_dir().join("openprompt.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
    {
        let _ = writeln!(f, "{} {msg}", now_ms());
    }
}

pub(super) static INDEXING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
