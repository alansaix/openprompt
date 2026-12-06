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
  15s scan loop ── track::scan ──► changes/baseline tables        (Pithub model)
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
| HTTP           | `ureq`                                                                         | Pithub: push, fetch, Enhance, commit messages    |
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
from it and when the last one came. The workspace's sidebar (**Monitoring**)
lists each tool by name only (its count and state are in the row's tooltip); any
row, one with no prompts too, shows that tool's captures, or _No prompts from it
yet_. The Captures bar's
**Monitoring** menu has a switch per tool; Settings → Capture has the same
switches with what each tool covers.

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
3. `enhance_trigger` → `enhance::run` → the model on Pithub (`hosted.rs` → the
   `enhanceWithContext` query on Pithub's data API, asked with the Pithub
   sign-in; context cut at 40 000 characters). Claude on Bedrock writes it, in
   the `pit` repo's `amplify/functions`. It is the only route: no local model,
   and no prompt sent through a CLI. There is no quota.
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
  attributes differences to the prompt whose **turn** was open when they
  happened: from when the prompt is sent until its turn ends (2.5 s quiet
  after the assistant's last line, `TURN_QUIET_MS`). The prompt is then
  sealed, so an edit made by hand afterwards belongs to no prompt. A scan also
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
| `src/components/workspace/detail-panes.tsx` | `PromptDiffPane` - the selected prompt's text, source/branch badges, per-file diffs, Copy and Revert.                                                                                                                                       |
| `src/components/diff-sheet.tsx`             | `FileDiff` - unified GitHub-style diff (LCS line matching, collapsible context, side-by-side image diffs).                                                                                                                                  |
| `src/components/context-view.tsx`           | Per-project settings: instructions, context/index toggles, index paths (native file dialog), progress via `listen('context-index')`.                                                                                                        |
| `src/components/index-details.tsx`          | The Index page's per-repository breakdown and the Preview of what an agent gets for a task.                                                                                                                                                 |
| `src/components/workspace/usage-pane.tsx`   | The Usage tab (see [section 7](#7-usage)).                                                                                                                                                                                                  |
| `src/components/project-workspace.tsx`      | The sidebar's **Repos** and **Projects** tabs. Repos is the repository list (`RepoList`) and the Git pane; Projects is the project picker, Captures, Usage and Monitoring. `side` lives in `App.tsx` and is remembered (`openprompt.side`). |
| `src/store.ts`                              | All types (`Prompt`, `Project`, `FileChange`, `ProjectContext`, `IndexProgress`…) and `invoke` wrappers.                                                                                                                                    |

## 7. Usage

The workspace's **Usage** item shows how each AI tool was used to build the
project, and how that usage went into each pit batch. It joins things
OpenPrompt already records, and reads nothing of git's:

- **Tokens** - `capture/tokens.rs` reads the usage lines of the same transcripts
  prompts come from and bills them to the prompt the transcript's last user turn
  became (`prompt_usage`). Claude logs `message.usage` once per content block,
  so lines of one API message are folded by message id; Codex logs a running
  thread total (`token_count`), billed by how far it grew; VS Code (Copilot)
  puts `promptTokens` / `completionTokens` on each finished request; the
  Copilot CLI logs one total when its session closes (`session.shutdown`), so a
  run's tokens land on the session's last prompt. Cursor (Grok Build) logs no
  token counts in its transcripts: `capture/cursor_usage.rs` reads them every
  five minutes from its usage list (the dashboard's, with the same sign-in as
  its usage ring), one entry per model call with the conversation it ran for.
  That id names the transcript, so each call goes to the prompt of that
  conversation running at the time; a subagent's to its parent's. Each call is
  counted once (`cursor_usage_events`), and nothing is asked for while there
  is no Cursor prompt from the last two days. Antigravity logs no token
  counts - its prompts show as prompts and code only.
  A user turn that is not kept (a paused project) stops the billing until the
  next prompt.
- **Code** - the prompt-attributed `changes` rows, counted into lines added and
  removed the first time the tab needs them and cached on the row (a trigger
  clears the counts when the row's `before`/`after` changes).
- **Pit** - the batch each prompt is in (`batch`, null for main) and the pit
  commit that holds it (`commit`, null when not committed), both from `pit.rs`.

`get_usage` returns every prompt of the project as a compact row;
`src/lib/usage.ts` slices that by batch, time range, tool and model in the page, so
filters re-render without asking again. Like Captures, it opens on the batch
checked out in the Batches pane; _All batches_ beside it shows the whole project,
and the choice is remembered. **Committed** counts the prompts in a pit
commit and the distinct pit commits. **By batch** lists the same figures per
batch - main first, then the made ones (`byBatch`): tools, prompts, tokens,
lines, commits, last activity. Clicking a batch lists its prompts, newest first;
a prompt opens its file changes in the prompt pane.

**On the account.** Nothing goes to the user's Pithub account on its own. A project goes
when it is pushed: _Push_ in its Batches pane (`pit.rs::push` → `pithub_sync.rs::sync`),
while the app is connected. Settings → _Connections_ takes the site's address and signs in
to it in the browser, by email or Google (`pithub.rs`: Cognito hosted UI + PKCE on
`localhost:17891`, the session sealed in `~/.openprompt/pithub.json`). It is the app's
only OpenPrompt sign-in, and Enhance, commit messages and teams run on Pithub with it. The site says which sign-in page and data API it
uses (`GET <site>/api/desktop/auth-config`), so none of that is built in. Connecting
sends nothing, and neither does a timer or a captured prompt. Disconnect leaves what was
pushed on Pithub. The GitHub
sign-in is per device and is never sent. A random per-install id
(`~/.openprompt/device-id`) keeps two machines on one account apart.

A push carries pit's data only. No code, no git commit and no branch goes: code is pushed
with git, in Repos. What goes, as parts of one table in Pithub's Amplify data API
(`SyncPart`: account, key, hash, body - the shapes are `lib/sync-parts.ts` in the `pit` repo):

| Part                         | Holds                                                                                                         |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------- |
| `repo:<repo id>:<device>`    | Folder name and remote (`github.com/owner/repo`, never credentials or a local path)                           |
| `project:<uid>:<device>`     | Name, its repositories' ids, how many prompts it has                                                          |
| `prompt:<uid>:<at>:<prompt>` | The newest 300 prompts of a project: the first 600 characters, tool, tokens per model, files with line counts |
| `detail:<prompt>`            | The whole prompt (20 000 characters) and each file's changed lines, under 300 KB                              |
| `pit-batch:<uid>:<batch>`    | A made batch: its name, when it was made and pushed, and its prompts' ids. Main has no part.                  |
| `pit-commit:<uid>:<commit>`  | A pit commit: its message, when it was made, its batch (none for main) and its prompts' ids                   |
| `device:<device>`            | This machine's name, OS, app version, and when it last pushed something                                       |

File paths are inside their repository, never a path of this machine. Each part is hashed
and only changed ones are written (`~/.openprompt/pithub-sync.json`), through Pithub's
`pushParts` mutation only (`push_parts`), up to 25 parts or 700 KB per request. Pithub, not
the app, checks the account may write the project (its owner, or a current member of the
owner's team for it; anyone else is refused with the owner's email) and decides which team
the parts carry (`amplify/functions/pushParts` in the `pit` repo). A part of the pushed
project gone from here is deleted there. A detail is built only when it is sent, because
that reads every file the prompt changed. A project deleted on the website stays on the
device: the next push sees that Pithub no longer holds it, forgets what it counted as sent
(`forget`), and sends the project whole.

**On a new device.** Settings → _Connections_ lists the account's projects that are not all
here (`pithub_account`): one this device does not have, or one with a repository missing.
_Bring here_ (`pithub_restore`) asks for a folder when something has to be cloned, clones
each missing repository from GitHub into it with this device's GitHub sign-in
(`git::clone_github`, under the team's clone rule), then makes the project with the same
`uid` - or adds the folders to the one already here - and copies its earlier prompts from
the other devices into the local history, in the batches and commits they were pushed in
(`pit::adopt`). _Pull_ in the Batches pane does that copy again later. A repository with no
GitHub remote is skipped and named. A copied prompt carries what Pithub lists: the first 600
characters, the files with their line counts, the tokens. It is marked (`dedupe_id` starting
`pithub:`), so it is never sent back as a prompt, never counted twice on the website, and
never reverted onto this device's files.
From there the project is indexed like any other, and an agent reads it through the MCP
server.

**Teams** (`pithub.rs::team`, `pithub_sync.rs`). A team is made for one project, picked when
it is made, and shares only that one; another project is another team. Teams are made and
run on OpenPrompt web (`/protected/team`, `/protected/billing`): create, invite by email,
accept or decline, remove, leave, delete, and pay through Stripe (the `pit` repo's
`amplify/functions/teams` and `docs/5-stripe.md`). A team is a group of its user pool.
Settings → Team in the app is read only (`team-card.tsx`, `my_teams`): each team, your role,
its members with their GitHub logins, empty seats, invitations and whether its plan is
paid, with **Manage on the web**; it reads again when the window gets focus. Each read links
each project here to the team made for it, and unlinks one whose team is gone
(`reconcile_teams`, `project.team`). A push then writes the project's parts with that team on
them, so every member may read them; each member writes only their own. Pull and Bring here
read every member's parts of a team project (`list_in` with the team). Alone the app is free;
a team is $4.90/month or $49/year with 3 members, extra members an add-on on the same bill
(`amplify/constants.ts` in the `pit` repo). The app shows what the hub answers, so it holds no
prices of its own.

**A team's GitHub repositories** (`github.rs`, `pithub_sync::share_repos`). Members clone a
team project's private repositories with their own GitHub. The app links each member's
connected GitHub login to their account (`custom:github`). The owner's app, when it reads
teams and after it pushes a team project, adds each linked member as a collaborator with
push access on the project's GitHub repositories, and takes off one who left. It only removes
collaborators it added (the list stays on the owner's device), and needs admin rights on
each repository; a refusal is shown under Settings → Team. A member's app accepts the
GitHub invitations before _Bring here_ clones.

**One project across devices** (`identity.rs`). A project's local `id` keys everything on
this device; what leaves it is its `uid`, a UUID made when the project is created. A
project brought from another device (Settings → Connections → _Bring here_) keeps that
device's uid, so the two are one project on Pithub. Nothing else links projects across
devices: two with the same name or a repository in common stay two, and there is no
Devices tab or matching question when creating a project. Each folder has a repository id
beside it (`repos`, folder → id): `g` and 20 hex digits hashed from the repository's first
root commit and the folder's place in it - the same in every clone, under any folder name,
on any machine - or a UUID for a folder outside git, upgraded to the git id once it has
history. Nothing is written into the repository.

**Resetting usage.** A project's usage can start over from a moment: `usageResetAt` on the
project (epoch ms, `usage::counted_from`; an older reset of the whole device in
`settings.usageResetAt` still counts). `usage::report` counts only prompts captured from
then, so the Usage tab starts over; the prompts and batches stay (Captures, diffs, revert).
Settings → App → Usage (`ResetUsageCard`) lists every project with a Reset button;
`usage_reset` sets it for that project, under the team rule that guards turning capture off
(`changeCapture`). The Usage pane itself has no reset. It does not change what is on Pithub.

**Pit: batches and commits** (`pit.rs`). Git works on one repository and its code; pit
works on one project and what was asked in it. The two are kept apart: no pit command reads
or runs git, and nothing here shows a git commit, a branch or a working tree. A project's
Batches pane is where pit's commands are:

| Command                   | In the pane                                                                                                                                      |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| `pit status`, `pit log`   | Main and the made batches, which one is current, and what was captured since the last push                                                       |
| `pit batch <name>`        | _New batch_: makes a batch and checks it out. _Delete batch_ puts its prompts back in main.                                                      |
| `pit checkout <batch>`    | _Check out_ on a batch row, or the **Current batch** menu in the Captures toolbar. The checked-out batch says _Checked out_; new prompts join it |
| `pit commit -m <message>` | _Commit_, in an opened batch: its prompts in no commit yet, under one message. _Undo_ on one                                                     |
| `pit move`                | The menu on an uncommitted prompt: to another batch, or to another project                                                                       |
| `pit show <batch>`        | An opened batch: usage per model, the prompts not committed, its commits, the files changed                                                      |
| `pit push`                | _Push_ (_Push · N_ when N prompts wait): the project to Pithub, as above                                                                         |
| `pit pull`                | _Pull_: the prompts, batches and commits the account's other devices, and the team's members, pushed                                             |

Push and Pull run outside the pane (`src/lib/jobs.tsx`): one job per project at a time, so
leaving the tab does not stop one, its toast still shows, and the pane opened again shows it
running.

A **batch** works as a branch does. Every project has **main**: its prompts in no other
batch (`prompts.batch_id IS NULL`), with no row of its own. A made batch is a row in
`batches`, with a random id and a name used once in the project. One batch is **current**
(`batches.current`; none set is main), and a captured prompt joins it (`db::insert`), so
capture knows nothing more of batches than that.

A **commit** is pit's own (`pit_commits`), not git's: a message over the batch's prompts
that were in no commit yet (`prompts.pit_commit`). A batch takes any number, one after
another, and main takes them too. Nothing is staged and no repository is touched. A prompt
in a commit is not moved; _Undo_ deletes the commit and leaves its prompts in the batch.
Deleting a batch moves its prompts and its commits to main. Both ask first: the batch, or
the commit and its message, cannot be brought back.

A prompt's page names its batch, and the Usage pane lists usage by batch. Captures shows
the checked-out batch's prompts and no others, as `git log` shows the branch that is checked
out; another batch is seen by checking it out, from the Captures toolbar's **Current batch**
menu or the Batches pane (where batches are also made, committed and deleted). The
sidebar's Captures item counts the checked-out batch's prompts. The
model is `docs/git-and-pit.md` in the `pit` repo.
