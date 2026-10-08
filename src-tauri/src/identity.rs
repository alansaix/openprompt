//! Who a project is across the account's devices, so the same project on two
//! machines is one project on openprompt.tech - and two that only share a name
//! never are.
//!
//! On this device a project is keyed by its local `id` (prompt rows, the
//! mini-git, grants), which never changes. What leaves the machine is its
//! `uid`: a UUID made when the project is created. Devices holding the same
//! `uid` hold the same project, and the website counts their usage together;
//! it never merges two uids because their names match.
//!
//! Each folder of a project has a repository id beside it (`repos`, keyed by
//! folder): `g…` from git - the repository's first commit and where the folder
//! sits in it - which every clone has, on any machine, so the same repository
//! is recognised anywhere without writing anything into it. A folder outside
//! git gets a UUID of its own, and a git id once it has history.
//!
//! Each device publishes its projects with its usage sync (`usage_sync.rs`);
//! [`registry`] reads back what the account's other devices published. Against
//! that, a project elsewhere with the same name and a repository in common is
//! plainly this one: a project still matching automatically (`autoLink`, the
//! default) takes the older of the two uids, so every device arrives at the
//! same one whichever syncs first. Anything less - a repository in common
//! under another name, or only the name - is offered, never applied: the user
//! links it or keeps it separate, and from then on decides by hand.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use serde_json::{json, Map, Value};

use crate::paths::log_line;
use crate::store::{now_ms, read_store};

const ROUTE: &str = "/api/desktop/projects";

/// How long a read registry answers repeat asks - the Create dialog asks as
/// folders are added. Reconciling after a sync always reads it fresh.
const REGISTRY_TTL_MS: u64 = 60_000;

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

/// Names match however they were capitalised or padded.
fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

// -- what the store holds --

fn project<'a>(store: &'a Value, project_id: &str) -> Option<&'a Value> {
    store["projects"]
        .as_array()?
        .iter()
        .find(|p| p["id"].as_str() == Some(project_id))
}

/// The account-wide id a project goes by off this device.
pub fn project_uid(store: &Value, project_id: &str) -> Option<String> {
    project(store, project_id)?["uid"]
        .as_str()
        .filter(|u| is_uid(u))
        .map(str::to_string)
}

/// When a project's uid was made - the older of two uids wins a match.
fn uid_at(p: &Value) -> u64 {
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

/// A new project's identity: its uid, when it was made, whether it still
/// matches automatically, and its folders' repository ids.
pub fn fresh(folders: &[String], auto: bool) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("uid".into(), json!(new_uid()));
    m.insert("uidAt".into(), json!(now_ms()));
    m.insert("autoLink".into(), json!(auto));
    m.insert("repos".into(), json!(repo_ids(folders, &Value::Null)));
    m
}

/// Give every project what it is missing: a uid (one made before uids gets
/// one dated from its creation, so the original wins a match), and a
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
            p["autoLink"] = json!(true);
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

// -- the account's other devices --

/// One project as another device of this account last published it.
#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub device: String,
    pub uid: String,
    pub name: String,
    pub since: u64,
    /// (repository id, folder name)
    pub repos: Vec<(String, String)>,
    pub synced_at: String,
}

/// What the account's other devices published.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    pub projects: Vec<Remote>,
    /// `{ deviceId, os, appVersion, syncedAt }` of each other device.
    pub devices: Vec<Value>,
}

static CACHE: Mutex<Option<(u64, Registry)>> = Mutex::new(None);

/// The account's other devices and their projects, from openprompt.tech.
/// `fresh` skips the short cache.
pub fn registry(fresh: bool) -> Result<Registry, String> {
    if !fresh {
        let cached = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, reg)) = cached.as_ref() {
            if now_ms().saturating_sub(*at) < REGISTRY_TTL_MS {
                return Ok(reg.clone());
            }
        }
    }
    let v = crate::hosted::get(ROUTE).map_err(|e| {
        // a site without the route answers with its HTML 404 page
        if e.starts_with("HTTP 404") {
            "openprompt.tech does not list your other devices' projects yet.".to_string()
        } else {
            e
        }
    })?;
    let reg = parse_registry(&v, &crate::usage_sync::device_id());
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((now_ms(), reg.clone()));
    Ok(reg)
}

/// The route's answer, without this device's own rows.
fn parse_registry(v: &Value, me: &str) -> Registry {
    let projects = v["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let device = p["deviceId"].as_str()?;
            let uid = p["id"].as_str().filter(|u| is_uid(u))?;
            if device == me {
                return None;
            }
            Some(Remote {
                device: device.to_string(),
                uid: uid.to_lowercase(),
                name: p["name"].as_str().unwrap_or_default().to_string(),
                since: p["since"].as_u64().unwrap_or(0),
                repos: p["repos"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| {
                        Some((
                            r["id"].as_str()?.to_string(),
                            r["name"].as_str().unwrap_or_default().to_string(),
                        ))
                    })
                    .collect(),
                synced_at: p["syncedAt"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect();
    let devices = v["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["deviceId"].as_str().is_some_and(|id| id != me))
        .cloned()
        .collect();
    Registry { projects, devices }
}

/// One uid as the account's other devices hold it, against a project here.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub uid: String,
    /// As the device that synced it last names it.
    pub name: String,
    pub since: u64,
    pub devices: Vec<String>,
    /// (repository id, folder name, devices that have it)
    pub repos: Vec<(String, String, Vec<String>)>,
    /// Folder names of the repositories it has in common with ours.
    pub shared: Vec<String>,
    pub same_name: bool,
}

impl Match {
    /// The same name and a repository in common: plainly the same project.
    pub fn plain(&self) -> bool {
        self.same_name && !self.shared.is_empty()
    }

    fn older_than(&self, since: u64, uid: &str) -> bool {
        (self.since, self.uid.as_str()) < (since, uid)
    }

    fn to_json(&self) -> Value {
        json!({
            "uid": self.uid,
            "name": self.name,
            "devices": self.devices,
            "repos": self.repos.iter().map(|(id, name, devices)| json!({
                "id": id, "name": name, "git": is_git_repo_id(id), "devices": devices,
            })).collect::<Vec<_>>(),
            "shared": self.shared,
            "sameName": self.same_name,
            "plain": self.plain(),
        })
    }
}

/// Every uid the other devices hold, gathered across them, against a project
/// named `name` with these repositories (id → folder name).
fn gather(reg: &Registry, name: &str, repos: &BTreeMap<String, String>) -> Vec<Match> {
    let mut by_uid: BTreeMap<&str, Vec<&Remote>> = BTreeMap::new();
    for r in &reg.projects {
        by_uid.entry(r.uid.as_str()).or_default().push(r);
    }
    by_uid
        .into_iter()
        .map(|(uid, held)| {
            let latest = held
                .iter()
                .max_by(|a, b| a.synced_at.cmp(&b.synced_at))
                .expect("a uid is held by one device at least");
            let mut theirs: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
            for r in &held {
                for (id, n) in &r.repos {
                    let e = theirs
                        .entry(id.clone())
                        .or_insert_with(|| (n.clone(), vec![]));
                    if !e.1.contains(&r.device) {
                        e.1.push(r.device.clone());
                    }
                }
            }
            let shared = repos
                .iter()
                .filter(|(id, _)| theirs.contains_key(*id))
                .map(|(_, n)| n.clone())
                .collect();
            let mut devices: Vec<String> = held.iter().map(|r| r.device.clone()).collect();
            devices.sort();
            devices.dedup();
            Match {
                uid: uid.to_string(),
                name: latest.name.clone(),
                since: held.iter().map(|r| r.since).min().unwrap_or(0),
                devices,
                repos: theirs.into_iter().map(|(id, (n, d))| (id, n, d)).collect(),
                shared,
                same_name: held.iter().any(|r| same_name(&r.name, name)),
            }
        })
        .collect()
}

/// What may be this project elsewhere: a name or a repository in common,
/// the plain matches first. Never one of `skip` (uids already here).
pub fn suggestions(
    reg: &Registry,
    name: &str,
    repos: &BTreeMap<String, String>,
    skip: &HashSet<String>,
) -> Vec<Match> {
    let mut out: Vec<Match> = gather(reg, name, repos)
        .into_iter()
        .filter(|m| !skip.contains(&m.uid) && (m.same_name || !m.shared.is_empty()))
        .collect();
    out.sort_by(|a, b| {
        b.plain()
            .cmp(&a.plain())
            .then(b.shared.len().cmp(&a.shared.len()))
            .then(b.same_name.cmp(&a.same_name))
            .then(b.devices.len().cmp(&a.devices.len()))
            .then(a.uid.cmp(&b.uid))
    });
    out
}

/// A project's repositories as id → folder name.
fn repos_of(p: &Value) -> BTreeMap<String, String> {
    p["repos"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(f, id)| Some((id.as_str()?.to_string(), folder_name(f))))
        .collect()
}

/// Every uid held here, by local project id.
fn held(store: &Value) -> HashMap<String, String> {
    store["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some((
                p["uid"].as_str().filter(|u| is_uid(u))?.to_string(),
                p["id"].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// Join `m`: its uid and when it was made, and for each folder outside git the
/// id the other devices gave the folder of the same name, when exactly one
/// did - so a plain folder is one repository across devices too.
fn adopt(p: &mut Value, m: &Match) {
    p["uid"] = json!(m.uid);
    p["uidAt"] = json!(m.since);
    let Some(repos) = p["repos"].as_object_mut() else {
        return;
    };
    for (folder, id) in repos.iter_mut() {
        if id.as_str().is_some_and(is_git_repo_id) {
            continue;
        }
        let name = folder_name(folder);
        let theirs: Vec<&String> = m
            .repos
            .iter()
            .filter(|(rid, n, _)| !is_git_repo_id(rid) && same_name(n, &name))
            .map(|(rid, _, _)| rid)
            .collect();
        if let [only] = theirs.as_slice() {
            *id = json!(only);
        }
    }
}

/// Projects still matching automatically join the one plain match with an
/// older uid. Older wins, so every device of a project lands on the same uid
/// whichever syncs first; two older plain matches are left to the user.
/// Returns the local ids of the projects that changed.
fn auto_link(store: &mut Value, reg: &Registry) -> Vec<String> {
    let mut taken = held(store);
    let mut changed = vec![];
    for p in store["projects"].as_array_mut().into_iter().flatten() {
        if p["autoLink"] == false {
            continue;
        }
        let (Some(id), Some(uid)) = (
            p["id"].as_str().map(str::to_string),
            p["uid"].as_str().map(str::to_string),
        ) else {
            continue;
        };
        let since = uid_at(p);
        let name = p["name"].as_str().unwrap_or_default().to_string();
        let skip: HashSet<String> = taken.keys().cloned().collect();
        let older: Vec<Match> = suggestions(reg, &name, &repos_of(p), &skip)
            .into_iter()
            .filter(|m| m.plain() && m.older_than(since, &uid))
            .collect();
        let [only] = older.as_slice() else {
            continue;
        };
        adopt(p, only);
        taken.remove(&uid);
        taken.insert(only.uid.clone(), id.clone());
        changed.push(id);
    }
    changed
}

/// After a sync: read what the other devices published, and let projects
/// still matching automatically join theirs. A project whose uid changed
/// syncs again, under the new one.
pub fn reconcile() {
    let reg = match registry(true) {
        Ok(r) => r,
        Err(e) => {
            log_line(&format!("identity: {e}"));
            return;
        }
    };
    let mut probe = read_store();
    if auto_link(&mut probe, &reg).is_empty() {
        return;
    }
    match crate::store::update(|s| Ok(auto_link(s, &reg))) {
        Ok(ids) if !ids.is_empty() => {
            log_line(&format!(
                "identity: {} project(s) joined the same project on another device",
                ids.len()
            ));
            crate::usage_sync::changed();
        }
        Ok(_) => {}
        Err(e) => log_line(&format!("identity: {e}")),
    }
}

/// The project the account's other devices hold as `uid`. The user just saw
/// it listed, so the cached registry is asked first, and read again only if
/// it no longer has it.
pub fn remote(uid: &str) -> Result<Match, String> {
    let uid = uid.trim().to_lowercase();
    if !is_uid(&uid) {
        return Err("That is not a project id.".into());
    }
    let find = |reg: &Registry| {
        gather(reg, "", &BTreeMap::new())
            .into_iter()
            .find(|m| m.uid == uid)
    };
    registry(false)
        .ok()
        .and_then(|r| find(&r))
        .or_else(|| registry(true).ok().and_then(|r| find(&r)))
        .ok_or_else(|| "That project is not on any of your other devices any more.".to_string())
}

/// Why `project_id` may not become `uid`: a project here, other than it,
/// already is. Two here with one uid would be one row per day on the website.
pub fn taken(store: &Value, uid: &str, project_id: &str) -> Option<String> {
    let other = held(store).remove(uid).filter(|o| o != project_id)?;
    let name = project(store, &other)
        .and_then(|o| o["name"].as_str())
        .unwrap_or("Another project");
    Some(format!(
        "\"{name}\" on this device is already that project."
    ))
}

/// Become `m`, chosen by the user: from then on it no longer matches automatically.
pub fn join(p: &mut Value, m: &Match) {
    adopt(p, m);
    p["autoLink"] = json!(false);
}

/// Make `project_id` the project the other devices hold as `uid`.
pub fn link(project_id: &str, uid: &str) -> Result<(), String> {
    let m = remote(uid)?;
    crate::store::update(|s| {
        if let Some(why) = taken(s, &m.uid, project_id) {
            return Err(why);
        }
        let p = s["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(project_id))
            .ok_or("Project not found")?;
        join(p, &m);
        Ok(())
    })?;
    crate::usage_sync::changed();
    Ok(())
}

/// Give `project_id` a new uid of its own: on the website it stops counting
/// with the other devices' project, its past days included. It no longer
/// matches automatically, or it would join them again.
pub fn unlink(project_id: &str) -> Result<(), String> {
    crate::store::update(|s| {
        let p = s["projects"]
            .as_array_mut()
            .ok_or("corrupt store")?
            .iter_mut()
            .find(|p| p["id"].as_str() == Some(project_id))
            .ok_or("Project not found")?;
        p["uid"] = json!(new_uid());
        p["uidAt"] = json!(now_ms());
        p["autoLink"] = json!(false);
        Ok(())
    })?;
    crate::usage_sync::changed();
    Ok(())
}

/// What the project's Devices settings show: its ids and repositories, the
/// devices holding the same project, and what may be it elsewhere.
pub fn view(store: &Value, project_id: &str, reg: Result<&Registry, &str>) -> Value {
    let Some(p) = project(store, project_id) else {
        return json!({ "error": "Project not found" });
    };
    let uid = p["uid"].as_str().unwrap_or_default();
    let name = p["name"].as_str().unwrap_or_default();
    let ours = repos_of(p);
    let folders = crate::store::project_folders(store, project_id);
    let repos: Vec<Value> = folders
        .iter()
        .map(|f| {
            let id = p["repos"][f.as_str()].as_str().unwrap_or_default();
            json!({ "folder": f, "name": folder_name(f), "id": id, "git": is_git_repo_id(id) })
        })
        .collect();
    let base = json!({
        "uid": uid,
        "since": uid_at(p),
        "autoLink": p["autoLink"] != false,
        "repos": repos,
        "device": { "id": crate::usage_sync::device_id(), "os": std::env::consts::OS },
        "syncOn": crate::usage_sync::enabled(),
    });
    let reg = match reg {
        Ok(r) => r,
        Err(e) => {
            let mut v = base;
            v["error"] = json!(e);
            return v;
        }
    };
    let all = gather(reg, name, &ours);
    let linked = all.iter().find(|m| m.uid == uid).map(Match::to_json);
    let skip: HashSet<String> = held(store).into_keys().collect();
    let suggested: Vec<Value> = suggestions(reg, name, &ours, &skip)
        .iter()
        .map(Match::to_json)
        .collect();
    // anything else on the other devices, for linking by hand (a rename, or
    // folders outside git, leave nothing to match on)
    let others: Vec<Value> = all
        .iter()
        .filter(|m| !skip.contains(&m.uid))
        .map(|m| json!({ "uid": m.uid, "name": m.name, "devices": m.devices }))
        .collect();
    let mut v = base;
    v["devices"] = json!(reg.devices);
    v["linked"] = linked.unwrap_or(Value::Null);
    v["suggestions"] = json!(suggested);
    v["others"] = json!(others);
    v["error"] = Value::Null;
    v
}

/// The other devices' projects a project about to be created may be, for the
/// Create dialog to ask about.
pub fn matches_for(name: &str, folders: &[String]) -> Value {
    let repos: BTreeMap<String, String> = repo_ids(folders, &Value::Null)
        .into_iter()
        .filter_map(|(f, id)| Some((id.as_str()?.to_string(), folder_name(&f))))
        .collect();
    let reg = match registry(false) {
        Ok(r) => r,
        Err(e) => return json!({ "suggestions": [], "devices": [], "error": e }),
    };
    let skip: HashSet<String> = held(&read_store()).into_keys().collect();
    let found: Vec<Value> = suggestions(&reg, name, &repos, &skip)
        .iter()
        .map(Match::to_json)
        .collect();
    json!({ "suggestions": found, "devices": reg.devices, "error": null })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    const C: &str = "33333333-3333-4333-8333-333333333333";

    fn remote(device: &str, uid: &str, name: &str, since: u64, repos: &[(&str, &str)]) -> Remote {
        Remote {
            device: device.into(),
            uid: uid.into(),
            name: name.into(),
            since,
            repos: repos
                .iter()
                .map(|(i, n)| (i.to_string(), n.to_string()))
                .collect(),
            synced_at: "2026-10-01T00:00:00Z".into(),
        }
    }

    fn reg(projects: Vec<Remote>) -> Registry {
        Registry {
            projects,
            devices: vec![],
        }
    }

    fn git(n: u8) -> String {
        format!("g{}", format!("{n:02x}").repeat(10))
    }

    #[test]
    fn uids_are_v4_and_distinct() {
        let a = new_uid();
        let b = new_uid();
        assert!(is_uid(&a) && is_uid(&b));
        assert_ne!(a, b);
        assert_eq!(&a[14..15], "4", "version 4");
        assert!(
            matches!(&a[19..20], "8" | "9" | "a" | "b"),
            "RFC 4122 variant"
        );
        assert!(!is_uid("1727000000000"), "a pre-uid local id is not one");
    }

    /// Same history, same place in it: one id on any machine. Another folder of
    /// the same monorepo, or another repository, is another id.
    #[test]
    fn git_ids_follow_history_and_place() {
        let root = "a".repeat(40);
        assert_eq!(git_id_of(&root, ""), git_id_of(&root.to_uppercase(), ""));
        assert!(is_git_repo_id(&git_id_of(&root, "")));
        assert_ne!(git_id_of(&root, "apps/web"), git_id_of(&root, "apps/api"));
        assert_ne!(git_id_of(&root, ""), git_id_of(&"b".repeat(40), ""));
        assert!(!is_git_repo_id(A));
    }

    /// Projects made before uids get one each, dated from their creation; two
    /// projects never keep the same one; repository ids follow the folders.
    #[test]
    fn missing_and_duplicate_uids_are_filled() {
        let mut store = json!({ "projects": [
            { "id": "1", "createdAt": 100, "folders": ["/w/app"] },
            { "id": "2", "uid": A, "uidAt": 5, "folders": ["/w/api"], "repos": { "/w/gone": "x" } },
            { "id": "3", "uid": A, "uidAt": 5, "folders": ["/w/site"] },
        ]});
        let wanted: HashMap<String, Map<String, Value>> = [
            (
                "1".to_string(),
                json!({ "/w/app": git(1) }).as_object().unwrap().clone(),
            ),
            (
                "2".to_string(),
                json!({ "/w/api": B }).as_object().unwrap().clone(),
            ),
        ]
        .into_iter()
        .collect();
        assert!(fill(&mut store, &wanted));
        let p = &store["projects"];
        assert!(is_uid(p[0]["uid"].as_str().unwrap()));
        assert_eq!(p[0]["uidAt"], 100, "dated from its creation");
        assert_eq!(p[0]["autoLink"], true);
        assert_eq!(p[0]["repos"], json!({ "/w/app": git(1) }));
        assert_eq!(p[1]["uid"], A, "the first keeps it");
        assert_eq!(
            p[1]["repos"],
            json!({ "/w/api": B }),
            "a dropped folder goes"
        );
        assert_ne!(p[2]["uid"], A, "the second gets its own");
        assert!(!fill(&mut store, &wanted), "nothing left to do");
    }

    /// Two devices, same project, same repositories: the newer uid joins the
    /// older one, whichever device reconciles first.
    #[test]
    fn same_name_and_repo_join_the_older_uid() {
        let mut here = json!({ "projects": [{
            "id": "9", "uid": B, "uidAt": 200, "name": "Clavda", "autoLink": true,
            "repos": { "C:\\w\\clavda-frontend": git(1), "C:\\w\\notes": C },
        }]});
        let there = reg(vec![remote(
            "dev-a",
            A,
            "clavda ",
            100,
            &[(&git(1), "frontend"), (A, "notes"), (&git(2), "server")],
        )]);
        assert_eq!(auto_link(&mut here, &there), ["9"]);
        let p = &here["projects"][0];
        assert_eq!(p["uid"], A);
        assert_eq!(p["uidAt"], 100, "the uid's own age comes with it");
        assert_eq!(
            p["repos"]["C:\\w\\notes"], A,
            "a folder outside git takes the id of the one with its name"
        );
        assert_eq!(p["repos"]["C:\\w\\clavda-frontend"], git(1));

        // the older side has nothing to do: the other is newer
        let mut older = json!({ "projects": [{
            "id": "1", "uid": A, "uidAt": 100, "name": "Clavda", "repos": { "/x": git(1) },
        }]});
        let newer = reg(vec![remote(
            "dev-b",
            B,
            "Clavda",
            200,
            &[(&git(1), "frontend")],
        )]);
        assert!(auto_link(&mut older, &newer).is_empty());
    }

    /// Same name, nothing in common: two projects, never merged.
    #[test]
    fn same_name_alone_does_not_link() {
        let mut here = json!({ "projects": [{
            "id": "9", "uid": B, "uidAt": 200, "name": "Project", "repos": { "/w/api": git(3) },
        }]});
        let there = reg(vec![remote(
            "dev-a",
            A,
            "Project",
            100,
            &[(&git(1), "Frontend")],
        )]);
        assert!(auto_link(&mut here, &there).is_empty());
        let s = suggestions(
            &there,
            "Project",
            &repos_of(&here["projects"][0]),
            &HashSet::new(),
        );
        assert_eq!(s.len(), 1, "offered, not applied");
        assert!(s[0].same_name && s[0].shared.is_empty() && !s[0].plain());
    }

    /// Only some of the repositories here: still the same project.
    #[test]
    fn a_subset_of_the_repositories_still_links() {
        let mut here = json!({ "projects": [{
            "id": "9", "uid": B, "uidAt": 200, "name": "Clavda", "repos": { "/w/fe": git(1) },
        }]});
        let there = reg(vec![
            remote(
                "dev-a",
                A,
                "Clavda",
                100,
                &[(&git(1), "fe"), (&git(2), "server")],
            ),
            remote("dev-c", A, "Clavda", 100, &[(&git(2), "server")]),
        ]);
        assert_eq!(auto_link(&mut here, &there), ["9"]);
        let m = &gather(&there, "Clavda", &repos_of(&here["projects"][0]))[0];
        assert_eq!(m.devices, ["dev-a", "dev-c"]);
        let server = m.repos.iter().find(|r| r.1 == "server").unwrap();
        assert_eq!(
            server.2,
            ["dev-a", "dev-c"],
            "which device has which repository"
        );
    }

    /// A repository in common under another name is only suggested; and a
    /// project linked or kept separate by hand never changes by itself.
    #[test]
    fn weaker_matches_and_manual_projects_wait_for_the_user() {
        let there = reg(vec![remote("dev-a", A, "Clavda", 100, &[(&git(1), "fe")])]);
        let mut renamed = json!({ "projects": [{
            "id": "9", "uid": B, "uidAt": 200, "name": "Website", "repos": { "/w/fe": git(1) },
        }]});
        assert!(auto_link(&mut renamed, &there).is_empty());
        let s = suggestions(
            &there,
            "Website",
            &repos_of(&renamed["projects"][0]),
            &HashSet::new(),
        );
        assert_eq!(s[0].shared, ["fe"]);

        let mut manual = json!({ "projects": [{
            "id": "9", "uid": B, "uidAt": 200, "name": "Clavda", "autoLink": false,
            "repos": { "/w/fe": git(1) },
        }]});
        assert!(auto_link(&mut manual, &there).is_empty());
    }

    /// Two older plain matches: which one is the user's to say.
    #[test]
    fn two_older_matches_are_ambiguous() {
        let there = reg(vec![
            remote("dev-a", A, "Clavda", 100, &[(&git(1), "fe")]),
            remote("dev-c", C, "Clavda", 150, &[(&git(1), "fe")]),
        ]);
        let mut here = json!({ "projects": [{
            "id": "9", "uid": B, "uidAt": 200, "name": "Clavda", "repos": { "/w/fe": git(1) },
        }]});
        assert!(auto_link(&mut here, &there).is_empty());
    }

    /// One uid stays one project here: a second local project matching it waits.
    #[test]
    fn a_uid_is_held_by_one_project_here() {
        let there = reg(vec![remote("dev-a", A, "Clavda", 100, &[(&git(1), "fe")])]);
        let mut here = json!({ "projects": [
            { "id": "1", "uid": B, "uidAt": 200, "name": "Clavda", "repos": { "/w/fe": git(1) } },
            { "id": "2", "uid": C, "uidAt": 300, "name": "Clavda", "repos": { "/x/fe": git(1) } },
        ]});
        assert_eq!(auto_link(&mut here, &there), ["1"]);
        assert_eq!(here["projects"][1]["uid"], C);
    }

    #[test]
    fn the_registry_leaves_out_this_device_and_bad_rows() {
        let v = json!({
            "devices": [{ "deviceId": "me" }, { "deviceId": "dev-a", "os": "macos" }],
            "projects": [
                { "deviceId": "me", "id": A, "name": "Mine" },
                { "deviceId": "dev-a", "id": B.to_uppercase(), "name": "Theirs", "since": 7,
                  "repos": [{ "id": git(1), "name": "fe" }] },
                { "deviceId": "dev-a", "id": "1727000000000", "name": "Old" },
            ],
        });
        let r = parse_registry(&v, "me");
        assert_eq!(r.devices.len(), 1);
        assert_eq!(r.projects.len(), 1);
        assert_eq!(r.projects[0].uid, B, "uids compare in lower case");
        assert_eq!(r.projects[0].repos, [(git(1), "fe".to_string())]);
    }
}
