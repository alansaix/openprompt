# Git Mode - technology stack and how the code works

The workspace sidebar has two tabs. **Repos** lists every repository on the
list and is where git happens (see [`3-git-operations.md`](./3-git-operations.md)).
**Projects** is the monitoring side: the open project's Captures and Usage.
A repository comes first and works with git on its own; a project is made from
repositories afterwards, and monitoring is what adding one to a project turns on.

Git Mode is the project side. It is everything around the user's own coding activity: OpenPrompt
**scans the IDE, the agent window, and the CLI** of Cursor, Antigravity,
Claude, Codex, VS Code (Copilot Chat) and the Copilot CLI, captures every prompt typed there, **indexes** the prompts and the
files they touched, **enhances** drafts with that context, and shows
**prompt-based file changes** next to the repository state. The git operations
themselves (branch, commit, push, pull…) are documented separately in
[`3-git-operations.md`](./3-git-operations.md).

```
IDE / agent window / CLI transcripts                           AX chat draft
 (Cursor · Claude · Antigravity · Codex · VS Code · Copilot)   (macOS/Win/Linux)
        │  notify watcher + 750ms reconcile                           │ arm
        ▼                                                             ▼
  capture/watch.rs ──parse.rs──► store::capture_prompt_deduped  tray Enhance
        │                                         │                       │
        │                              ~/.openprompt/prompts.db           │
        │                                (SQLite, WAL)                    ▼
        │                                         │              enhance::run
  15s scan loop ── track::scan ──► changes/baseline tables        (hosted API)
        │                                         │                       ▲
        └── context autosync ──► context_files/chunks (FTS5) ─────────────┘
                    │
                    └──► openprompt --openprompt-mcp  (MCP server: IDEs + CLIs)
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
| Frontend       | React 19 + TypeScript, Vite 7, Tailwind 4, shadcn/ui (base-ui)                 | Prompts pane, context view, diff sheet           |

## 1. Scanning the IDEs, agent windows and CLIs (capture)

Two engines, toggled in Settings → Capture (`settings.engines.{disk,ax}`).
OpenPrompt sends no prompt through these tools: one typed in a terminal CLI is
captured the same way as one typed in an IDE, from the file the tool writes.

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
| `~/.copilot/session-state`                                       | Copilot SDK sessions - `capture/copilot.rs`. `workspace.yaml` names the client: VS Code's agent host is filed as `vscode`, the Copilot CLI as `copilot`       |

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
  become authoritative file-edit records. Cursor writes a turn once it is over,
  so its files changed before the prompt arrives: like VS Code, its prompt
  starts late (`track::begin_prompt_late`) and takes the files written since
  the `<timestamp>` on its line (`cursor::sent_at`, to the minute).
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

- **Copilot CLI** - `user.message` events in `events.jsonl`; the folder is the
  session's `workspace.yaml` `cwd`. `apply_patch` / `edit` / `create` tool
  calls become edits. A session written by any other client (a git client
  asking for a commit message) is not captured.

Filtered out: subagent transcripts, slash-commands, interruption markers, and
the asks earlier versions of OpenPrompt sent through a CLI
(`capture/own_asks.rs` - the CLIs logged them as `user` turns, and a rescan of
those transcripts must not bring them back as the user's prompts).

**Which tools are monitored.** Each source can be switched off
(`settings.sources.<id>`, a missing key is on), and nothing is read until the
"Monitor my AI tools" permission is granted (`permissions::granted("ide")`).
`monitored_tools` (`commands/settings.rs`) reports, per tool: whether it is
installed, whether it is being read, and how many prompts the open project has
from it and when the last one came. The workspace shows that in its sidebar
(**Monitoring**) and in the Captures bar's **Monitoring** menu, where each tool
has a switch; Settings → Capture has the same switches with what each tool
covers.

Off means off. A prompt from a tool that is switched off is read and dropped.
While the permission is not granted or the disk engine is off, `watch.rs` moves
each transcript's offset to its end as it grows (`skip_while_off`), so turning
monitoring back on resumes with the next prompt typed - nothing typed in
between arrives late. **Rescan** is how the user asks for a gap to be filled.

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
  `active`, `instructions`, `contextOn`, `indexOn`, `indexPaths`), `repos` (the
  repository list, by folder) and settings.
- **`~/.openprompt/auth.json`, `github.json`** - credentials, sealed at rest
  (`secrets.rs`: ChaCha20-Poly1305 under a per-install key kept in the macOS
  Keychain, a Windows DPAPI blob or libsecret on Linux; owner-only key file
  where no secret service runs). Plaintext files from older builds are sealed
  on first read. The whole dir is `0700`.
- **`~/.openprompt/prompts.db`** (SQLite, WAL) - tables:

| Table                           | Purpose                                                                                       |
| ------------------------------- | --------------------------------------------------------------------------------------------- |
| `prompts`                       | id, project_id, text, source, at, dedupe_id, favorite, folder, branch, commit_sha             |
| `prompts_fts`                   | FTS5 mirror of prompt text                                                                    |
| `baseline`                      | last-attributed content per `(folder, path)`                                                  |
| `changes`                       | per-prompt before/after file snapshots, `reverted` flag, cached `added`/`removed` line counts |
| `prompt_usage`                  | tokens each prompt's turn billed (input, output, cache read/write, requests, model)           |
| `context_files` / `context_fts` | indexed file bodies + FTS5                                                                    |
| `context_chunks` / `chunks_fts` | ~50-line chunks + FTS5 mirror for retrieval                                                   |

Prompts also record the git `branch` and short `commit` at capture time
(shown as badges in the prompt detail pane).

**Deleting a project** (`delete_project`) removes every row it owns - prompts,
usage, changes, baselines, index, notes - with `secure_delete` on, so the
freed pages are zeroed rather than left holding the text; plus its mini-git
repo (`~/.openprompt/prompt-git/<id>`). What versions up to 1.0.7 saved for the
project - Agent Mode chats, team agents and their transcript files under
`~/.openprompt/viking/.../sessions/<id>` - goes with it (`legacy.rs`,
`db::LEGACY_TABLES`). A re-index queued before the delete
is dropped, not run against the dead id. Deleting the **last** project empties
every table and FTS index (unassigned prompts and rows earlier builds orphaned
included), then `VACUUM`s the file and truncates the WAL. Credentials, the
device id, transcript offsets and `usage-sync.json` stay: they are not project
data, and the last is how the website learns the project's days are gone.

## 3. The project index

`context/walk.rs::reindex` builds one **universal index** from, in order:

1. every file the project's prompts changed (`changes` table) - prompts come
   from every monitored CLI and IDE,
2. a walk of each project folder and each user-added `indexPaths` root
   (max 600 files per folder; hidden/build/vendor dirs, lockfiles, secrets,
   binaries and files > 256 KB are skipped - by name and size, before they
   take a place under the cap).

Retrieval ranks BM25 over ~50-line chunks (path weighted 10× the body), then
by how many of the request's words a chunk holds, with a recency bonus for
files the project's recent prompts changed - no model download, nothing to set
up. Near-misses (a file sharing one word with the request) are cut, and what
goes out is the lines around the match with their line numbers, not whole
chunks (`context/focus.rs`; see
[The MCP server](4-mcp-server.md#the-project-index-for-every-agent-mcprs-contextsharers)). Background jobs stream progress on the
**`context-index`** Tauri event (`scanning → indexing → done|error`), which
`context-view.tsx` renders as the progress bar. Commands:
`add_context_files`, `remove_context_files`, `sync_context`.

**What the index holds, per repository.** A project can span four or five
repositories, so the project's **Index** page splits the index by folder
(`index_details` → `context/details.rs`, rendered by `index-details.tsx`). Each
folder's card shows its branch, files and approximate tokens indexed, coverage
against a stat-only walk of the folder on disk (`walk::survey`: how many text
files it has, and a warning when it has more than the 600 the walk takes), what
was left out and why (secrets, generated, binary, over 256 KB, never-walked
folders such as `node_modules`), languages, frameworks from its manifests, its
top folders by file count, the prompts captured there by tool, and the files
prompts changed most. Below that: the added paths, changed files outside every
folder, and the saved prompts and notes, each with its size.

**Preview** (`index_preview`) asks the index the way an agent would: type a
task and see the `project_context` answer word for word, the words the task was
matched as (`delet*`), and the files and lines `search_project` would return,
grouped by repository, with what each answer costs in tokens.

IDE agents reach the index through OpenPrompt's MCP server (see
[The MCP server](4-mcp-server.md#the-project-index-for-every-agent-mcprs-contextsharers)),
which reads it live - nothing is written into the repo. Earlier versions wrote
`.openprompt/OpenPrompt.context.mdc` into each folder, with a Cursor rule and a
fenced pointer in `AGENTS.md` / `CLAUDE.md`; Sync and autosync take those out
wherever they are still found (`context::remove_leftovers`), leaving the user's
own text in those files as written.

## 4. Enhance

End to end (`enhance.rs`):

1. The AX engine arms the current draft (`enhance::arm`); the notch shows that
   a draft can be enhanced.
2. The notch (`src/notch/notch-app.tsx`) reads `enhance_status` and offers
   **Full** (with context) or **Wording** (grammar only).
3. `enhance_trigger` → `enhance::run` → the hosted API (`hosted.rs` →
   `POST https://openprompt.tech/api/desktop/enhance`, base64 payload, 56 kB
   body cap). It is the only route: no local model, and no prompt sent through
   a CLI. `account::check` refuses the call once the day's allowance is spent.
4. Full mode attaches `enhance_context`: the part of the project's saved
   context the draft is about, built live (≤ 6 000 chars; no file in the folder
   needed), plus the matching lines of up to 4 ranked files when `indexOn`
   (total budget 20 000 chars), and asks the model to use only what the draft
   needs. Target length stays near the draft's (about
   1.5× its words + 20, at most 400). Wording mode is the draft alone: grammar
   and clarity at about its own length. Both write in the developer's own
   voice, never asking them anything.
5. The result is written back into the IDE's chat box and the notch shows the
   outcome for two seconds.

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

| Surface                                     | Role                                                                                                                                                                                                                                        |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/App.tsx`                               | Polls `get_store` every 2 s (the live-update path - no frontend file watcher); merges "Load older" pages (200/page) from `get_prompts`; search/filter/sort in `useMemo`.                                                                    |
| `src/components/workspace/prompts-pane.tsx` | The Prompts tab: list, source filter, favorites, change counts, manual rescan.                                                                                                                                                              |
| `src/components/workspace/monitoring.tsx`   | Which AI tools are monitored for the open project: the sidebar's Monitoring list and the Captures bar's Monitoring menu, both from `monitored_tools`.                                                                                       |
| `src/components/workspace/limits-panel.tsx` | Captures → View → _Plan & limits_: each tool's plan and limit windows (`tool_limits`, see [The MCP server and plan limits](4-mcp-server.md#plans-and-limits-limitsrs)).                                                                     |
| `src/components/workspace/detail-panes.tsx` | `PromptDiffPane` - the selected prompt's text, source/branch badges, per-file diffs, Copy and Revert.                                                                                                                                       |
| `src/components/diff-sheet.tsx`             | `FileDiff` - unified GitHub-style diff (LCS line matching, collapsible context, side-by-side image diffs).                                                                                                                                  |
| `src/components/context-view.tsx`           | Per-project settings: instructions, context/index toggles, index paths (native file dialog), progress via `listen('context-index')`.                                                                                                        |
| `src/components/index-details.tsx`          | The Index page's per-repository breakdown and the Preview of what an agent gets for a task.                                                                                                                                                 |
| `src/components/workspace/usage-pane.tsx`   | The Usage tab (see [section 7](#7-usage)).                                                                                                                                                                                                  |
| `src/components/project-workspace.tsx`      | The sidebar's **Repos** and **Projects** tabs. Repos is the repository list (`RepoList`) and the Git pane; Projects is the project picker, Captures, Usage and Monitoring. `side` lives in `App.tsx` and is remembered (`openprompt.side`). |
| `src/store.ts`                              | All types (`Prompt`, `Project`, `FileChange`, `ProjectContext`, `IndexProgress`…) and `invoke` wrappers.                                                                                                                                    |

## 7. Usage

The workspace's **Usage** item shows how each AI tool was used to build the
project, and how that usage went into each branch - each branch being the
feature it built. It joins three things OpenPrompt already records:

- **Tokens** - `capture/tokens.rs` reads the usage lines of the same transcripts
  prompts come from and bills them to the prompt the transcript's last user turn
  became (`prompt_usage`). Claude logs `message.usage` once per content block,
  so lines of one API message are folded by message id; Codex logs a running
  thread total (`token_count`), billed by how far it grew; VS Code (Copilot)
  puts `promptTokens` / `completionTokens` on each finished request; the
  Copilot CLI logs one total when its session closes (`session.shutdown`), so a
  run's tokens land on the session's last prompt. Cursor and
  Antigravity log no token counts - their prompts show as prompts and code only.
  A user turn that is not kept (a paused project) stops the billing until the
  next prompt.
- **Code** - the prompt-attributed `changes` rows, counted into lines added and
  removed the first time the tab needs them and cached on the row (a trigger
  clears the counts when the row's `before`/`after` changes).
- **Git** - every prompt already carries the branch it was typed on.
  `usage.rs::report` reads each folder's branch tips, which branches the default
  branch has merged, and the commits (with their files) since a day before the
  oldest prompt that changed a file there. A prompt's work counts as
  **committed** in the first commit after it, reachable from its branch, that
  touches one of its files (any branch when the branch is gone).

`get_usage` returns every prompt of the project as a compact row plus each repo's
branches; `src/lib/usage.ts` slices that by time range, tool and branch in the
page, so filters re-render without asking again. Picking a branch scopes every
figure to it and lists its commits newest first, each with the prompts it
carried, then the prompts whose changes are not committed yet; a prompt opens
its file changes in the prompt pane.

**On the web.** `usage_sync.rs` sends the same numbers to the user's account on
openprompt.tech (`POST /api/desktop/usage`), where the dashboard's _Usage_ page shows them -
on a team plan, the team owner's shows every member's too. Counts only - per project, local day,
repository, branch and tool: prompts, tokens, lines, commits, model names. Never prompt text,
file paths or code; the project's name, its repositories' folder names (never their paths)
and branch names are the only words. It syncs when
something it reports changes, not on a timer: a prompt captured, its tokens or files, a
project renamed or deleted, and a commit, checkout or reset in a watched repository (the
15 s scan reads each folder's branch tip from git's files). One agent turn is one sync -
it waits for 5 s of quiet, or 30 s at most - and a failed sync is tried once more a minute
later, then on the next change. It sends the project-days whose hash changed
(`~/.openprompt/usage-sync.json`), in base64 bodies under the WAF's 8 KB cap. A
random per-install id (`~/.openprompt/device-id`) keeps two machines on one account apart.
Settings → App → _Usage on openprompt.tech_ turns it off (`settings.usageSync`). The web
side is `openprompt-web/docs/4-usage.md`.

**One project across devices** (`identity.rs`). A project's local `id` keys everything on
the device and never changes; what syncs is its `uid`, a UUID made when it is created (one
made before uids gets one dated from its creation). Devices holding the same `uid` hold the
same project, and the website counts their usage as one; it never merges two uids because
their names match. Each folder has a repository id beside it (`repos`, folder → id): `g` and
20 hex digits hashed from the repository's first root commit and the folder's place in it -
the same in every clone, under any folder name, on any machine - or a UUID for a folder
outside git, upgraded to the git id once it has history. Nothing is written into the
repository. Each sync also sends every project's uid, name and repositories (folder name and
id), the account's registry (`GET /api/desktop/projects`), and after a sync the app reads
what the other devices published:

| On another device                               | What happens                                                           |
| ----------------------------------------------- | ---------------------------------------------------------------------- |
| Same name, a repository in common (or a subset) | Joined automatically: the older uid wins, so every device lands on one |
| A repository in common, another name            | Suggested - the user links it or not                                   |
| Same name, no repository in common              | Suggested as probably different; never joined                          |
| Two older plain matches                         | Left to the user                                                       |

Only projects still matching automatically (`autoLink`) join by themselves; linking, keeping
a project separate in the Create dialog, or _Use a separate ID_ makes it the user's call from
then on. A new uid re-sends the project's days under it and empties the old ones. One uid is
held by one project per device. Project settings → _Devices_ shows the ID, which device has
which repository, the suggestions, linking by hand (a rename, or folders outside git), and
unlinking.

**Resetting usage.** Usage can start over from a moment: `settings.usageResetAt` (epoch ms,
`usage::counted_from`). `usage::report` counts only prompts captured from then, so the Usage
tab and what syncs both start over; the prompts themselves stay (Captures, diffs, revert).
Settings → App → _Reset usage…_ (`usage_reset`) does it for this device: it deletes what the
device synced (`POST /api/desktop/usage/reset`, its project-days and branch states - not its
project listing, which is identity, not usage), forgets the sync hashes, and counts from now.
Signed out or offline, the local reset happens at once and the website's copy is deleted on
the next sync that reaches it (`resetPending`). _Reset usage_ on the website does the whole
account: every sync carries the reset it counts from (`device.resetAt`), and a website reset
since then is answered with its instant instead of being stored - the app counts from it,
forgets what it sent, and sends again. A device with sync off keeps its own count. Both
resets answer to the team rule that guards turning usage sync off (`changeCapture`).
