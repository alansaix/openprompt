# OpenPrompt

Desktop app (Tauri + React) that captures prompts from your AI IDEs into local projects, tracks file changes, and keeps per-project context you can reuse across chats and tools.

## How it works

1. **Create a project** from the sidebar - name it and link at least one folder.
2. **It starts monitoring immediately.** Every project runs in parallel; there is no single "active" one to pick. Pause any of them from its ⋯ menu in the sidebar.
3. **Work in your IDE as usual.** Prompts are filed under the project whose folder contains that workspace.
4. Open a project's ⋯ menu → **Settings** for instructions, indexing, Enhance, and the shareable context file.

Nothing leaves your machine for capture/storage. Projects and settings live in `~/.openprompt/store.json`; prompts are in SQLite at `~/.openprompt/prompts.db`.

```jsonc
{
  "projects": [
    {
      "id": "…",
      "name": "My Project",
      "folders": ["/path/to/repo"],
      "active": true,
      "createdAt": 0,
      "contextOn": true,
      "instructions": "",
    },
  ],
  "settings": { "autostart": false, "background": true },
}
```

## Projects are folders

A project is a name plus **the folders it owns** - at least one when you create it, editable later under Settings → Project folders.

- A prompt typed in an IDE is filed under the project whose folder contains that IDE's workspace.
- A prompt from a folder **no project owns is not saved** - nor is one from a project you've paused.
- File changes follow the same rule.
- Nested projects work: the longest matching folder wins (e.g. `/code/site/backend` inside `/code/site`).

**All projects are monitored at once.** A new project is active from creation; the sidebar shows a green dot for monitoring and a hollow one for paused, and ⋯ → **Pause monitoring** stops just that project without touching the others. Resuming re-seeds the change baseline so the paused gap isn't reported as one giant diff.

Enhance and the MCP context tool have no workspace to go on, so they use the active project you most recently sent a prompt from. MCP clients can pass `cwd` to `get_project_context` to name the project exactly.

Sources that don't report a workspace park the prompt until the first file edit reveals the folder. Anything still unplaced after 30 minutes is discarded.

## Project settings

Each project has its own settings page (⋯ → **Settings**):

- **Project folders** - which workspaces belong to this project.
- **Instructions** - standing rules (stack, conventions, what never to touch).
- **Project index** - **Sync** builds from saved prompts and their change files first. **Add** attaches extra files or folders. **Delete index** clears paths and materialized files.
- **Send with Enhance** - when on, instructions, the index, and prompts go with every Enhance and can be shared to other IDEs. Off pauses that without deleting anything.

### Project context file

Context outlives individual chats. Delete a chat, start a new one, switch IDE - pick up where you left off:

- Kept automatically at `.openprompt/OpenPrompt.context.mdc` in every folder the project owns. Creating a project, capturing a prompt, or detecting a file change marks the project stale; the background loop re-indexes it and rewrites the file within ~15s. **Write to project** forces it now, **Remove from project** deletes it.
- It sits in a dot-directory on purpose: both tree walks skip hidden entries, so rewriting the context can never look like a file change - otherwise it would re-index, rewrite, and loop forever. `.openprompt/.gitignore` ignores the folder from the inside, so a file that changes on every prompt never reaches your commits.
- **Over MCP** - an IDE connected via Settings → Capture engines → MCP server calls `get_project_context` for the live version, file contents included.

### How indexing picks files

Same idea as [context-generator](https://github.com/patrickdappollonio/context-generator): drop noise early. Hidden entries, dependency/build dirs (`node_modules`, `target`, `dist`, `vendor`, …), lockfiles, minified bundles, sourcemaps, generated `.d.ts`, binaries, and files over 256 KB are skipped. **Credential-shaped files are dropped unconditionally** (`env.*`, `*.env`, `*.pem`, `*.key`, `credentials`, names containing `secret`).

Files are ranked against your draft before the Enhance budget is filled: a path match outweighs a body match; what doesn't fit is still listed by name so the agent can open it.

What gets carried is a _resume point_: instructions, then recent prompts with the files that changed because of them, then key files to read.

## Capture & Enhance

- **Claude Desktop (macOS)** - Accessibility API + listen-only Enter tap (Shift+Enter, chat switches, clears, and `/command` picks are ignored).
- **Cursor / other IDEs** - connect via MCP (`openprompt --mcp`) under app Settings.
- **Enhance** - tray action that rewrites the current draft. It works out which workspace the IDE has open (newest prompt from that IDE, restricted to monitored projects), reads `.openprompt/OpenPrompt.context.mdc` from that folder, and sends it alongside the draft. That file is maintained automatically, so Enhance always sees current context. If it doesn't exist yet the draft is still enhanced, just without project background.

## Stack

- **Tauri 2** (Rust) - desktop shell, tray, capture, MCP, indexing.
- **React 19 + Vite + Tailwind v4 + shadcn/ui** - dashboard.
- **SQLite (FTS5)** - prompt history; JSON store for projects/settings.

## Code layout

One module per concern; the split follows what the UI asks for, not what the
backend happens to own.

**Rust - `src-tauri/src/`**

| module                   | responsibility                                                                                                                                                                                                                                       |
| ------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `commands/`              | the Tauri bridge, one file per surface: `projects`, `repo` (git + GitHub + commit messages), `agent`, `context`, `settings`, `system`, plus `scan` (the background loop - not a command). Re-exported flat, so `commands::get_store` still resolves. |
| `acp.rs`                 | coding-agent CLIs over the [Agent Client Protocol](https://agentclientprotocol.com): detect, connect, prompt. Agent list is a table, not a code path.                                                                                                |
| `hosted.rs`              | this app's hosted API (`/api/desktop/enhance`, `/api/desktop/commit`) - the fallback when no agent is connected or the local one fails.                                                                                                              |
| `enhance.rs`             | the tray Enhance state machine, and the choice between the two paths above.                                                                                                                                                                          |
| `git.rs`                 | repository state and operations for watched folders.                                                                                                                                                                                                 |
| `context/` / `db.rs`     | per-project context index (BM25 + recency), SQLite.                                                                                                                                                                                                  |
| `capture/` / `platform/` | transcript watching, and the per-OS Accessibility work.                                                                                                                                                                                              |

**React - `src/`**

`App.tsx` is the shell: routing, the prompt list, polling. Each settings card is
its own component (`settings-view`, `agent-setup`, `github-card`,
`profile-view`) so none of them has to know about the others. The workspace is
its orchestrator plus one file per pane under `components/workspace/`
(`prompts-pane`, `changes-pane`, `history-pane`, `detail-panes`, `shared`).
`store.ts` is the single typed boundary to Tauri - no component calls `invoke`
directly.

### Where model calls go

Both AI features try the local agent first and fall back to the hosted API, so
neither can leave a dead button:

```
commit message   agent CLI  →  POST /api/desktop/commit  →  prompts that touched the files
enhance          agent CLI  →  POST /api/desktop/enhance
```

Connecting an agent opts you into both. Each has its own checkbox under the
agent, so you can hand one job back to the hosted API and keep the other local.

## Configuration

Every build-time identifier lives in **`src/app-config.ts`**, each overridable
by the matching `VITE_…` variable in `.env` (see `.env.example`). Nothing else
reads `import.meta.env` directly.

**A `.env` file is not a secret store.** Vite inlines every `VITE_*` value into
the JavaScript bundle at build time, so anything you put there ships in
plaintext inside the distributed app and can be read by unzipping it. A `.env`
value and a hardcoded one are exactly as public as each other.

| value                   | ships in the app | safe?                                                          |
| ----------------------- | ---------------- | -------------------------------------------------------------- |
| `VITE_GITHUB_CLIENT_ID` | yes              | yes - public identifier; the device flow has no secret         |
| `OPENPROMPT_API_BASE`   | no               | Rust reads process env or project `.env` at startup (not Vite) |

Signing in to OpenPrompt needs no configuration at all. `src-tauri/src/auth.rs`
asks the website (`GET /api/desktop/auth-config`) which Cognito hosted-UI domain
and app client to use, then runs authorization code + PKCE against it with
`identity_provider=Google`. There is no client secret anywhere in the bundle, and
the Google credentials live only in the Amplify backend of `openprompt-web`.

This replaced a flow that talked to Google directly and shipped a client secret
inside the app. If your `.env` still has `VITE_GOOGLE_CLIENT_ID` or
`VITE_GOOGLE_CLIENT_SECRET`, delete them - nothing reads them.

Anything that bills you, signs something, or grants server-side access does not
belong in the desktop bundle at all - put it behind the hosted API
(`src-tauri/src/hosted.rs` → openprompt.tech), where the user's machine only
ever sees the response.

## App settings

- **GitHub** - sign in so fetch/push can authenticate (GitHub no longer accepts passwords for git, so an unauthenticated push fails with a permission error). **Connect with GitHub** runs the OAuth device flow: the browser opens, you approve a short code, and the token is stored in `~/.openprompt/github.json` - never in `store.json`. Needs `VITE_GITHUB_CLIENT_ID` (see `.env.example`); a personal access token with the `repo` scope works as a fallback. Git ops send the token only to `github.com`, so other remotes keep using the OS credential helper.
- **Run on boot** - start OpenPrompt at login.
- **Keep running in background** (default on) - closing the window keeps capture and the tray alive; quit from the menu-bar item.

## Run

```sh
npm install
npm run tauri dev     # dev
npm run tauri build   # release bundle
```

On first launch macOS may ask for **Accessibility** permission (System Settings → Privacy & Security → Accessibility) - required for Claude Desktop capture and Enhance. The dashboard shows a warning until it's granted.

## Shipping a build (GitHub sign-in)

Register the OAuth app **once**, as the developer. Every user then signs in with their own GitHub account through it, and their token stays on their own machine.

1. [github.com/settings/developers](https://github.com/settings/developers) → **OAuth Apps** → **New OAuth App**.
2. **Application name** is what users see on the consent screen. **Homepage URL** and **Authorization callback URL** are required fields but unused by the device flow - the homepage URL works for both.
3. Tick **Enable Device Flow**. It is off by default, and without it GitHub answers the sign-in request with `device_flow_disabled`.
4. **Register application**, then copy the **Client ID** into `GITHUB_CLIENT_ID` in `src/app-config.ts`. Don't generate a client secret; the device flow has no use for one.

That's it - `npm run tauri build` now produces a build where sign-in works for every user, with no per-machine configuration. The client ID is public by design and compiled into the bundle, the way `gh` ships its own. `.env`'s `VITE_GITHUB_CLIENT_ID` overrides it for forks or a staging app, and the build refuses to run when neither is set (`ALLOW_NO_GITHUB_OAUTH=1` overrides, shipping token-only auth) because a release missing it hands every user a broken button.

An OAuth App rather than a GitHub App on purpose: OAuth app tokens are long-lived, while GitHub App user tokens expire after 8 hours and need refresh-token handling this app doesn't implement.

Per user, at runtime: the token lives in `~/.openprompt/github.json`, `0600`, never in `store.json`, and is re-checked at startup so an account revoked from github.com shows as disconnected. Tokens are sent only to `github.com`.

**Organization repos.** If a user's repo belongs to an org with OAuth app access restrictions enabled, an org owner has to approve the app once before pushes to it work. Personal repos are unaffected, and Settings → _Use a token instead_ is the way around a locked-down org.

## Known limits

- Claude Desktop AX capture is macOS-only (`lsappinfo` + Accessibility + listen-only CGEventTap).
- MCP capture works across platforms once the IDE is configured.
- Claude's closed Electron UI can't host an in-app button; the menu-bar item is the deliberate equivalent.
