# The MCP server and plan limits - how the code works

Two things OpenPrompt does for the AI tools you already use, without running
any of them:

- **The project index, for every agent** - an MCP server the IDEs and CLIs
  start themselves, so an agent working in one folder can see the whole
  project (`mcp.rs`, `mcp/install.rs`, `context/share.rs`, `context/focus.rs`).
- **Plans and limits** - each tool's plan and how much of its limit is used,
  read from the sign-in that tool already has (`limits.rs`, `tools.rs`).

OpenPrompt sends no prompt through any of these tools: there is no chat, no
task and no terminal for them in the app. It reads what they write (see
[Git Mode](2-git-mode.md#1-scanning-the-ides-agent-windows-and-clis-capture))
and answers when one of them asks its MCP server. The one program it still
starts is `claude`, for two housekeeping jobs: `claude mcp add-json` /
`claude mcp remove` to register the MCP server with Claude Code, and, when
Claude's usage endpoint cannot be read with the stored sign-in,
`claude --print /usage` (and `claude -p` near expiry, to renew the token) for
the limits below.

## The project index, for every agent (`mcp.rs`, `context/share.rs`)

An agent runs in one folder, but a project can be several (a frontend and a
backend). OpenPrompt's MCP server gives it the rest: the app's own binary run
as `openprompt --openprompt-mcp` offers three read-only tools, cheapest first:
`project_context` (folders + saved context, trimmed to a `focus`),
`search_project` (where something is in the index - files of every folder,
prompts, notes - and the lines around it) and `read_project` (exact lines of
one indexed file, prompt or note). A fourth, `project_skill`, hands over the
project's skills (below).

**Paying for the part a task needs (`context/focus.rs`).** The whole saved
context is a few thousand tokens, and handing it to every task meant paying
that each time for mostly unrelated history. So what goes out is chosen
against the request, not cut at a length:

| Call                                          | What comes back                                                                                                                                                                                                                               |
| --------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `project_context { focus }`                   | Goal, instructions, stack and folders whole; the notes the focus names (others by title and `openprompt://note/<id>`); the hotspots it names; the latest 3 prompts plus up to 6 earlier ones about it (BM25 over prompt text). ≤ 6 000 chars. |
| `project_context` (no focus)                  | The overview: every note while they fit, top hotspots, the latest 5 prompts.                                                                                                                                                                  |
| `project_context { full: true }`              | Everything saved, as before (≤ 12 000 chars).                                                                                                                                                                                                 |
| `search_project { detail: "paths" }`          | One line per file: `path:line - the best matching line`.                                                                                                                                                                                      |
| `search_project` (default `snippets`)         | The lines around each match with their line numbers - the lines holding the most of the query's words first, ± 3 lines, ≤ 40 per file, ≤ 8 000 chars.                                                                                         |
| `search_project { detail: "chunks" }`         | The matching ~50-line chunks whole, as before.                                                                                                                                                                                                |
| `read_project { path, start_line, end_line }` | Lines of one file in the project's index (≤ 400 per call; fresh from disk when the file is still there), or a prompt or note by its `openprompt://` path. A path relative to a project folder works when one indexed file ends with it.       |

Matching is shared by all of them: identifiers count whole and split
(`deleteProject` also finds `delete_project`), filler words never match, and a
chunk scores by BM25, then by how many of the request's words it holds, then
recency. A file whose best chunk holds less than half the words the best file
holds is left out - one shared word is not the same subject. Enhance uses the
same focused digest and line excerpts (without the tool hints: it has no tools
to call).

The same server is registered once per IDE and CLI (Settings → Capture → _Share context with every agent_, `settings.ideIndex`, on by default): Cursor and `cursor-agent`
(`~/.cursor/mcp.json`), Claude Code (`claude mcp add-json --scope user`; with
no `claude` command - Claude Code that came with the Claude app - our entry in
`~/.claude.json`'s `mcpServers`, written whole through a temp file), Codex
(only our `[mcp_servers.openprompt]` table in `~/.codex/config.toml`), VS Code
(`Code/User/mcp.json`), Antigravity and the `agy` CLI
(`~/.gemini/antigravity/mcp_config.json`, `~/.gemini/config/mcp_config.json`),
and the Copilot CLI (`~/.copilot/mcp-config.json`, or under `COPILOT_HOME`, as a
`"type": "local"` server with `"tools": ["*"]`; the cross-folder rule goes in a
fenced block of its `copilot-instructions.md`). Settings lists every one of
them, installed or not, so it is plain which agents share the project and
which could.
VS Code also gets `Code/User/prompts/openprompt.instructions.md` (`applyTo:
'**'`, so it rides along with every chat): VS Code shows a model MCP tools by
name only, in a "load before use" list, drops the server's instructions, and
Copilot tells the model its notes live in `/memories/` - without the file, "get
my name from my notes" never reached `project_context`. Codex and Antigravity
don't show a server's instructions either, so they get the same guidance as a
fenced `<!-- openprompt:start -->` block in their global rules - Codex's
`~/.codex/AGENTS.md`, and `~/.gemini/config/GEMINI.md` for the Antigravity IDE
and `agy` (checked: `agy` reads that file). It also says OpenPrompt notes are
not files on disk: without it, Antigravity searched the whole disk for "notes"
and read unrelated files. Claude Code and Cursor need none of this. Each of
these goes in and comes out with the server entry, and a user's own rules in
those files are left as written. JSON files are backed up before each change.

On Windows the IDEs run a copy of the app, `~/.openprompt/bin/openprompt-mcp.exe`,
not the app itself: an IDE keeps its server running while it is open and Windows
won't replace a running .exe, so pointing them at the app blocked `tauri dev`
from rebuilding it (and would block an update). Startup refreshes the copy -
renaming a running one aside, which Windows allows - re-registers any installed
IDE that lacks the entry, and repoints entries left by another copy of the app.
The server works out the project from the tool's `folder` argument, the
client's MCP roots, then its working directory. A folder inside a project
folder is that project, and so is a parent of a project's folders when only
that project sits below it (VS Code's agent passes the parent of a
multi-folder workspace). Anywhere that isn't a monitored project with context
on, it says so and returns nothing. Nothing is written into the repo.

**Telling the model where it stands.** A tool is only used when the model
thinks it needs it, and a generic "an index exists" did not make a frontend
session look before writing a `fetch` - asked for a page that queries "the
local server", Claude made up `/api/users` with the backend one project folder
away. So the server's `instructions` and the `project_context` /
`search_project` descriptions lead with the workspace's place in its project
(`context::workspace_scope`): _"This workspace (Frontend) is one folder of the
OpenPrompt project "Project-API". Its other folders are not in this workspace:
Backend: … (3 indexed files, JavaScript, Express). … Before writing code that
talks to another part of the project, call `search_project` for it instead of
guessing."_ Instructions are read once per session, so the server also polls
the store every 4 s and, when the project or its folders change - typically
the project created after the IDE session started - sends
`notifications/tools/list_changed` (it advertises `tools.listChanged`); the
client re-reads the descriptions. A session started before the server was
registered at all still needs a restart: clients read their MCP config when a
chat starts.

The clients do not see the same things, so each gets it a different way:

| Client                  | Server process                                 | Reads server instructions?                                    | Knows the workspace from                        |
| ----------------------- | ---------------------------------------------- | ------------------------------------------------------------- | ----------------------------------------------- |
| Claude Code             | one per chat, started in the workspace         | yes                                                           | its start directory                             |
| Codex                   | one per session, started in the workspace      | no - `~/.codex/AGENTS.md` block, tool descriptions            | its start directory                             |
| Cursor                  | **one for every window**, started outside them | yes, snapshotted per workspace (`~/.cursor/projects/*/mcps`)  | only the tool's `folder`                        |
| VS Code (Copilot)       | one per window                                 | no - `openprompt.instructions.md`; tools by name until loaded | its MCP roots; Copilot passes the parent folder |
| Antigravity IDE / `agy` | per window, started outside the workspace      | no - `GEMINI.md` block, tool descriptions                     | only the tool's `folder`                        |

So: a session whose workspace is known is told its own place (above). One
whose workspace is unknown - Cursor's shared server, Antigravity - is told
every project that spans several folders (`context::projects_scope`, at most
10), each folder with what it holds, and the model finds its own path in the
list; that list changes with the projects, and the same `tools/list_changed`
announces it. Home, the folders above it and drive roots never resolve to a
project: Cursor's server starts in one, and the "parent of one project's
folders" rule would have sent every window to the project below it. `folder`
is required on every tool, and a call without one is told to pass the
workspace rather than answered about the server's own start directory. The
static rules for the clients that never see instructions (the Codex and
Antigravity blocks, the VS Code instructions file) carry the same rule: call
`project_context` at the start of a task, and when it touches code outside the
workspace - an API it calls, routes, models, shared types - find it with
`search_project`; never invent endpoints.

The same rules hold on macOS and Windows (`paths::path_key`, `paths::spellings`,
`paths::home_keys`): folder matching ignores case on both - their default
volumes do, and macOS can hand a process its working directory in the case a
shell typed - and a workspace is also tried as the filesystem resolves it, so a
symlinked folder (`/var` is `/private/var` on macOS; a `~/Projects` link to
another disk) or a junction or `subst` drive on Windows reaches the project
stored under its real path. "Home" is `HOME` and, on Windows, `USERPROFILE` as
well. One thing is macOS's alone: opened straight from Downloads (App
Translocation) or from its disk image, the app runs from a path that vanishes
when it quits, so it does not register itself in any IDE then - Settings and
the project page say to move it to Applications (`install::exe_problem`).
Windows always registers its copy in `~/.openprompt/bin`, which stays put.

Each client's last connection and tool call is written by the server to
`~/.openprompt/mcp-clients/<ide>.json` (its `clientInfo.name` maps to the IDE:
`claude-code`, `cursor-vscode`, `codex-mcp-client`, `Visual Studio Code`…), and
Settings shows it under each IDE - _Last used 3m ago in Project-API_, _Not
connected yet_, or _Last call found no project_ - because "added" is not
"reached".

Sharing can be off (Settings → Capture → _Share context with every agent_), and an
installed IDE can lack the entry. The project's settings page then says so
above every section, with **Turn on** / **Add** (`IdeIndexNotice`), and
creating a project while sharing is off raises the same warning as a toast -
before, a project looked set up while its agents could not see past their own
folder, and nothing said why.

It is the same on macOS and Linux, where the IDEs run the app's own binary
(nothing locks a running one there). An AppImage registers `$APPIMAGE` - the
file itself - not `current_exe`, which is the image's temporary mount
(`paths::stable_exe`; the Claude Code hooks use it too).

## Project skills (`skills.rs`)

A skill is instructions the user writes once per project on the workspace's
Skills tab (beside Captures and Batches): a `name` agents call it by (lower case, hyphens: `Release Process` is
saved as `release-process`), a `description` of the tasks it is for, the
`instructions` (Markdown, ≤ 20 000 chars), whether it applies to **every task**
or only **when the task matches**, and an on/off switch. At most 30 per
project. They live on the project in `store.json` (`skills`) - `get_store`
leaves them out, the page reads them with `get_skills` - and never in the repo
or on Pithub.

They reach agents through the same server, so every tool gets one definition:

| Where                                  | What the agent gets                                                                                                                                                             |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `project_context` (any `focus`)        | Opens with `## Project skills`: every-task skills whole (≤ 8 000 chars of them; longer ones are named, to read with `project_skill`), then the others as `- name: description`. |
| Server `instructions`                  | The same block, after the scope - for Claude Code and Cursor, which show instructions.                                                                                          |
| `project_skill` description            | One line per skill (`- code-style (always): …`), refreshed through `tools/list_changed`.                                                                                        |
| `project_skill { name }`               | One skill whole; any spelling `slug` makes the same (`Release` finds `release`). No `name` lists them; an unknown name is an error that lists the real ones.                    |
| `prompts/list`, `prompts/get { name }` | Each skill as an MCP prompt with an optional `task` argument - a slash command in Claude Code (`/mcp__openprompt__<name>`). Only where the workspace is known.                  |

A switched-off skill appears in none of these. The Codex, Antigravity, VS Code
and Copilot CLI rules files (above) carry the rule for the clients that never
show instructions: `project_context` opens with the project's skills; follow
the every-task ones, and read another with `project_skill` before a task it
covers. The 4 s poll includes each skill's id and `updatedAt` in its key, so a
skill added, edited, switched or deleted sends `notifications/tools/list_changed`
and `notifications/prompts/list_changed` (the server advertises both) and the
next call returns the new text without a restart. Skills follow the project's
gate: a paused project or one with context off gives agents no skills either.

## Plans and limits (`limits.rs`)

Every number comes from the user's own sign-in, read the same way each tool's
own usage screen reads it. Nothing is sent anywhere except the provider that
issued the credential. The notch draws these windows as rings
(`limits::provider_windows`).

The Claude app's own sign-in gets a second Claude ring only when it is another
account. When its `lastKnownAccountUuid` (in the app's `config.json`) is an
account Claude Code is signed in to (`oauthAccount.accountUuid` in
`~/.claude.json`, or a `~/.claude-<name>` profile's), the two read the same
numbers, so the notch and its settings show one Claude ring
(`notch::usage::roster`).

| Tool           | Live limit windows                                                                                                                                                                                                                                                  |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Codex          | The provider's own `rate_limits` snapshot in `~/.codex/sessions/**` — 5-hour and weekly windows (cached 60 s).                                                                                                                                                      |
| Claude         | Anthropic's usage endpoint (the one behind Claude Code's `/usage` screen), authenticated with the OAuth token from `~/.claude/.credentials.json` or the macOS keychain: current session (5-hour) and weekly, plus per-model weekly buckets on plans that have them. |
| Cursor         | The dashboard's `usage-summary` endpoint, authenticated with the session token the IDE keeps in its local `state.vscdb`: monthly included-usage %, the named-model sub-pool %, billing-cycle reset.                                                                 |
| Antigravity    | The Antigravity language server's quota summary on 127.0.0.1 (port and CSRF token from its process args): 5-hour and weekly buckets per model pool (Gemini, Claude/GPT). Requires the IDE to be running.                                                            |
| GitHub Copilot | The Copilot CLI's cached user record (`copilot-user-cache.json`) `quota_snapshots`: chat, completions and premium requests, with the monthly reset date. A pool the plan does not have is left out.                                                                 |

Live snapshots are cached 5 minutes (Anthropic's endpoint rate-limits harder
polling); a miss is remembered for a minute. Sub-pool windows (Claude's
per-model buckets, Cursor's named-model pool, Antigravity's third-party pool)
are _soft_: the notch draws them beside the tool's main limit. Refresh drops
the caches and asks the providers again.

**Settings → Notch** (`notch-settings-card.tsx`): _Show the notch_ (with _Show
now_ while it is snoozed), size (Small / Medium / Large), screen edge (Left /
Right; may not apply on Wayland), which tools get a ring (at least one stays
on; none ticked means all), **Reset position** (back to the middle of the edge)
and **Refresh usage now**. A ring's working state needs IDE monitoring in
Permissions.
