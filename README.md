# OpenPrompt

Desktop app (Tauri + React) that captures prompts from your AI IDEs into local projects, tracks file changes, and keeps per-project context you can reuse across chats and tools.

## How it works

1. **Create a project** from the sidebar — name it and link at least one folder.
2. **Pick the active project** from the menu-bar item (visible even when an IDE is fullscreen or this window is closed).
3. **Work in your IDE as usual.** Prompts are filed under the project whose folder contains that workspace — not blindly into whichever project is active.
4. Open a project's ⋯ menu → **Settings** for instructions, indexing, Enhance, and the shareable context file.

Nothing leaves your machine for capture/storage. Projects and settings live in `~/.aipub-agent/store.json`; prompts are in SQLite at `~/.aipub-agent/prompts.db`.

```jsonc
{
  "projects": [
    {
      "id": "…",
      "name": "My Project",
      "folders": ["/path/to/repo"],
      "createdAt": 0,
      "contextOn": true,
      "instructions": "",
    },
  ],
  "activeProjectId": "…",
  "settings": { "autostart": false, "background": true },
}
```

## Projects are folders

A project is a name plus **the folders it owns** — at least one when you create it, editable later under Settings → Project folders.

- A prompt typed in an IDE is filed under the project whose folder contains that IDE's workspace.
- A prompt from a folder **no project owns is not saved** — even while some other project is active.
- File changes follow the same rule.
- Nested projects work: the longest matching folder wins (e.g. `/code/site/backend` inside `/code/site`).

The active project still drives the menu-bar item and which context Enhance uses; it no longer decides where captured prompts land.

Sources that don't report a workspace park the prompt until the first file edit reveals the folder. Anything still unplaced after 30 minutes is discarded.

## Project settings

Each project has its own settings page (⋯ → **Settings**):

- **Project folders** — which workspaces belong to this project.
- **Instructions** — standing rules (stack, conventions, what never to touch).
- **Project index** — **Sync** builds from saved prompts and their change files first. **Add** attaches extra files or folders. **Delete index** clears paths and materialized files.
- **Send with Enhance** — when on, instructions, the index, and prompts go with every Enhance and can be shared to other IDEs. Off pauses that without deleting anything.

### Project context file

Context outlives individual chats. Delete a chat, start a new one, switch IDE — pick up where you left off:

- **Write to project** — creates `OpenPrompt.context.mdc` in the project folder. **Remove from project** deletes it. **Sync** refreshes that file when it already exists.
- **Over MCP** — an IDE connected via Settings → Capture engines → MCP server calls `get_project_context` for the live version, file contents included.

### How indexing picks files

Same idea as [context-generator](https://github.com/patrickdappollonio/context-generator): drop noise early. Hidden entries, dependency/build dirs (`node_modules`, `target`, `dist`, `vendor`, …), lockfiles, minified bundles, sourcemaps, generated `.d.ts`, binaries, and files over 256 KB are skipped. **Credential-shaped files are dropped unconditionally** (`env.*`, `*.env`, `*.pem`, `*.key`, `credentials`, names containing `secret`).

Files are ranked against your draft before the Enhance budget is filled: a path match outweighs a body match; what doesn't fit is still listed by name so the agent can open it.

What gets carried is a _resume point_: instructions, then recent prompts with the files that changed because of them, then key files to read.

## Capture & Enhance

- **Claude Desktop (macOS)** — Accessibility API + listen-only Enter tap (Shift+Enter, chat switches, clears, and `/command` picks are ignored).
- **Cursor / other IDEs** — connect via MCP (`aipub-agent --mcp`) under app Settings.
- **Enhance** — tray action that rewrites the current draft using project context when **Send with Enhance** is on.

## Stack

- **Tauri 2** (Rust) — desktop shell, tray, capture, MCP, indexing.
- **React 19 + Vite + Tailwind v4 + shadcn/ui** — dashboard.
- **SQLite (FTS5)** — prompt history; JSON store for projects/settings.

## App settings

- **Run on boot** — start OpenPrompt at login.
- **Keep running in background** (default on) — closing the window keeps capture and the tray alive; quit from the menu-bar item.

## Run

```sh
npm install
npm run tauri dev     # dev
npm run tauri build   # release bundle
```

On first launch macOS may ask for **Accessibility** permission (System Settings → Privacy & Security → Accessibility) — required for Claude Desktop capture and Enhance. The dashboard shows a warning until it's granted.

## Known limits

- Claude Desktop AX capture is macOS-only (`lsappinfo` + Accessibility + listen-only CGEventTap).
- MCP capture works across platforms once the IDE is configured.
- Claude's closed Electron UI can't host an in-app button; the menu-bar item is the deliberate equivalent.
