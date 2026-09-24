# Git Mode - technology stack and how the code works

Git Mode is the workspace's default view (the `Git / Agents` switcher in the
top toolbar). It is everything around the user's own coding activity: OpenPrompt
**scans the IDE, the agent window, and the CLI** of Cursor, Antigravity,
Claude, Codex and VS Code (Copilot Chat), captures every prompt typed there, **indexes** the prompts and the
files they touched, **enhances** drafts with that context, and shows
**prompt-based file changes** next to the repository state. The git operations
themselves (branch, commit, push, pull…) are documented separately in
[`3-git-operations.md`](./3-git-operations.md).

```
IDE / agent window / CLI transcripts                           AX chat draft
 (Cursor · Claude · Antigravity · Codex · VS Code)             (macOS/Win/Linux)
        │  notify watcher + 750ms reconcile                           │ arm
        ▼                                                             ▼
  capture/watch.rs ──parse.rs──► store::capture_prompt_deduped  tray Enhance
        │                                         │                       │
        │                              ~/.openprompt/prompts.db           │
        │                                (SQLite, WAL)                    ▼
        │                                         │              enhance::run
  15s scan loop ── track::scan ──► changes/baseline tables        (agent → API)
        │                                         │                       ▲
        └── context autosync ──► context_files/chunks (FTS5) ─────────────┘
                    │
                    ├──► openprompt --openprompt-mcp  (MCP server: Agent Mode + IDEs)
                    └──► .openprompt/OpenPrompt.context.mdc  (opt-in IDE context file)
```

## Technology stack

| Layer          | Technology                                                                     | Used for                                         |
| -------------- | ------------------------------------------------------------------------------ | ------------------------------------------------ |
| Desktop shell  | Tauri 2 (Rust)                                                                 | Window, tray, IPC, background threads            |
| File watching  | `notify` 6 (FSEvents / inotify / ReadDirectoryChanges) + 750 ms reconcile walk | Catching transcript growth the OS watcher misses |
| Database       | SQLite via `rusqlite` (bundled, WAL, FTS5)                                     | Prompts, file changes, context index             |
| Settings store | JSON (`~/.openprompt/store.json`, atomic tmp+rename)                           | Projects, folders, toggles                       |
| Ranking        | BM25 (FTS5) + recency bonus                                                    | Picking the excerpts Enhance attaches            |
| HTTP           | `ureq`                                                                         | Hosted enhance API (`openprompt.tech`)           |
| Accessibility  | `core-foundation` (macOS AX), `uiautomation` (Windows), AT-SPI (Linux)         | Reading the live chat draft for tray Enhance     |
| Agent protocol | ACP (see [`4-agent-mode.md`](./4-agent-mode.md))                               | Enhance via the connected CLI instead of the API |
| Frontend       | React 19 + TypeScript, Vite 7, Tailwind 4, shadcn/ui (base-ui)                 | Prompts pane, context view, diff sheet           |

## 1. Scanning the IDEs, agent windows and CLIs (capture)

Three engines, toggled in Settings (`settings.engines.{disk,ax}`):

### Disk engine (primary, all OSes) - `src-tauri/src/capture/`

Every prompt an IDE or CLI handles ends up in a transcript file on disk;
OpenPrompt watches those instead of the apps themselves. Watched roots
(`paths.rs::transcript_roots()`):

| Root                                                             | Tool                                                                                                                                                          |
| ---------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `~/.cursor/projects`                                             | Cursor (IDE + agent window + `cursor-agent` CLI)                                                                                                              |
| `~/.claude/projects`                                             | Claude Code CLI / Claude Desktop                                                                                                                              |
| `~/.gemini/antigravity/brain`                                    | Antigravity agent manager                                                                                                                                     |
| `~/.gemini/antigravity-cli/brain`                                | Antigravity CLI                                                                                                                                               |
| `~/.gemini/antigravity-ide/brain`                                | Antigravity IDE                                                                                                                                               |
| `~/.codex/sessions`                                              | Codex CLI + IDE extension + Desktop (shared rollout store)                                                                                                    |
| `<Code user dir>/User/workspaceStorage/*/chatSessions`           | VS Code chat (Copilot Chat and other participants), `Code` and `Code - Insiders` - `capture/vscode.rs`; the workspace comes from the sibling `workspace.json` |
| `~/Library/Application Support/Claude/local-agent-mode-sessions` | Claude Cowork sandboxes                                                                                                                                       |

`watch.rs` combines a `notify` watcher (2 s poll fallback) with a 750 ms
reconcile walk over all `*.jsonl`. Per-file byte offsets (plus any incomplete
trailing line) are persisted in `~/.openprompt/transcript-offsets.json`;
`seed_offsets_to_eof()` sets a first-seen file's offset to EOF so old history
is never imported. Each new line is deduplicated by a hash of `(path, line)`
(`prompts.dedupe_id`, UNIQUE).

`parse.rs` dispatches per tool:

- **Cursor** - `role=user` messages with `<user_query>`; the workspace folder
  is decoded from the dash-encoded project directory name by probing the
  filesystem. Assistant `tool_use` entries (Write / StrReplace / Delete)
  become authoritative file-edit records.
- **Claude** - `type=user` lines (not `isMeta`, not harness tags); the folder
  is the transcript's `cwd` (Cowork sandboxes resolve through the sibling
  `local_*.json` → `userSelectedFolders[0]`). `toolUseResult` Write/Replace
  edits carry `originalFile` for exact before/after.
- **Antigravity** - `USER_INPUT` + `USER_EXPLICIT` events with
  `<USER_REQUEST>`; transcripts carry no folder, so it is recovered from the
  first edit path, quoted folder mentions, or transcript history
  (`TRANSCRIPT_FOLDER` memo, `folder_from_history`). `CODE_ACTION` diff blocks
  become edits.
- **Codex** - `rollout-*.jsonl` files; prompts are `event_msg` lines with
  `payload.type = "user_message"` (the duplicate `response_item` copy of each
  turn is ignored, as are injected `<environment_context>` /
  `<user_instructions>` texts). The workspace is `session_meta.cwd` on the
  file's first line; `patch_apply_end` events become typed edits (`add` →
  write, `delete` → delete, `update` → touch).

Filtered out: subagent transcripts, slash-commands, interruption markers, and
OpenPrompt's own agent asks (`COMMIT_ASK_HEAD` / `ENHANCE_ASK_HEAD` - the CLIs
log everything we send as a `user` turn, and those must not come back as the
user's prompts).

**Project routing:** `store::capture_prompt_deduped` files the prompt under
the project whose watched folder is the longest prefix of the prompt's folder
(`project_for_folder`). Paused projects and unwatched folders drop the prompt.
Folderless prompts wait in an unassigned bucket; `track::adopt_unassigned`
claims them when the same source reveals its folder within 10 minutes, and a
30-minute purge cleans the rest.

### AX engine (agent-window scanning for Enhance) - `src-tauri/src/platform/`

The accessibility engine never stores prompts; it reads the **live chat draft**
in the frontmost Claude / Cursor / Antigravity / Codex / VS Code window
(`platform/shared.rs::WATCHED`, matched on whole words so `Code - Insiders` is
VS Code and `Xcode` is not; VS Code's "Chat Input" is accepted before the
Monaco-editor filter because the chat box _is_ a Monaco editor) (macOS AX every 200 ms,
Windows UI Automation, Linux AT-SPI) and arms the tray Enhance action when the
draft is ≥ 15 chars. After enhancing, `platform::apply_enhanced` writes the
rewritten text back into the chat box (AX set-value, paste fallback via
`arboard`/`enigo`). Requires the macOS Accessibility permission - `App.tsx`
polls `ax_trusted` and shows the red banner until granted.

## 2. Storage

- **`~/.openprompt/store.json`** - projects (`id`, `name`, `folders`,
  `active`, `instructions`, `contextOn`, `indexOn`, `indexPaths`) and settings.
- **`~/.openprompt/auth.json`, `github.json`** - credentials, sealed at rest
  (`secrets.rs`: ChaCha20-Poly1305 under a per-install key kept in the macOS
  Keychain, a Windows DPAPI blob or libsecret on Linux; owner-only key file
  where no secret service runs). Plaintext files from older builds are sealed
  on first read. The whole dir is `0700`.
- **`~/.openprompt/prompts.db`** (SQLite, WAL) - tables:

| Table                           | Purpose                                                                           |
| ------------------------------- | --------------------------------------------------------------------------------- |
| `prompts`                       | id, project_id, text, source, at, dedupe_id, favorite, folder, branch, commit_sha |
| `prompts_fts`                   | FTS5 mirror of prompt text                                                        |
| `baseline`                      | last-attributed content per `(folder, path)`                                      |
| `changes`                       | per-prompt before/after file snapshots, `reverted` flag                           |
| `context_files` / `context_fts` | indexed file bodies + FTS5                                                        |
| `context_chunks` / `chunks_fts` | ~50-line chunks + FTS5 mirror for retrieval                                       |

Prompts also record the git `branch` and short `commit` at capture time
(shown as badges in the prompt detail pane).

## 3. The project index

`context/walk.rs::reindex` builds one **universal index** from, in order:

1. every file the project's prompts changed (`changes` table) - prompts come
   from every connected CLI and IDE,
2. a walk of each project folder and each user-added `indexPaths` root
   (max 600 files per folder; hidden/build/vendor dirs, lockfiles, secrets,
   binaries and files > 256 KB are skipped),
3. Agent Mode's OpenViking task transcripts (newest 20, stored under their
   `viking://` URIs) - a finished pipeline run marks the project dirty so the
   next autosync folds it in. The same index flows back the other way: the
   agent pipeline reads the project digest, so both modes share one context.

Retrieval ranks BM25 over ~50-line chunks (path weighted 10× the body) with a
recency bonus for files the project's recent prompts changed - no model
download, nothing to set up. Background jobs stream progress on the
**`context-index`** Tauri event (`scanning → indexing → done|error`), which
`context-view.tsx` renders as the progress bar. Commands:
`add_context_files`, `remove_context_files`, `sync_context`.

IDE agents reach the index through OpenPrompt's MCP server (see
[Agent Mode](4-agent-mode.md#8-the-project-index-for-every-agent-mcprs-contextsharers)),
which reads it live - nothing in the repo. For IDEs without it, a project can
also have the **IDE context file** `.openprompt/OpenPrompt.context.mdc` (goal,
tech stack, evolution, work log) written into its folders, pointed to from
`.cursor/rules/openprompt.mdc`, `AGENTS.md` and `CLAUDE.md` so every chat
starts from it. That is the project's choice (Context → Index, `contextFileOn`);
without one it is on only while "Project index in your IDEs" is off. Sync and
autosync make the folders match: they write and refresh the file where it is
wanted, and take it (and our pointer blocks) out where it is not.

## 4. Enhance

End to end (`enhance.rs`):

1. The AX engine arms the current draft; the tray title flips to "Enhance".
2. Left-clicking the tray opens the `enhance-popup` webview
   (`src/enhance-popup.tsx`), which polls `enhance_status` every 350 ms and
   offers **Full** (with context) or **Wording** (grammar only).
3. `enhance_trigger` → `enhance::run` → `acp::oneshot`: every activated
   provider in turn. With `settings.enhanceAgent` on, the connected CLIs and
   the hosted API (`hosted.rs` → `POST https://openprompt.tech/api/desktop/enhance`,
   base64 payload, 56 kB body cap) are ordered by "Prioritize OpenPrompt" and
   quota headroom, and a provider that is out of quota hands over to the next
   while "Continue when quota runs out" is on.
4. Full mode attaches `enhance_context`: the project's saved context, built
   live (≤ 12 000 chars; no file in the folder needed), plus up to 4 ranked
   file excerpts when `indexOn` (total budget 20 000 chars), and asks the model
   to use only what the draft needs. Target length stays near the draft's (about
   1.5× its words + 20, at most 400). Wording mode is the draft alone: grammar
   and clarity at about its own length. Both write in the developer's own
   voice, never asking them anything. Agent Mode drafts, team role briefs and
   commit messages use `context::request_context`, the same digest-plus-files
   across every folder of the project.
5. The result is written back into the IDE's chat box and the tray flashes
   "Enhanced".

## 5. Prompt-based file changes

Two attribution paths converge on the `changes` table (`track.rs`):

- **Transcript edits** - when a parser sees a Write/Replace/Delete tool call,
  `record_edit` stores the exact before/after and rolls the `baseline`.
- **Disk scans** - `track::scan` walks the folder (skipping `node_modules`,
  `target`, `dist`, binaries, > 512 KB), diffs against `baseline`, and
  attributes differences to the **newest prompt** for that folder. A scan also
  runs right before each new prompt is inserted, so pending edits go to the
  prompt that caused them, not the next one.

`commands/scan.rs::spawn_scan_loop` repeats every 15 s: scan all watched
folders, purge stale unassigned prompts, garbage-collect orphaned baselines,
then autosync the context index for anything marked dirty.

Opening a prompt's diff (`get_changes`) also scans that prompt's folder first,
so edits the 15 s loop hasn't seen yet show up immediately.

**Revert:** `revert_prompt` restores each change's `before` only if the file
on disk still equals the recorded `after`; anything edited since is skipped
and reported. `revert_change` does the same for a single file - the per-file
**Discard** button in the diff sheet - while **Revert all files** undoes the
whole prompt. Reverted changes are flagged, and prompt rows show
`changes` / `revertedChanges` counts.

## 6. Frontend surfaces

| Surface                                     | Role                                                                                                                                                                     |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `src/App.tsx`                               | Polls `get_store` every 2 s (the live-update path - no frontend file watcher); merges "Load older" pages (200/page) from `get_prompts`; search/filter/sort in `useMemo`. |
| `src/components/workspace/prompts-pane.tsx` | The Prompts tab: list, source filter, favorites, change counts, manual rescan.                                                                                           |
| `src/components/workspace/detail-panes.tsx` | `PromptDiffPane` - the selected prompt's text, source/branch badges, per-file diffs, Copy and Revert.                                                                    |
| `src/components/diff-sheet.tsx`             | `FileDiff` - unified GitHub-style diff (LCS line matching, collapsible context, side-by-side image diffs).                                                               |
| `src/components/context-view.tsx`           | Per-project settings: instructions, context/index toggles, index paths (native file dialog), progress via `listen('context-index')`.                                     |
| `src/store.ts`                              | All types (`Prompt`, `Project`, `FileChange`, `ProjectContext`, `IndexProgress`…) and `invoke` wrappers.                                                                 |
