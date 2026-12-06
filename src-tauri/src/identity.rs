//! The ids a project and its folders go by off this device.
//!
//! On this device a project is keyed by its local `id` (prompt rows, the
//! mini-git, grants), which never changes. What leaves the machine is its
//! `uid`: a UUID made when the project is created. A project brought from
//! another device keeps that device's uid, so the two are one project on
//! Pithub. Nothing links projects across devices otherwise: two that share a
//! name or a repository stay two.
//!
//! Each folder of a project has a repository id beside it (`repos`, keyed by
//! folder): `g…` from git - the repository's first commit and where the folder
//! sits in it - which every clone has, on any machine, so the same repository
//! is recognised anywhere without writing anything into it. A folder outside
//! git gets a UUID of its own, and a git id once it has history.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use crate::paths::log_line;
use crate::store::{now_ms, read_store};

// -- ids --

/// A random (version 4) UUID.
pub fn new_uid() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut b = [0u8; 16];
    if getrandom::getrandom(&mut b).is_err() {
        // no OS randomness: the clock and a counter still keep it this device's own
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        b[..8].copy_from_slice(&now_ms().to_le_bytes());
        b[8..].copy_from_slice(&seq.to_le_bytes());
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// A UUID in its 8-4-4-4-12 form.
pub fn is_uid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// A repository id git history gave: `g` and 20 hex digits.
pub fn is_git_repo_id(s: &str) -> bool {
    s.len() == 21 && s.starts_with('g') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// The id of the repository `folder` is in, the same in every clone of it.
/// Where the folder sits in the repository is part of it, so two folders of
/// one monorepo stay two repositories. None outside git and before the first
/// commit.
pub fn git_repo_id(folder: &str) -> Option<String> {
    let (root, prefix) = crate::git::origin(folder)?;
    Some(git_id_of(&root, &prefix))
}

fn git_id_of(root: &str, prefix: &str) -> String {
    use sha2::{Digest, Sha256};
    let d =
        Sha256::digest(format!("openprompt-repo\0{}\0{prefix}", root.to_lowercase()).as_bytes());
    let hex: String = d.iter().take(10).map(|b| format!("{b:02x}")).collect();
    format!("g{hex}")
}

/// A folder's last path segment - its name as the website shows it.
pub fn folder_name(folder: &str) -> String {
    folder
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(folder)
        .to_string()
}

// -- what the store holds --

fn project<'a>(store: &'a Value, project_id: &str) -> Option<&'a Value> {
    store["projects"]
        .as_array()?
        .iter()
        .find(|p| p["id"].as_str() == Some(project_id))
}

/// When a project's uid was made.
pub(crate) fn uid_at(p: &Value) -> u64 {
    p["uidAt"]
        .as_u64()
        .or_else(|| p["createdAt"].as_u64())
        .unwrap_or(0)
}

/// The repository id of one of a project's folders (as `project_folders` gives it).
pub fn repo_id(store: &Value, project_id: &str, folder: &str) -> Option<String> {
    project(store, project_id)?["repos"][folder]
        .as_str()
        .map(str::to_string)
}

/// A repository id for each folder: a git one when the folder has history,
/// else the one it already has, else a new UUID. Runs git, so callers work
/// this out before taking the store lock.
pub fn repo_ids(folders: &[String], known: &Value) -> Map<String, Value> {
    folders
        .iter()
        .map(|f| {
            let had = known[f.as_str()].as_str().filter(|s| !s.is_empty());
            let id = match had {
                Some(id) if is_git_repo_id(id) => id.to_string(),
                _ => git_repo_id(f)
                    .or_else(|| had.map(str::to_string))
                    .unwrap_or_else(new_uid),
            };
            (f.clone(), json!(id))
        })
        .collect()
}

/// A new project's identity: its uid, when it was made, and its folders'
/// repository ids.
pub fn fresh(folders: &[String]) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("uid".into(), json!(new_uid()));
    m.insert("uidAt".into(), json!(now_ms()));
    m.insert("repos".into(), json!(repo_ids(folders, &Value::Null)));
    m
}

/// Give every project what it is missing: a uid (one made before uids gets
/// one dated from its creation), and a
/// repository id per folder - a git one once a folder outside git has
/// history. Two projects here never share a uid: that would merge their
/// days into one row on the website. Writes the store only when something
/// changed, and returns whether it did.
pub fn ensure_all() -> bool {
    let store = read_store();
    let wanted: HashMap<String, Map<String, Value>> = store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["id"].as_str()?;
            let folders = crate::store::project_folders(&store, id);
            Some((id.to_string(), repo_ids(&folders, &p["repos"])))
        })
        .collect();
    let mut probe = store.clone();
    if !fill(&mut probe, &wanted) {
        return false;
    }
    let out = crate::store::update(|s| Ok(fill(s, &wanted))).unwrap_or(false);
    if out {
        log_line("identity: gave projects their account-wide ids");
    }
    out
}

/// [`ensure_all`]'s edit, on a store already read: the folders may have
/// changed since `wanted` was worked out, so only ones still there are kept.
fn fill(store: &mut Value, wanted: &HashMap<String, Map<String, Value>>) -> bool {
    let folders: HashMap<String, Vec<String>> = store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p["id"].as_str()?;
            Some((id.to_string(), crate::store::project_folders(store, id)))
        })
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut changed = false;
    for p in store["projects"].as_array_mut().into_iter().flatten() {
        let Some(id) = p["id"].as_str().map(str::to_string) else {
            continue;
        };
        let ok = p["uid"]
            .as_str()
            .is_some_and(|u| is_uid(u) && !seen.contains(u));
        if !ok {
            let at = p["createdAt"].as_u64().unwrap_or_else(now_ms);
            p["uid"] = json!(new_uid());
            p["uidAt"] = json!(at);
            changed = true;
        }
        seen.insert(p["uid"].as_str().unwrap_or_default().to_string());
        let has = folders.get(&id).cloned().unwrap_or_default();
        let mut repos: Map<String, Value> = Map::new();
        for f in &has {
            let id = wanted
                .get(&id)
                .and_then(|w| w.get(f))
                .or_else(|| p["repos"].get(f))
                .cloned();
            if let Some(v) = id {
                repos.insert(f.clone(), v);
            }
        }
        if p["repos"] != Value::Object(repos.clone()) {
            p["repos"] = Value::Object(repos);
            changed = true;
        }
    }
    changed
}
