//! What earlier versions left on disk and this one no longer uses.
//!
//! Through version 1.0.7 the app could run agent CLIs itself: it downloaded them (and a
//! Node.js to run them) into its data folder, logged its calls to them, and
//! kept each project's chat transcripts as files. Nothing reads any of that
//! now. The downloads are removed, since they are large and the app is the
//! only thing that used them. A project's transcripts stay until the project
//! is deleted, like the rest of its data.

use std::path::PathBuf;

use crate::paths::app_data_dir;

/// Folders the app downloaded tools into, and the local model store before them.
const DOWNLOADS: [&str; 4] = ["agents", "node", "npm", "models"];

/// The log of the app's own calls through agent CLIs, and what the OpenPrompt
/// account left: its sealed session, its plan cache and its team's rules. The
/// app has no account of its own now; Pithub is the only sign-in.
const FILES: [&str; 4] = [
    "agent-usage.json",
    "auth.json",
    "account.json",
    "team-rules.json",
];

/// Remove the downloads and the files above. Off the main thread: a download
/// folder can hold hundreds of megabytes.
pub fn reclaim() {
    std::thread::spawn(|| {
        let root = app_data_dir();
        for dir in DOWNLOADS {
            let _ = std::fs::remove_dir_all(root.join(dir));
        }
        for file in FILES {
            let _ = std::fs::remove_file(root.join(file));
        }
    });
}

/// Where each project's chat transcripts were kept, one folder per project id.
fn transcripts_root() -> PathBuf {
    app_data_dir()
        .join("viking")
        .join("user")
        .join("default")
        .join("sessions")
}

/// A deleted project's chat transcripts.
pub fn drop_project(project_id: &str) {
    if project_id.is_empty() {
        return;
    }
    let _ = std::fs::remove_dir_all(transcripts_root().join(project_id));
}

/// Drop the transcripts of every project not in `keep`. Returns how many.
pub fn drop_orphans(keep: &[String]) -> usize {
    let mut n = 0;
    for entry in std::fs::read_dir(transcripts_root())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir()
            && !keep.contains(&name)
            && std::fs::remove_dir_all(entry.path()).is_ok()
        {
            n += 1;
        }
    }
    n
}
