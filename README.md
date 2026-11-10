# OpenPrompt

Desktop app that captures prompts from your AI IDEs into local projects, tracks
the files those prompts changed, and keeps per-project context you can reuse
across chats and tools.

**Tauri 2** (Rust) + **React 19** + **SQLite**. Nothing leaves the machine for
capture or storage: projects live in `~/.openprompt/store.json`, prompts in
`~/.openprompt/prompts.db`. Hosted Enhance / commit messages go through
[openprompt.tech](https://openprompt.tech) when no local agent CLI is connected.
Signed in, the Usage tab's counts (never prompts or code) sync to your account
there too - Settings → App turns that off.

## How it works

1. **Create a project** — name it and link at least one folder.
2. **It monitors immediately.** Every project runs in parallel. Pause any of
   them from its ⋯ menu.
3. **Work in your IDE as usual.** Prompts are filed under the project whose
   folder contains that workspace. Nested projects: longest matching folder wins.
4. **Settings** (⋯ → Settings) for instructions, indexing and Enhance. The
   agents in your IDEs read the project's context through OpenPrompt's MCP
   server - nothing is written into your repos.

A prompt from a folder no project owns — or from a paused project — is not
saved. File changes follow the same rule.

## Workspace

| Mode      | What it is                                                                                                                                                    |
| --------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Captures  | Prompts captured from your IDEs and from Agent Mode, each with the file changes it made.                                                                      |
| Git       | Prompt-based diffs, repo Changes / History, Enhance. See [Git Mode](docs/2-git-mode.md).                                                                      |
| Usage     | AI tool usage across the project: tokens, code and commits per tool, model and branch. See [Git Mode](docs/2-git-mode.md#7-usage).                            |
| Workbench | The OpenPrompt chat - one task through the connected CLIs (plan, route, fail over) - and agent CLIs in terminal tabs. See [Agent Mode](docs/4-agent-mode.md). |
| Notes     | Per-project notes, in the project's settings beside its folders and instructions.                                                                             |

Capture sources: Cursor, Claude Code, Codex, Antigravity and VS Code (Copilot
Chat) (on-disk transcripts); Claude Desktop on macOS (Accessibility). Agent Mode
CLIs: Claude, Codex, Cursor, Antigravity, GitHub Copilot and the hosted OpenPrompt
agent. Enhance rewrites the
current draft using the matching project's saved context.

## Code layout

One module per concern. `store.ts` is the only typed boundary to Tauri — no
component calls `invoke` directly.

**Rust — `src-tauri/src/`**

| module                           | responsibility                                                                                            |
| -------------------------------- | --------------------------------------------------------------------------------------------------------- |
| `commands/`                      | Tauri bridge, one file per surface (`projects`, `repo`, `agent`, `context`, `settings`, `system`, `scan`) |
| `capture/` / `platform/`         | Transcript watching and per-OS Accessibility                                                              |
| `context/` / `db.rs`             | Per-project index (BM25 + recency), SQLite                                                                |
| `git.rs` / `github.rs`           | Repository state/ops and GitHub device-flow                                                               |
| `acp.rs` / `agents.rs`           | Coding-agent CLIs over ACP; Agent Mode pipeline                                                           |
| `enhance.rs` / `hosted.rs`       | Tray Enhance, then local CLI or hosted API                                                                |
| `usage.rs` / `capture/tokens.rs` | The Usage tab: tokens read from each tool's transcript, joined with changes and git                       |
| `usage_sync.rs`                  | Those numbers (counts only) to openprompt.tech, for the dashboard and a team owner                        |
| `policy.rs`                      | Team rules from openprompt.tech: each locked action refused in the command it guards                      |

**React — `src/`**

`App.tsx` is the shell. The workspace is `project-workspace.tsx` plus one file
per pane under `components/workspace/`. Settings cards (`settings-view`,
`agent-setup`, `github-card`, `profile-view`) are independent.

## Docs

Shipping a build — Apple account, keys, GitHub Actions, manual releases — is one
walkthrough: **[RELEASING.md](RELEASING.md)**. The numbered docs below explain
the parts in more depth.

|                                               | Covers                                                       |
| --------------------------------------------- | ------------------------------------------------------------ |
| [1. Setup](docs/1-setup.md)                   | Install, run, env, GitHub OAuth, permissions                 |
| [2. Git Mode](docs/2-git-mode.md)             | Capture, index, Enhance, MCP server                          |
| [3. Git operations](docs/3-git-operations.md) | Branch, commit, push, GitHub                                 |
| [4. Agent Mode](docs/4-agent-mode.md)         | Connected CLIs, pipeline, ACP                                |
| [5. Pricing](docs/5-pricing-plans.md)         | Free vs Pro, hosted-API meters, team rules                   |
| [6. macOS](docs/6-mac-distribution.md)        | Developer ID, notarize, staple                               |
| [7. Updater](docs/7-updater.md)               | In-app updates                                               |
| [8. Publish](docs/8-publish.md)               | Sync CI secrets, tag a release, local Mac and Windows builds |
| [9. Windows](docs/9-windows-distribution.md)  | Code signing, SmartScreen, NSIS installer                    |
| [10. Linux](docs/10-linux-distribution.md)    | deb / rpm / AppImage, runtime deps, Wayland                  |

```sh
npm install
npm run tauri dev
```

Full setup (env, GitHub app, Accessibility): **[docs/1-setup.md](docs/1-setup.md)**.
