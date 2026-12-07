# OpenPrompt

Desktop app that captures prompts from your AI IDEs and CLI tools into local
projects, tracks the files those prompts changed, and keeps per-project context
you can reuse across chats and tools.

**Tauri 2** (Rust) + **React 19** + **SQLite**. Nothing leaves the machine for
capture or storage: projects live in `~/.openprompt/store.json`, prompts in
`~/.openprompt/prompts.db`. The app opens without signing in and is free on
your own. Enhance and commit messages are written by Claude on your Pithub's
backend (AWS Bedrock): the draft with its project context, or the diff, is sent
there when you ask for one, with the Pithub sign-in from Settings →
Connections. Teams and their billing live on OpenPrompt web (the `pit` repo);
Settings → Team only shows them.

## How it works

1. **Create a project** — name it and link at least one folder.
2. **It monitors immediately.** Every project runs in parallel. Pause any of
   them from its ⋯ menu.
3. **Work in your IDE or terminal as usual.** Prompts are filed under the
   project whose folder contains that workspace. Nested projects: longest
   matching folder wins. The workspace sidebar lists the tools being monitored
   for the project, with how many prompts each has sent.
4. **Settings** (⋯ → Settings) for indexing and Enhance. The
   agents in your IDEs read the project's context through OpenPrompt's MCP
   server - nothing is written into your repos.
5. **Skills** (the Skills tab, beside Captures and Batches): reusable instructions - a release
   process, API conventions, a review checklist - written once per project.
   Every agent tool connected to OpenPrompt gets the same ones through the MCP
   server and follows them in the project's folders: _every task_ skills in
   full at the start of a task, the rest by name until a task calls for one
   (`project_skill`).

A prompt from a folder no project owns — or from a paused project — is not
saved. File changes follow the same rule.

## Workspace

| Mode     | What it is                                                                                                                                                     |
| -------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Captures | Prompts captured from your IDEs and CLI tools, each with the file changes it made. Only the checked-out pit batch's; View filters by search, source, and sort. |
| Git      | Prompt-based diffs, repo Changes / History, Enhance. See [Git Mode](docs/2-git-mode.md).                                                                       |
| Skills   | The project's skills: add, edit, switch off. Every agent tool connected to OpenPrompt follows them (see step 5 above).                                         |
| Usage    | AI tool usage across the project: tokens, code and pit commits per tool, model and batch. See [Git Mode](docs/2-git-mode.md#7-usage).                          |

Capture sources: Cursor (now Grok Build), Claude Code, Codex, Antigravity, VS
Code (Copilot Chat) and the Copilot CLI (on-disk transcripts, so a tool used in a terminal is
captured like one used in an IDE), including Claude Desktop's Code and Cowork
sessions. Claude Desktop's plain chat is not captured: Accessibility reads a
chat draft only for Enhance. Settings → Capture turns each one on or off. OpenPrompt sends no prompt through
any of them. Enhance rewrites the current draft using the matching project's
saved context.

## Code layout

One module per concern. `store.ts` is the only typed boundary to Tauri — no
component calls `invoke` directly.

**Rust — `src-tauri/src/`**

| module                           | responsibility                                                                                              |
| -------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| `commands/`                      | Tauri bridge, one file per surface (`projects`, `repo`, `context`, `settings`, `system`, `scan`, `usage`)   |
| `capture/` / `platform/`         | Transcript watching and per-OS Accessibility                                                                |
| `context/` / `db.rs`             | Per-project index (BM25 + recency), SQLite                                                                  |
| `git.rs` / `github.rs`           | Repository state/ops, GitHub device-flow, and a team's repo collaborators                                   |
| `uninstall.rs`                   | Settings → App → Uninstall: local data, MCP entries, hooks, login item, the app                             |
| `mcp.rs` / `mcp/install.rs`      | The MCP server IDE agents read the project index through, and registering it in each IDE                    |
| `skills.rs`                      | A project's skills: stored on the project, checked, and written out for agents (MCP tool, prompts)          |
| `limits.rs` / `tools.rs`         | Each tool's plan and limits as its provider reports them; which tools are on this machine                   |
| `enhance.rs` / `hosted.rs`       | Enhance and commit messages, written by the model on Pithub (`enhanceWithContext`, `generateCommitMessage`) |
| `usage.rs` / `capture/tokens.rs` | The Usage tab: tokens read from each tool's transcript, joined with changes and pit batches                 |
| `pithub.rs` / `pithub_sync.rs`   | The Pithub account: sign-in, sending a project when it is pushed, and bringing a project to a new device    |
| `pit.rs`                         | A project's Batches pane: batches, the pit commits made in them, push and fetch. It runs no git.            |

**React — `src/`**

`App.tsx` is the shell. The workspace is `project-workspace.tsx` plus one file
per pane under `components/workspace/`. Settings cards (`settings-view`,
`ide-index-card`, `github-card`, `pithub-card`, `team-card`,
`notch-settings-card`, `danger-zone`) are independent.

## Docs

Shipping a build — Apple account, keys, GitHub Actions, manual releases — is one
walkthrough: **[RELEASING.md](RELEASING.md)**. The numbered docs below explain
the parts in more depth.

|                                               | Covers                                                       |
| --------------------------------------------- | ------------------------------------------------------------ |
| [1. Setup](docs/1-setup.md)                   | Install, run, env, GitHub OAuth, permissions                 |
| [2. Git Mode](docs/2-git-mode.md)             | Capture, index, Enhance, MCP server                          |
| [3. Git operations](docs/3-git-operations.md) | Branch, commit, push, GitHub                                 |
| [4. MCP server](docs/4-mcp-server.md)         | The project index for IDE agents, plans and limits           |
| [6. macOS](docs/6-mac-distribution.md)        | Developer ID, notarize, staple                               |
| [7. Updater](docs/7-updater.md)               | In-app updates                                               |
| [8. Publish](docs/8-publish.md)               | Sync CI secrets, tag a release, local Mac and Windows builds |
| [9. Windows](docs/9-windows-distribution.md)  | Code signing, SmartScreen, NSIS installer                    |
| [10. Linux](docs/10-linux-distribution.md)    | deb / rpm / AppImage, runtime deps, Wayland                  |
| [11. Test cases](docs/11-test-cases.md)       | End-to-end checks: capture, git, pit, usage, teams, billing  |

```sh
npm install
npm run tauri dev
```

Full setup (env, GitHub app, Accessibility): **[docs/1-setup.md](docs/1-setup.md)**.
