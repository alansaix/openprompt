//! Per-project context index, walk, bundle, focused retrieval, and cleanup of
//! the `.openprompt` context file earlier versions wrote.

pub(crate) mod bundle;
pub(crate) mod details;
pub(crate) mod file;
pub(crate) mod focus;
pub(crate) mod index;
pub(crate) mod share;
pub(crate) mod walk;

pub use details::details;
pub use file::*;
pub use index::*;
pub use share::*;
pub use walk::*;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Drop index rows for deleted prompts/notes/chats. The scan loop still does a
/// full rebuild.
pub fn forget_indexed(conn: &rusqlite::Connection, project_id: &str, paths: &[String]) {
    let _ = drop_paths(conn, project_id, paths);
    crate::commands::scan::mark_dirty(project_id);
}

// ponytail: whole files as SQLite text, like track.rs; hash+blob if a monorepo is indexed.
const MAX_FILE_BYTES: u64 = 256 * 1024;

