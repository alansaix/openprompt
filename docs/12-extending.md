# Extending OpenPrompt

Where to put a change, for the five things people add most. Each one follows a
pattern already in the code, so the quickest way in is to copy the nearest
existing example and search for its name.

| You want to add                               | Start at                                  |
| --------------------------------------------- | ----------------------------------------- |
| [A tool to capture from](#1-a-capture-source) | `src-tauri/src/capture/`                  |
| [A tool for IDE agents](#2-an-mcp-tool)       | `src-tauri/src/mcp.rs`                    |
| [A backend command](#3-a-command)             | `src-tauri/src/commands/`, `src/store.ts` |
| [A pane in a project](#4-a-workspace-pane)    | `src/components/project-workspace.tsx`    |
| [A page in Settings](#5-a-settings-page)      | `src/components/settings-view.tsx`        |

Read [CONTRIBUTING.md](../CONTRIBUTING.md) first for setup, checks and how a
pull request is reviewed.

## How the app is put together

```
 AI tools write transcripts          IDE agents
 (~/.claude, ~/.cursor, …)           (Cursor, Claude Code, Codex, …)
            │                                  │ MCP over stdio
            ▼                                  ▼
   capture/  ──►  db.rs (SQLite)  ◄──  mcp.rs, context/
            │      store.rs (JSON)
            ▼
     commands/*.rs   ◄── Tauri IPC ──►   src/store.ts  ──►  React components
```

- **Rust (`src-tauri/src/`)** does all the work: reads transcripts, keeps the
  database, runs git, answers the MCP server, talks to the network.
- **React (`src/`)** only shows things. It reaches Rust through `src/store.ts`
  and nowhere else.
- **Data** is in `~/.openprompt/`: `store.json` (projects, settings),
  `prompts.db` (prompts, file changes, usage, batches, the search index),
  `openprompt.log` (what went wrong; read it first when debugging).
- **The browser demo** (`npm run demo:dev`) runs the same React code with
  `demo/main.ts` answering in place of Rust.

## 1. A capture source

A capture source is an AI tool whose prompts OpenPrompt saves. Capture reads
the session files the tool already writes to disk. It never proxies a request,
injects into the tool, or reads its network traffic, and a new source must not
either.

Before writing code, find out three things about the tool, and put them in the
pull request:

1. **Where it writes sessions**, on macOS, Windows and Linux.
2. **What a line looks like**: which lines are the person's prompt, and which
   report a file edit. Attach a short sample with anything private removed.
3. **How to tell which folder** a session belongs to. Without that, a prompt
   cannot be filed under a project, and is not saved.

A tool that keeps no local record of its sessions cannot be captured.

Pick an id: short, lowercase, no spaces (`zed`). It is stored on every prompt
and pushed, so it cannot change later. The steps below use `antigravity` as
the example to search for.

**Reading it (Rust)**

1. `capture/<id>.rs`: the parser. Four functions, as in `capture/antigravity.rs`:
   - `matches(path: &str) -> bool`: is this file one of the tool's transcripts?
   - `folder(path) -> Option<String>`: the workspace folder of the session.
   - `prompt(line: &Value) -> Option<String>`: the person's text, if this line
     is a turn of theirs.
   - `edits(line: &Value) -> Vec<Edit>`: the file operations this line reports.
     Return `Change::Touch` when the transcript says a file changed but not
     how; the file is then read from disk.
2. `capture/mod.rs`: `mod <id>;`
3. `capture/parse.rs`: add the source to `source_for`, `extract_folder`,
   `extract_edits` and `user_turn`. Order matters in `source_for`: the first
   match wins.
4. `paths.rs`, `roots_under`: the folder to watch.
5. `capture/tokens.rs`: token counts, if the transcript has them. If it has
   none, say so in the list at the top of that file.

That is enough to capture. Run the app, send a prompt in the tool from a
folder a project owns, and it appears in Captures.

**Showing it**

6. `commands/settings.rs`: add the id to `CAPTURE_TOOLS`, and a `tool_found`
   arm that says whether the tool is installed. This puts its switch in
   Settings → Capture.
7. `src/components/workspace/shared.tsx`: add the id to `CAPTURE_SOURCES`, and
   a `SOURCE_META` entry (label, logo, what it covers).
8. `public/sources/<id>.svg`: the logo. Use one you are allowed to
   redistribute, and say where it came from in the pull request.
9. `src/lib/usage.ts`, `TOOL_ORDER`, and `src/App.css`, `--tool-<id>` in both
   the light and the dark block: its place and colour in Usage.

**Optional, each on its own**

- `tools.rs` (`TOOLS`, its data folders, where its command installs) and
  `limits.rs`: the tool's plan and limits in the notch. Only if the tool
  documents a way to read them.
- `mcp/install.rs` (`IDES`) and `mcp.rs` (`client_id`): registering the MCP
  server in the tool, if it supports MCP.
- `notch/sessions.rs`: its running sessions in the notch.
- `commands/system.rs` (`EDITORS`): "Open in …" for an editor.
- `platform/`: reading its draft for Enhance. This needs the Accessibility
  permission and differs on every OS; leave it for a second pull request.

**Test it.** The parsers have tests beside them built from sample lines
(`#[cfg(test)]` at the bottom of `capture/antigravity.rs`): add yours. Then by hand, on at least one OS: a prompt is captured once, under the
right project; an edit the tool made shows as a file change with the right
lines; restarting the app does not capture it again.

## 2. An MCP tool

The MCP server (`mcp.rs`) is how agents in an IDE read a project. It is the
same binary, started by the IDE with `--openprompt-mcp`, speaking JSON-RPC on
stdin/stdout. See [4. MCP server](./4-mcp-server.md).

A tool is three edits in `mcp.rs`:

1. Add its name to `TOOLS`.
2. Add its entry to `tools()`: name, title, description, `inputSchema`. The
   description is the only thing the agent knows about it, so write it for a
   model: what it returns, and when to call it. Every tool takes `folder`, the
   agent's working directory, because one server can serve several windows.
3. Add an arm to `Server::call` that returns `(text, is_error)`.

Rules that keep it safe:

- **Read only.** No tool writes to a project, runs a command, or reaches the
  network. An agent's instructions can come from anywhere.
- **Stay inside the project.** `self.project(folder)` resolves the project the
  agent's folder belongs to; answer from that project only.
- **Answer from the index, not the disk.** The index (`context/`) holds the
  project's own files and leaves out anything that looks like a credential.
  Never open a path the agent gives you: `read_project` looks its path up in
  the index instead.
- **Return text sized for a model.** Cap the output, and say when it was cut.
- Add a test beside the others at the bottom of `mcp.rs`.

To try it without an IDE:

```sh
cargo run --manifest-path src-tauri/Cargo.toml -- --openprompt-mcp
```

then paste JSON-RPC lines: `initialize`, `tools/list`, `tools/call`.

## 3. A command

A command is a Rust function the interface can call.

1. Write it in the `commands/` file for its area. Keep it thin: check the
   arguments, call the module that does the work, return `Result<T, String>`.
   The `Err` string is shown to the person, so write it for them.

   ```rust
   /// `pit show`: one batch with its prompts, files and usage. No `batch_id` is main.
   #[tauri::command(async)]
   pub fn pit_show(project_id: String, batch_id: Option<String>) -> Result<Value, String> {
       crate::pit::show(&project_id, batch_id.as_deref())
   }
   ```

   Use `#[tauri::command(async)]` for anything that touches the disk, the
   database, git or the network, so the window never waits on it.

2. Register it in `lib.rs`, in `generate_handler!`.

3. Give it a typed wrapper in `src/store.ts`. Rust's `snake_case` arguments are
   `camelCase` here.

   ```ts
   export const pitShow = (projectId: string, batchId: string | null) =>
     invoke<Shown>('pit_show', { projectId, batchId });
   ```

4. Answer it in `demo/main.ts` (`answer`), from `demo/data.json` or with a
   fixed value. A command with no case there gets the store back, which will
   break a component that expects something else.

A command that takes a path from the interface must check it is inside a
project or repository the app knows (`commands/system.rs`, `project_path`).
The interface is not trusted with the filesystem.

## 4. A workspace pane

A project opens on Captures, with Batches, Skills and Usage beside it. A pane
is one component and one more value of the `pane` state.

1. `src/components/workspace/<name>-pane.tsx`: the component. It takes the
   project id and loads its own data through `src/store.ts`.
   `usage-pane.tsx` is the simplest to copy.
2. `src/components/project-workspace.tsx`: add the name to the `pane` state's
   type, a button beside the others, and the pane where they are rendered.
3. Reload when the data changes. `App.tsx` checks the project's revision
   (`store_revision`) every two seconds and passes a fresh store down when it
   moved. See how `usage-pane.tsx` decides when to ask again.

Shared pieces, such as the source logos, the diff view and the empty states,
are in `components/workspace/shared.tsx` and `components/ui/`. Use them before
adding a new one.

## 5. A Settings page

1. `src/components/settings-view.tsx`: add an id to `SettingsNavId`, an entry
   to `SETTINGS_NAV` (label, one line about it, an icon), and a
   `{section === '<id>' && <YourCard />}` line.
2. The card is its own file in `src/components/`, like `team-card.tsx`.
3. A setting is a key on `store.json`'s `settings`. Read it with a default, as
   the code around it does: a store written by an older version does not have
   your key. Write it through a command in `commands/settings.rs`.

Anything new that reads from, or writes into, another program needs a switch
here.

## What a change should not do

- Send anything off the machine that this page or
  [api-contract.md](./api-contract.md) does not already describe, without
  saying so in the pull request and in the privacy text (`src/lib/legal.ts`).
- Write into a repository. OpenPrompt keeps its own data in `~/.openprompt`;
  the only files it writes elsewhere are the MCP entries and hooks it
  registers in each IDE's configuration, and it removes them on uninstall.
- Call `invoke` from a component, or read `import.meta.env` outside
  `src/app-config.ts`.
- Add a dependency for something a few lines would do.
