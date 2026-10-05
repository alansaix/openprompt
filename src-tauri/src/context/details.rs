//! What the index holds for one project, repository by repository - the
//! Index page's detail view. A project can span four or five repositories;
//! for each this says what the index has of it, what the walk left out and
//! why, and the work captured there, so a developer can see what an agent
//! asking the index will and will not find.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use rusqlite::Connection;
use serde_json::{json, Value};

use super::bundle::{frameworks_in, language_of, manifests, rel};
use super::index::user_paths;
use super::share::{inside, key};
use super::walk::{survey, MAX_FOLDER_FILES};

/// Languages, folders and hotspots listed per repository.
const TOP: usize = 8;

/// Index rows that are not files on disk, by path prefix.
const SAVED_KINDS: [(&str, &str); 4] = [
    ("openprompt://prompt/", "prompts"),
    ("openprompt://note/", "notes"),
    ("openprompt://chat/", "chats"),
    ("viking://", "agentTasks"),
];

/// The deepest of `folders` that holds `path`, by index.
pub(super) fn owner(folders: &[String], path: &str) -> Option<usize> {
    let p = key(path);
    folders
        .iter()
        .enumerate()
        .map(|(i, f)| (i, key(f)))
        .filter(|(_, f)| !f.is_empty() && inside(&p, f))
        .max_by_key(|(_, f)| f.len())
        .map(|(i, _)| i)
}

/// A folder's name as the page shows it: its last component.
pub(super) fn folder_name(folder: &str) -> String {
    folder
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(folder)
        .to_string()
}

/// Running totals for one repository.
#[derive(Default)]
struct Repo {
    files: usize,
    chars: i64,
    chunks: i64,
    last_indexed: i64,
    languages: HashMap<&'static str, usize>,
    dirs: HashMap<String, usize>,
    manifests: Vec<String>,
    prompts: i64,
    last_prompt: i64,
    sources: BTreeMap<String, i64>,
    changed: Vec<(String, i64)>,
}

/// Sorted most-first, `TOP` of them, as `{name, files}`.
fn ranked<K: AsRef<str>>(counts: impl IntoIterator<Item = (K, usize)>) -> Vec<Value> {
    let mut v: Vec<(String, usize)> = counts
        .into_iter()
        .map(|(k, n)| (k.as_ref().to_string(), n))
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.into_iter()
        .take(TOP)
        .map(|(name, files)| json!({ "name": name, "files": files }))
        .collect()
}

/// The first folder of `path` under its repository, or `(top level)`.
fn top_dir(folder: &str, path: &str) -> String {
    let r = rel(std::slice::from_ref(&folder.to_string()), path);
    match r.split_once(['/', '\\']) {
        Some((dir, _)) => dir.to_string(),
        None => "(top level)".to_string(),
    }
}

/// The detail view: one entry per project folder, then what else the index
/// holds (added paths, files outside every folder, prompts, notes, chats).
/// `walk` surveys each folder on disk for coverage; tests leave it off.
pub fn details(conn: &Connection, store: &Value, project_id: &str, walk: bool) -> Value {
    let folders = crate::store::project_folders(store, project_id);
    let roots = user_paths(store, project_id);
    let mut repos: Vec<Repo> = folders.iter().map(|_| Repo::default()).collect();

    let chunks: HashMap<String, i64> = conn
        .prepare("SELECT path, COUNT(*) FROM context_chunks WHERE project_id = ?1 GROUP BY path")
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
        .unwrap_or_default();
    let rows: Vec<(String, i64, i64)> = conn
        .prepare("SELECT path, LENGTH(content), at FROM context_files WHERE project_id = ?1")
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        })
        .unwrap_or_default();

    let mut saved: BTreeMap<&str, (usize, i64)> = BTreeMap::new();
    let mut root_files: Vec<(usize, i64)> = vec![(0, 0); roots.len()];
    let mut outside: (usize, i64, Vec<String>) = (0, 0, vec![]);
    let (mut total_files, mut total_chars, mut total_chunks) = (0usize, 0i64, 0i64);
    for (path, chars, at) in &rows {
        total_files += 1;
        total_chars += chars;
        let n_chunks = chunks.get(path).copied().unwrap_or(0);
        total_chunks += n_chunks;
        if let Some((_, kind)) = SAVED_KINDS.iter().find(|(pre, _)| path.starts_with(pre)) {
            let e = saved.entry(kind).or_default();
            e.0 += 1;
            e.1 += chars;
            continue;
        }
        // an added path can sit inside a repository; it is counted for both
        for (i, root) in roots.iter().enumerate() {
            if inside(&key(path), &key(root)) {
                root_files[i].0 += 1;
                root_files[i].1 += chars;
            }
        }
        let Some(i) = owner(&folders, path) else {
            if owner(&roots, path).is_none() {
                outside.0 += 1;
                outside.1 += chars;
                if outside.2.len() < 5 {
                    outside.2.push(path.clone());
                }
            }
            continue;
        };
        let r = &mut repos[i];
        r.files += 1;
        r.chars += chars;
        r.chunks += n_chunks;
        r.last_indexed = r.last_indexed.max(*at);
        if let Some(lang) = language_of(path) {
            *r.languages.entry(lang).or_default() += 1;
        }
        *r.dirs.entry(top_dir(&folders[i], path)).or_default() += 1;
    }

    // manifest bodies, for the frameworks each repository uses
    for (path, content) in manifests(conn, project_id) {
        if let Some(i) = owner(&folders, &path) {
            repos[i].manifests.push(content);
        }
    }

    // prompts by the folder they were typed in
    let mut unplaced = 0i64;
    let prompts: Vec<(Option<String>, String, i64, i64)> = conn
        .prepare(
            "SELECT folder, source, COUNT(*), MAX(at) FROM prompts
             WHERE project_id = ?1 GROUP BY folder, source",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            rows.collect()
        })
        .unwrap_or_default();
    for (folder, source, n, at) in prompts {
        match folder.as_deref().and_then(|f| owner(&folders, f)) {
            Some(i) => {
                let r = &mut repos[i];
                r.prompts += n;
                r.last_prompt = r.last_prompt.max(at);
                *r.sources.entry(source).or_default() += n;
            }
            None => unplaced += n,
        }
    }

    // files the prompts changed, by repository
    let changes: Vec<(String, i64)> = conn
        .prepare(
            "SELECT path, COUNT(*) FROM changes WHERE project_id = ?1
             GROUP BY path ORDER BY COUNT(*) DESC, path",
        )
        .and_then(|mut st| {
            let rows = st.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
        .unwrap_or_default();
    for (path, n) in changes {
        if let Some(i) = owner(&folders, &path) {
            repos[i].changed.push((path, n));
        }
    }

    let repos: Vec<Value> = folders
        .iter()
        .zip(repos)
        .map(|(folder, r)| {
            let missing = !Path::new(folder).is_dir();
            let one = std::slice::from_ref(folder);
            let frameworks: Vec<&str> = frameworks_in(r.manifests.iter().map(String::as_str))
                .into_iter()
                .collect();
            let survey = (walk && !missing).then(|| survey(Path::new(folder)));
            json!({
                "folder": folder,
                "name": folder_name(folder),
                "missing": missing,
                "files": r.files,
                "chars": r.chars,
                "chunks": r.chunks,
                "lastIndexedAt": r.last_indexed,
                "languages": ranked(r.languages),
                "frameworks": frameworks,
                "dirs": ranked(r.dirs),
                "prompts": r.prompts,
                "lastPromptAt": r.last_prompt,
                "sources": r.sources.iter().map(|(s, n)| json!({ "source": s, "prompts": n }))
                    .collect::<Vec<_>>(),
                "changedFiles": r.changed.len(),
                "hotspots": r.changed.iter().take(TOP)
                    .map(|(p, n)| json!({ "path": rel(one, p), "changes": n }))
                    .collect::<Vec<_>>(),
                "survey": survey.map(|s| json!({
                    "source": s.source,
                    "large": s.large,
                    "binary": s.binary,
                    "secret": s.secret,
                    "generated": s.generated,
                    "skippedDirs": s.skipped_dirs,
                    "truncated": s.truncated,
                })),
            })
        })
        .collect();

    let saved_of = |kind: &str| {
        let (files, chars) = saved.get(kind).copied().unwrap_or_default();
        json!({ "files": files, "chars": chars })
    };
    json!({
        "repos": repos,
        "cap": MAX_FOLDER_FILES,
        "maxFileKb": super::MAX_FILE_BYTES / 1024,
        "roots": roots.iter().zip(root_files).map(|(root, (files, chars))| json!({
            "path": root,
            "kind": if Path::new(root).is_dir() { "folder" } else { "file" },
            "files": files,
            "chars": chars,
        })).collect::<Vec<_>>(),
        "outside": { "files": outside.0, "chars": outside.1, "sample": outside.2 },
        "saved": {
            "prompts": saved_of("prompts"),
            "notes": saved_of("notes"),
            "chats": saved_of("chats"),
            "agentTasks": saved_of("agentTasks"),
        },
        "unplacedPrompts": unplaced,
        "total": { "files": total_files, "chars": total_chars, "chunks": total_chunks },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(conn: &Connection, path: &str, body: &str) {
        crate::context::upsert(conn, "p1", path, body).unwrap();
    }

    /// Every indexed file lands in the repository that holds it - the
    /// deepest one - and the rest is accounted for, not dropped.
    #[test]
    fn the_index_is_split_by_repository() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let store = json!({ "projects": [{
            "id": "p1",
            "folders": ["/code/shop/web", "/code/shop/api", "/code/shop/api/vendor/lib"],
            "indexPaths": ["/docs/specs"],
        }]});
        put(&conn, "/code/shop/web/src/App.tsx", "export {}\n");
        put(&conn, "/code/shop/web/src/cart/Cart.tsx", "export {}\n");
        put(
            &conn,
            "/code/shop/web/package.json",
            r#"{"dependencies":{"react":"19"}}"#,
        );
        put(&conn, "/code/shop/api/src/main.rs", "fn main() {}\n");
        put(
            &conn,
            "/code/shop/api/Cargo.toml",
            "[dependencies]\ntokio = \"1\"\n",
        );
        put(&conn, "/code/shop/api/vendor/lib/x.rs", "fn x() {}\n");
        put(
            &conn,
            "/code/shop/api-docs/readme.md",
            "not the api folder\n",
        );
        put(&conn, "/docs/specs/checkout.md", "spec\n");
        put(&conn, "openprompt://note/1", "# Plan\nship\n");
        put(&conn, "openprompt://prompt/1", "add a cart\n");
        crate::db::insert(
            &conn,
            "p1",
            "add a cart",
            "cursor",
            5,
            None,
            Some("/code/shop/web"),
        )
        .unwrap();
        crate::db::insert(
            &conn,
            "p1",
            "fix the api",
            "claude",
            9,
            None,
            Some("/code/shop/api/src"),
        )
        .unwrap();
        crate::db::insert(&conn, "p1", "loose", "codex", 7, None, None).unwrap();
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, path, before, after)
             VALUES (1, 'p1', '/code/shop/web/src/cart/Cart.tsx', 'a', 'b'),
                    (1, 'p1', '/code/shop/web/src/cart/Cart.tsx', 'b', 'c')",
            [],
        )
        .unwrap();

        let d = details(&conn, &store, "p1", false);
        let repo = |name: &str| -> Value {
            d["repos"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["name"] == name)
                .cloned()
                .unwrap()
        };
        let web = repo("web");
        assert_eq!(web["files"], 3);
        assert_eq!(
            web["languages"][0],
            json!({ "name": "TypeScript", "files": 2 })
        );
        assert_eq!(web["frameworks"], json!(["React"]));
        assert_eq!(web["dirs"][0], json!({ "name": "src", "files": 2 }));
        assert_eq!(web["prompts"], 1);
        assert_eq!(
            web["sources"],
            json!([{ "source": "cursor", "prompts": 1 }])
        );
        assert_eq!(web["changedFiles"], 1);
        assert_eq!(web["hotspots"][0]["changes"], 2);
        assert!(web["hotspots"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("Cart.tsx"));

        let api = repo("api");
        assert_eq!(
            api["files"], 2,
            "the nested vendor/lib folder owns its own file"
        );
        assert_eq!(api["frameworks"], json!(["Tokio"]));
        assert_eq!(
            api["prompts"], 1,
            "a prompt typed in a subfolder counts for its repo"
        );
        assert_eq!(repo("lib")["files"], 1);

        assert_eq!(d["roots"][0]["files"], 1);
        assert_eq!(d["outside"]["files"], 1, "api-docs is not inside api");
        assert_eq!(d["saved"]["notes"]["files"], 1);
        assert_eq!(d["saved"]["prompts"]["files"], 1);
        assert_eq!(d["unplacedPrompts"], 1);
        assert_eq!(d["total"]["files"], 10);
        assert!(d["repos"][0]["survey"].is_null(), "no walk asked for");
    }

    /// The survey sorts a folder the way the walk would.
    #[test]
    fn a_survey_says_what_the_walk_leaves_out() {
        let root = std::env::temp_dir().join(format!("op-survey-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |rel: &str, bytes: &[u8]| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        write("src/main.rs", b"fn main() {}");
        write("src/lib.rs", b"pub fn x() {}");
        write("assets/logo.png", &[0x89, 0x50]);
        write("package-lock.json", b"{}");
        write("server.key", b"-----BEGIN");
        write("data/huge.json", &vec![b' '; 300 * 1024]);
        write("node_modules/dep/index.js", b"junk");
        write(".git/config", b"junk");

        let s = survey(&root);
        assert_eq!(
            (s.source, s.binary, s.generated, s.secret, s.large),
            (2, 1, 1, 1, 1)
        );
        assert_eq!(
            s.skipped_dirs,
            ["node_modules"],
            "hidden folders are not listed"
        );
        assert!(!s.truncated);
        let _ = std::fs::remove_dir_all(&root);
    }
}
