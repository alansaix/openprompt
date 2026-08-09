//! Tauri commands invoked from the dashboard webview.
//!
//! One module per concern, and the split follows what the UI asks for rather
//! than what the backend happens to own:
//!
//! - [`account`] — the OpenPrompt account (Cognito sign-in, see [`crate::auth`])
//! - [`projects`] — project CRUD, prompt reads, per-prompt file changes
//! - [`repo`] — git state, GitHub sign-in, commit messages
//! - [`agent`] — coding-agent CLI detection and connection (see [`crate::acp`])
//! - [`context`] — per-project instructions and the file index
//! - [`settings`] — app settings and onboarding
//! - [`system`] — platform facts, the local model, OS permissions
//! - [`scan`] — the background loop; not a command at all
//!
//! Everything is re-exported flat, so `commands::get_store` still resolves and
//! the handler list in `lib.rs` never had to learn about the split.
//!
//! `(async)` on a command matters: a plain `#[tauri::command]` runs on the
//! **main thread**, and anything heavy there is a frozen window.

pub(crate) mod account;
pub(crate) mod agent;
pub(crate) mod context;
pub(crate) mod projects;
pub(crate) mod repo;
pub(crate) mod scan;
pub(crate) mod settings;
pub(crate) mod system;

pub use account::*;
pub use agent::*;
pub use context::*;
pub use projects::*;
pub use repo::*;
pub use scan::*;
pub use settings::*;
pub use system::*;

pub(super) fn log_line(msg: &str) {
    use std::io::Write;
    use crate::store::now_ms;
    let p = crate::paths::app_data_dir().join("mcp.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {msg}", now_ms());
    }
}

pub(super) static INDEXING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
