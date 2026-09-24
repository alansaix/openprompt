//! Per-project context index, walk, bundle, and `.openprompt` context file.

pub(crate) mod bundle;
pub(crate) mod file;
pub(crate) mod index;
pub(crate) mod share;
pub(crate) mod walk;

pub use bundle::*;
pub use file::*;
pub use index::*;
pub use share::*;
pub use walk::*;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Drop index rows for deleted prompts/notes/chats and refresh the context file
/// if one is already on disk. The scan loop still does a full rebuild.
pub fn forget_indexed(conn: &rusqlite::Connection, project_id: &str, paths: &[String]) {
    let _ = drop_paths(conn, project_id, paths);
    crate::commands::scan::mark_dirty(project_id);
    let _ = refresh_context_file_if_present(project_id);
}

// ponytail: whole files as SQLite text, like track.rs; hash+blob if a monorepo is indexed.
const MAX_FILE_BYTES: u64 = 256 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    /// The folders get the context file by the project's own choice; without
    /// one, only while the IDEs have no MCP server serving the same context.
    #[test]
    fn repo_files_follow_the_project_then_the_ide_switch() {
        let store = |ide: Option<bool>, own: Option<bool>| {
            let mut s = serde_json::json!({ "settings": {}, "projects": [{ "id": "p" }] });
            if let Some(v) = ide {
                s["settings"]["ideIndex"] = v.into();
            }
            if let Some(v) = own {
                s["projects"][0]["contextFileOn"] = v.into();
            }
            s
        };
        assert!(
            !repo_files_on(&store(None, None), "p"),
            "MCP on by default: no files"
        );
        assert!(
            repo_files_on(&store(Some(false), None), "p"),
            "no MCP: files as before"
        );
        assert!(repo_files_on(&store(None, Some(true)), "p"), "opted in");
        assert!(
            !repo_files_on(&store(Some(false), Some(false)), "p"),
            "opted out"
        );
        assert!(!repo_files_on(&store(None, None), "missing"));
    }

    /// `db::insert` is "did it store", not "which row"; read the id back.
    fn last_prompt_id(conn: &Connection) -> i64 {
        conn.query_row("SELECT id FROM prompts ORDER BY id DESC LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    /// Work log keeps the user's words; only whitespace and the first letter change.
    #[test]
    fn tidying_a_prompt_changes_no_words() {
        let raw = "  fix   the login\n  thing its broken  ";
        let out = bundle::tidy(raw);
        assert_eq!(out, "Fix the login thing its broken.");
        assert_eq!(
            out.trim_end_matches('.').to_lowercase(),
            raw.split_whitespace().collect::<Vec<_>>().join(" "),
            "no word was added, dropped or respelled"
        );
        // a typo is the user's word, not ours to guess at
        assert!(bundle::tidy("need to use this icon in applicatio icon").contains("applicatio"));
        // punctuation that is already there is left alone
        assert_eq!(bundle::tidy("does this work?"), "Does this work?");
        assert_eq!(bundle::tidy("  "), "");
    }

    /// Captured prompt and tracked changes become a work-log entry.
    #[test]
    fn work_log_renders_prompt_and_per_file_changes() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        crate::db::insert(
            &conn,
            "p1",
            "  fix   the login\n thing its broken ",
            "cursor",
            crate::store::now_ms(),
            None,
            None,
        )
        .unwrap();
        // insert() reports whether it stored the row, not its id
        let id = last_prompt_id(&conn);
        let change = |path: &str, before: Option<&str>, after: Option<&str>, reverted: i64| {
            conn.execute(
                "INSERT INTO changes(prompt_id, project_id, folder, path, before, after, reverted)
                 VALUES (?1, 'p1', '/w', ?2, ?3, ?4, ?5)",
                params![id, path, before, after, reverted],
            )
            .unwrap();
        };
        change("/w/src/auth.ts", Some("a\nb\nc\n"), Some("a\nB\nc\nd\n"), 0);
        change("/w/src/new.ts", None, Some("one\ntwo\n"), 0);
        change("/w/src/gone.ts", Some("x\n"), None, 0);
        change("/w/src/undone.ts", Some("y\n"), Some("z\n"), 1);

        let log = render_work_log(&conn, "p1", &["/w".to_string()]);
        // the prompt keeps every word the user typed
        assert!(log.contains("- Fix the login thing its broken."), "{log}");
        assert!(log.contains("src/auth.ts: +2 -1 lines"), "{log}");
        assert!(log.contains("src/new.ts: added, 2 lines"), "{log}");
        assert!(log.contains("src/gone.ts: deleted"), "{log}");
        assert!(
            log.contains("src/undone.ts: +1 -1 lines (reverted)"),
            "{log}"
        );
        // and no bare filename list survives
        assert!(!log.contains("changed:"), "{log}");
    }

    /// Work log stays bounded; oldest entries drop first.
    #[test]
    fn work_log_is_bounded_on_a_huge_project() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        for p in 0..60 {
            crate::db::insert(
                &conn,
                "p1",
                &format!("prompt number {p} {}", "detail ".repeat(60)),
                "cursor",
                crate::store::now_ms() + p,
                None,
                None,
            )
            .unwrap();
            let id = last_prompt_id(&conn);
            for f in 0..300 {
                conn.execute(
                    "INSERT INTO changes(prompt_id, project_id, folder, path, before, after, reverted)
                     VALUES (?1, 'p1', '/w', ?2, 'a\n', 'a\nb\n', 0)",
                    params![id, format!("/w/src/file{f}.ts")],
                )
                .unwrap();
            }
        }
        let log = render_work_log(&conn, "p1", &["/w".to_string()]);
        assert!(
            log.chars().count() < bundle::WORK_LOG_BUDGET + 600,
            "18000 changes produced {} chars",
            log.chars().count()
        );
        // and it says what it left out rather than silently truncating
        assert!(log.contains("… and 295 more files"), "{}", &log[..400]);
        assert!(log.contains("earlier prompts omitted"));
        // the newest prompt survives - a resume needs where you are now
        assert!(log.contains("Prompt number 59"));
        // …and the oldest are the ones dropped
        assert!(!log.contains("Prompt number 0 "));
    }

    /// Each entry says how a file changed, not just that it did.
    #[test]
    fn work_log_describes_each_file() {
        assert_eq!(
            bundle::describe_change(None, Some("a\nb\n")),
            "added, 2 lines"
        );
        assert_eq!(bundle::describe_change(Some("a\n"), None), "deleted");
        assert_eq!(
            bundle::describe_change(Some("a\nb\nc\n"), Some("a\nB\nc\nd\n")),
            "+2 -1 lines"
        );
        assert_eq!(
            bundle::describe_change(Some("a\nb\n"), Some("b\na\n")),
            "touched, no line changes"
        );
    }

    use rusqlite::params;
    use rusqlite::Connection;
    use serde_json::json;

    /// Materialized files: upsert → list → budget trim → clear.
    #[test]
    fn upsert_list_and_budget() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let dir = std::env::temp_dir().join(format!("ctx-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("api.ts");
        std::fs::write(&file, "export const base = '/v1';").unwrap();
        let p = |x: &std::path::Path| x.to_string_lossy().into_owned();

        upsert(&conn, "p1", &p(&file), "export const base = '/v1';").unwrap();
        assert_eq!(list(&conn, "p1").len(), 1);
        assert_eq!(list(&conn, "p2").len(), 0);

        assert!(render_files(&conn, "p1", 1000, "").contains("/v1"));
        let big = render_files(&conn, "p1", 10, "");
        assert!(!big.contains("/v1"));
        assert!(big.contains("api.ts"));

        assert_eq!(
            conn.execute("DELETE FROM context_files WHERE project_id = ?1", ["p1"])
                .unwrap(),
            1
        );
        assert!(list(&conn, "p1").is_empty());

        // reindex with no prompts and no user paths leaves the set empty
        let r = reindex(&conn, "p1", None).unwrap();
        assert_eq!(r["files"], 0);
        assert_eq!(r["prompts"], 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Folder walk drops junk; ranking still surfaces the right file.
    #[test]
    fn collect_tree_skips_junk_and_ranks() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let root = std::env::temp_dir().join(format!("gen-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |rel: &str, body: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        write("src/login_form.rs", "fn submit() { validate_email(); }");
        write("src/unrelated.rs", "fn helper() {}");
        write("README.md", "docs about login");
        write("node_modules/dep/index.js", "junk");
        write("target/debug/build.rs", "junk");
        write("package-lock.json", "{}");
        write("src/app.min.js", "junk");
        write("src/types.d.ts", "junk");
        write("logo.svg", "<svg/>");
        write(".git/config", "junk");
        std::fs::write(root.join("photo.bin"), [0xff, 0xfe, 0x00, 0x99]).unwrap();
        write("env.local", "AWS_SECRET_ACCESS_KEY=hunter2");
        write("production.env", "TOKEN=abc");
        write("server.key", "-----BEGIN PRIVATE KEY-----");
        write("config/secrets.yml", "password: hunter2");
        write("deploy/credentials", "aws_secret_access_key = hunter2");

        let kept = collect_tree(&root);
        assert_eq!(kept.len(), 3, "only real source survives");
        let folder = root.to_string_lossy().into_owned();
        assert!(
            kept.iter().all(|(p, _)| p.starts_with(&folder)),
            "paths absolute"
        );
        for junk in [
            "node_modules",
            "target/",
            "package-lock",
            ".min.js",
            ".d.ts",
            ".svg",
            ".git",
        ] {
            assert!(!kept.iter().any(|(p, _)| p.contains(junk)), "leaked {junk}");
        }
        for secret in [
            "env.local",
            "production.env",
            "server.key",
            "secrets.yml",
            "credentials",
        ] {
            assert!(
                !kept.iter().any(|(p, _)| p.ends_with(secret)),
                "leaked secret {secret}"
            );
        }
        assert!(
            kept.iter().all(|(_, t)| !t.contains("hunter2")),
            "a secret reached collected content"
        );

        for (path, text) in &kept {
            upsert(&conn, "p1", path, text).unwrap();
        }
        let ranked = render_files(&conn, "p1", 200, "fix the login form validation");
        let first = ranked.find("login_form.rs").unwrap();
        assert!(ranked.find("unrelated.rs").is_none_or(|i| i > first));
        assert!(!render_files(&conn, "p1", 500, "").is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Context file write, rewrite, remove, plus IDE pointer files.
    #[test]
    fn context_file_written_and_removed() {
        let root = std::env::temp_dir().join(format!("ctx-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mdc = root.join(CONTEXT_FILE);

        let w = write_context_file(&root, Some("resume digest v1")).unwrap();
        for f in [CONTEXT_FILE, CURSOR_RULE, "AGENTS.md", "CLAUDE.md"] {
            assert!(w.iter().any(|x| x == f), "missing {f} in {w:?}");
        }
        let m = std::fs::read_to_string(&mdc).unwrap();
        assert!(m.starts_with("---\n") && m.contains("alwaysApply: true"));
        assert!(m.contains("resume digest v1"));
        // every pointer names the real context file
        for f in [CURSOR_RULE, "AGENTS.md", "CLAUDE.md"] {
            let body = std::fs::read_to_string(root.join(f)).unwrap();
            assert!(body.contains(CONTEXT_FILE), "{f} must point at the digest");
        }

        assert!(write_context_file(&root, Some("resume digest v1"))
            .unwrap()
            .is_empty());
        assert_eq!(
            write_context_file(&root, Some("resume digest v2")).unwrap(),
            vec![CONTEXT_FILE],
            "a digest change rewrites only the digest"
        );
        let m = std::fs::read_to_string(&mdc).unwrap();
        assert!(m.contains("v2") && !m.contains("v1"));

        write_context_file(&root, None).unwrap();
        assert!(!mdc.exists());
        assert!(!root.join(".cursor").exists());
        assert!(
            !root.join("AGENTS.md").exists(),
            "our own file goes with us"
        );
        assert!(!root.join("CLAUDE.md").exists());
        assert!(write_context_file(&root, None).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// User AGENTS.md gets a fenced block; removal restores it byte-for-byte.
    #[test]
    fn pointer_respects_user_content() {
        let root = std::env::temp_dir().join(format!("ctx-ptr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let agents = root.join("AGENTS.md");
        let theirs = "# My rules\n\nuse pnpm\n";
        std::fs::write(&agents, theirs).unwrap();

        write_context_file(&root, Some("digest")).unwrap();
        let body = std::fs::read_to_string(&agents).unwrap();
        assert!(body.starts_with(theirs), "user text stays first and intact");
        assert!(body.contains(POINTER_START) && body.contains(CONTEXT_FILE));
        // idempotent: a second sync adds nothing
        write_context_file(&root, Some("digest2")).unwrap();
        assert_eq!(std::fs::read_to_string(&agents).unwrap(), body);
        // an older wording of our block is replaced where it stands
        let old = format!(
            "{theirs}\n{POINTER_START}\nRead the old file.\n<!-- openprompt:end -->\nafter\n"
        );
        std::fs::write(&agents, &old).unwrap();
        write_context_file(&root, Some("digest3")).unwrap();
        let updated = std::fs::read_to_string(&agents).unwrap();
        assert!(
            updated.starts_with(theirs) && updated.ends_with("\nafter\n"),
            "{updated}"
        );
        assert!(!updated.contains("Read the old file.") && updated.contains("search_project"));
        assert_eq!(updated.matches(POINTER_START).count(), 1);
        std::fs::write(&agents, &body).unwrap();

        write_context_file(&root, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&agents).unwrap(),
            theirs,
            "removal restores the user's file exactly"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Digest sections: stack, evolution, workspace-relative paths.
    #[test]
    fn digest_stack_and_evolution() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let put = |path: &str, content: &str| {
            conn.execute(
                "INSERT INTO context_files(project_id, path, content, at) VALUES ('p1', ?1, ?2, 1)",
                params![path, content],
            )
            .unwrap();
        };
        put("/w/src/App.tsx", "export {}");
        put("/w/src/store.ts", "export {}");
        put("/w/core/lib.rs", "fn main() {}");
        put(
            "/w/package.json",
            r#"{"dependencies":{"react":"18","vite":"5"}}"#,
        );

        let stack = tech_stack(&conn, "p1");
        assert!(stack.contains("TypeScript (2 files)"), "{stack}");
        assert!(stack.contains("Rust (1 files)"));
        assert!(stack.contains("React") && stack.contains("Vite"));
        assert!(!stack.contains("Django"), "no phantom frameworks");
        assert_eq!(tech_stack(&conn, "empty"), "", "no files, no section");

        let day = 86_400_000u64;
        let now = crate::store::now_ms();
        crate::db::insert(
            &conn,
            "p1",
            "build the login page",
            "cursor",
            now - 3 * day,
            None,
            None,
        )
        .unwrap();
        crate::db::insert(&conn, "p1", "fix validation", "claude", now, None, None).unwrap();
        for _ in 0..2 {
            conn.execute(
                "INSERT INTO changes(prompt_id, project_id, path, before, after)
                 VALUES (1, 'p1', '/w/src/App.tsx', 'a', 'b')",
                [],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO changes(prompt_id, project_id, path, before, after)
             VALUES (2, 'p1', '/w/core/lib.rs', 'a', 'b')",
            [],
        )
        .unwrap();

        let evo = evolution(&conn, "p1", &["/w".to_string()]);
        assert!(evo.contains("2 prompts captured"), "{evo}");
        assert!(evo.contains("first 3 days ago") && evo.contains("latest today"));
        assert!(evo.contains("claude, cursor"));
        let hot = evo.find("src/App.tsx (2 changes)").expect("hotspot listed");
        let cooler = evo.find("core/lib.rs (1 changes)").expect("second hotspot");
        assert!(hot < cooler, "most-changed first");
        assert!(!evo.contains("/w/src"), "paths are workspace-relative");
        assert_eq!(evolution(&conn, "empty", &[]), "", "no prompts, no section");
    }

    /// On/off switch and instructions read off the project object.
    #[test]
    fn workspace_follows_the_ide() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let store = json!({ "projects": [
            { "id": "web", "folders": ["/code/site"] },
            { "id": "api", "folders": ["/code/api"] },
            { "id": "off", "folders": ["/code/off"], "active": false }
        ]});
        let add = |project: &str, source: &str, folder: &str, at: u64| {
            crate::db::insert(
                &conn,
                project,
                &format!("p{at}"),
                source,
                at,
                None,
                Some(folder),
            )
            .unwrap();
        };
        add("web", "cursor", "/code/site", 1);
        add("api", "claude", "/code/api", 2); // newest overall

        // the IDE holding the draft wins, not simply the newest prompt
        assert_eq!(
            current_workspace(&store, &conn, "cursor").as_deref(),
            Some("/code/site")
        );
        assert_eq!(
            current_workspace(&store, &conn, "claude").as_deref(),
            Some("/code/api")
        );
        // an IDE with no history of its own falls back to the newest anywhere
        assert_eq!(
            current_workspace(&store, &conn, "antigravity").as_deref(),
            Some("/code/api")
        );

        // A paused project is never "where we are working now".
        add("off", "antigravity", "/code/off", 3);
        assert_eq!(
            current_workspace(&store, &conn, "antigravity").as_deref(),
            Some("/code/api")
        );
    }

    /// Context file lives in a dot-directory so the auto-index cannot chase it.
    #[test]
    fn context_file_is_invisible_to_the_scanners() {
        let root = std::env::temp_dir().join(format!("ctx-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("main.rs"), "fn main() {}").unwrap();
        // a project that had the old top-level file
        std::fs::write(root.join(LEGACY_CONTEXT_FILE), "old").unwrap();

        let w = write_context_file(&root, Some("digest v1")).unwrap();
        assert!(w.iter().any(|f| f == CONTEXT_FILE));
        let path = root.join(CONTEXT_FILE);
        assert!(path.exists(), "written under .openprompt/");
        assert!(
            !root.join(LEGACY_CONTEXT_FILE).exists(),
            "legacy copy removed"
        );
        // self-ignoring, so it never lands in the user's commits
        assert_eq!(
            std::fs::read_to_string(root.join(CONTEXT_DIR).join(".gitignore"))
                .unwrap()
                .lines()
                .last(),
            Some("*")
        );

        // Neither walker sees it; that breaks the write→rescan→write loop.
        let indexed = collect_tree(&root);
        assert!(
            indexed.iter().all(|(p, _)| !p.contains("openprompt")),
            "context file must not be indexed into itself: {indexed:?}"
        );
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let folder = root.to_string_lossy().into_owned();
        crate::track::scan(&conn, &folder).unwrap(); // seed
        write_context_file(&root, Some("digest v2")).unwrap();
        assert_eq!(
            crate::track::scan(&conn, &folder).unwrap(),
            0,
            "rewriting the context file must not register as a change"
        );

        // unchanged content is not rewritten, and removal takes the folder too
        assert!(write_context_file(&root, Some("digest v2"))
            .unwrap()
            .is_empty());
        assert!(write_context_file(&root, None)
            .unwrap()
            .iter()
            .any(|f| f == CONTEXT_FILE));
        assert!(!root.join(CONTEXT_DIR).exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_defaults() {
        let store = json!({ "projects": [
            { "id": "p1" },
            { "id": "p2", "instructions": "  use pnpm  ", "contextOn": false, "indexOn": false }
        ]});
        assert_eq!(settings(&store, "p1"), (String::new(), true));
        assert_eq!(settings(&store, "p2"), ("use pnpm".to_string(), false));
        assert_eq!(settings(&store, "nope"), (String::new(), true));
        assert!(index_on(&store, "p1"));
        assert!(!index_on(&store, "p2"));
        assert!(index_on(&store, "nope"));
    }

    #[test]
    fn notes_section_omits_empty_and_other_projects() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let empty = crate::db::create_note(&conn, "p1").unwrap();
        let empty_id: i64 = empty["id"].as_str().unwrap().parse().unwrap();
        let filled = crate::db::create_note(&conn, "p1").unwrap();
        let filled_id: i64 = filled["id"].as_str().unwrap().parse().unwrap();
        crate::db::save_note(&conn, filled_id, "Todo", "{}", "- [ ] ship notes tab").unwrap();
        let other = crate::db::create_note(&conn, "p2").unwrap();
        let other_id: i64 = other["id"].as_str().unwrap().parse().unwrap();
        crate::db::save_note(&conn, other_id, "Secret", "{}", "do not leak").unwrap();
        // blank title uses Untitled; whitespace-only body is omitted
        crate::db::save_note(&conn, empty_id, "", "{}", "   ").unwrap();

        let out = render_notes(&conn, "p1");
        assert!(out.contains("## Notes"), "{out}");
        assert!(out.contains("### Todo"), "{out}");
        assert!(out.contains("- [ ] ship notes tab"), "{out}");
        assert!(!out.contains("Secret"), "{out}");
        assert!(!out.contains("do not leak"), "{out}");
        assert!(!out.contains("Untitled"), "{out}");

        crate::db::delete_note(&conn, filled_id).unwrap();
        assert_eq!(render_notes(&conn, "p1"), "");
    }

    /// Prompts, notes, and chats land in the index; deleting each drops its row.
    #[test]
    fn deleting_user_data_drops_index_rows() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_schema(&conn).unwrap();
        let pid = "idx-del";

        crate::db::insert(&conn, pid, "fix the login", "cursor", 1, None, None).unwrap();
        let prompt_id = last_prompt_id(&conn);
        let note = crate::db::create_note(&conn, pid).unwrap();
        let note_id: i64 = note["id"].as_str().unwrap().parse().unwrap();
        crate::db::save_note(&conn, note_id, "Todo", "{}", "ship the notes tab").unwrap();
        conn.execute(
            "INSERT INTO agent_sessions(id, project_id, folder, title, mode, cli, created_at, updated_at)
             VALUES ('s1', ?1, '/w', 'login chat', 'build', 'claude', 1, 1)",
            [pid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_messages(id, session_id, role, parts, created_at)
             VALUES ('m1', 's1', 'user', ?1, 1)",
            [json!([{"type":"text","text":"fix login"}]).to_string()],
        )
        .unwrap();

        reindex(&conn, pid, None).unwrap();
        let paths: Vec<String> = list(&conn, pid)
            .into_iter()
            .filter_map(|v| v["path"].as_str().map(str::to_string))
            .collect();
        assert!(
            paths.iter().any(|p| p == &prompt_path(prompt_id)),
            "prompt missing from {paths:?}"
        );
        assert!(
            paths.iter().any(|p| p == &note_path(note_id)),
            "note missing from {paths:?}"
        );
        assert!(
            paths.iter().any(|p| p == &chat_path("s1")),
            "chat missing from {paths:?}"
        );

        crate::db::delete_prompts(&conn, &[prompt_id]).unwrap();
        crate::db::delete_note(&conn, note_id).unwrap();
        conn.execute("DELETE FROM agent_messages WHERE session_id = 's1'", [])
            .unwrap();
        conn.execute("DELETE FROM agent_sessions WHERE id = 's1'", [])
            .unwrap();
        drop_paths(
            &conn,
            pid,
            &[prompt_path(prompt_id), note_path(note_id), chat_path("s1")],
        )
        .unwrap();

        let left: Vec<String> = list(&conn, pid)
            .into_iter()
            .filter_map(|v| v["path"].as_str().map(str::to_string))
            .collect();
        assert!(
            !left.iter().any(|p| p.starts_with("openprompt://")),
            "stale index rows: {left:?}"
        );
    }
}
