# OpenPrompt

A desktop app that keeps a record of the prompts you give your AI coding
tools: what you asked, which files and lines each prompt changed, and what it
cost in tokens. It files them under your projects, and gives every agent you
use the same view of a project through one MCP server.

It works with Claude Code, Cursor, Codex, Antigravity, VS Code (Copilot Chat)
and the Copilot CLI, from the session files those tools already write. You
keep working where you work; OpenPrompt reads along.

**Tauri 2** (Rust) + **React 19** + **SQLite**. macOS, Windows and Linux.
[Apache-2.0](LICENSE).

- **Download:** <https://openprompt.tech>, or the
  [latest release](https://github.com/alansaix/openprompt-releases/releases/latest)
- **Build it yourself:** [below](#build-it)
- **Add to it:** [CONTRIBUTING.md](CONTRIBUTING.md) and
  [Extending OpenPrompt](docs/12-extending.md)

## What it does

- **Captures prompts.** Every prompt you send from a folder a project owns is
  saved under that project, with the tool it came from.
- **Tracks what each prompt changed.** Files and lines, as a diff you can read
  and revert, per prompt rather than per commit.
- **Counts usage.** Tokens per tool, model, batch and prompt, read from each
  tool's own logs.
- **Batches and commits, for prompts.** Group a project's prompts into
  batches, the way branches group code, and commit them with a message. This
  is OpenPrompt's own ("pit"); it runs no git and changes nothing in your
  repositories.
- **Skills.** Instructions you write once per project (a release process, API
  conventions, a review checklist) that every connected agent follows.
- **One project index for every agent.** An MCP server that Cursor, Claude
  Code, Codex, VS Code and Antigravity start themselves. An agent working in
  one folder can search and read the whole project, the earlier prompts, and
  the skills. It is read only.
- **Git, beside the prompts.** Changes, history, branches, commit and push for
  each of a project's repositories.
- **Enhance.** Rewrites the draft in your chat box using the project's
  context. This one needs an account (see below).

## What leaves your machine

**Nothing, unless you sign in and press something.**

Projects and settings are in `~/.openprompt/store.json`, prompts and the index
in `~/.openprompt/prompts.db`. Capture, the index, the MCP server, skills,
batches, usage and git all work with no account and no network.

Signing in to OpenPrompt web (Settings → Connections) is optional and adds:

- **Push and pull**: pressing Push in a project sends its prompts, the lines
  they changed and their usage, so you can see the project on the web and on
  your other devices.
- **Teams**: sharing a pushed project with other people.
- **Enhance and commit messages**: the draft with its context, or the diff, is
  sent to a model when you ask for one.

OpenPrompt web is a separate, hosted service; teams are its paid part. Its
code is not in this repository. Every request the app makes to it is written
down in [docs/api-contract.md](docs/api-contract.md), and `PIT_URL` points the
app at any server that speaks it.

Also worth knowing, since the app touches other tools on your machine:

- to show each tool's plan and limits, it reads the sign-in that tool already
  keeps and asks the tool's own provider
  ([4. MCP server](docs/4-mcp-server.md));
- it registers its MCP server in your tools' configuration, which Settings →
  Capture can switch off;
- it adds hooks to Claude Code's settings, so the notch can show running
  sessions.

Uninstall (Settings → App) removes what it added.

## How it works

1. **Create a project**: name it and link at least one folder. A project can
   be several folders, such as a frontend and a backend.
2. **It monitors immediately.** Every project runs in parallel. Pause any of
   them from its ⋯ menu.
3. **Work in your IDE or terminal as usual.** A prompt is filed under the
   project whose folder contains that workspace; with nested folders the
   longest match wins. A prompt from a folder no project owns, or from a
   paused project, is not saved. File changes follow the same rule.
4. **Agents read the project through the MCP server.** Nothing is written
   into your repositories.

| In a project | What it is                                                                                                 |
| ------------ | ---------------------------------------------------------------------------------------------------------- |
| Captures     | The prompts of the batch you have checked out, each with the file changes it made. Search, filter by tool. |
| Batches      | The project's batches and the commits in them: make, check out, commit, move prompts, push and pull.       |
| Skills       | The project's skills: add, edit, switch off.                                                               |
| Usage        | Tokens, code and commits per tool, model and batch. See [Git Mode](docs/2-git-mode.md#7-usage).            |
| Git          | Each repository's changes, history and branches, and Enhance. See [Git Mode](docs/2-git-mode.md).          |

Claude Desktop's Code and Cowork sessions are captured; its plain chat is
not. Settings → Capture turns each tool on or off.

## Build it

You need Node 20 or newer, a recent stable Rust, and
[Tauri's prerequisites](https://tauri.app/start/prerequisites/) for your OS.

```sh
npm install
npm run tauri dev      # the app, with hot reload
npm run demo:dev       # the interface only, in a browser, on sample data
npm run check          # types, formatting, lints and tests
```

A build of your own, without signing keys:

```sh
npm run tauri build -- --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

Full setup (permissions, GitHub sign-in, configuration):
[docs/1-setup.md](docs/1-setup.md). If you distribute a build you changed,
read [TRADEMARKS.md](TRADEMARKS.md) first.

## Code layout

One module per concern. `src/store.ts` is the only typed boundary to Tauri: no
component calls `invoke` directly.

**Rust: `src-tauri/src/`**

| Module                                     | Responsibility                                                                                |
| ------------------------------------------ | --------------------------------------------------------------------------------------------- |
| `capture/`                                 | Watching each tool's transcripts and parsing them: one file per tool, `parse.rs` chooses      |
| `track.rs`, `prompt_git.rs`                | Which files and lines a prompt changed                                                        |
| `db.rs`, `store.rs`                        | SQLite (prompts, changes, usage, batches, the index) and `store.json` (projects, settings)    |
| `context/`                                 | The per-project index (BM25 and recency) and what is handed to an agent from it               |
| `mcp.rs`, `mcp/install.rs`                 | The MCP server, and registering it in each IDE                                                |
| `skills.rs`                                | A project's skills, and how they are written out for agents                                   |
| `pit.rs`                                   | Batches and the commits in them. It runs no git                                               |
| `usage.rs`, `capture/tokens.rs`            | Usage: tokens read from each tool's transcript, joined with changes and batches               |
| `git.rs`, `github.rs`                      | Repository state and operations, GitHub device-flow sign-in                                   |
| `limits.rs`, `tools.rs`                    | Each tool's plan and limits, and which tools are on this machine                              |
| `notch/`, `tray.rs`                        | The usage pill at the edge of the screen, and the menu-bar item                               |
| `platform/`, `enhance.rs`                  | Per-OS Accessibility: reading and writing the focused draft for Enhance                       |
| `pithub.rs`, `pithub_sync.rs`, `hosted.rs` | Everything that talks to the hosted service: sign-in, push and pull, teams, the model queries |
| `secrets.rs`, `auth.rs`                    | Stored sign-ins, encrypted with a key in the OS credential store; OAuth helpers               |
| `commands/`                                | The Tauri bridge, one file per area                                                           |
| `uninstall.rs`                             | Removing local data, MCP entries, hooks, the login item and the app                           |

**React: `src/`**

`App.tsx` is the shell. A project is `components/project-workspace.tsx` plus
one file per pane under `components/workspace/`. Settings is
`components/settings-view.tsx` and one card per page. `notch/` is the pill's
own window. `demo/` runs the same interface in a browser against sample data.

Comments say why. One that starts with `ponytail:` marks a shortcut taken on
purpose, and says what the fuller version would be.

## Docs

|                                               | Covers                                                  |
| --------------------------------------------- | ------------------------------------------------------- |
| [1. Setup](docs/1-setup.md)                   | Install, run, configuration, GitHub OAuth, permissions  |
| [2. Git Mode](docs/2-git-mode.md)             | Capture, the index, Enhance, usage                      |
| [3. Git operations](docs/3-git-operations.md) | Branch, commit, push, GitHub                            |
| [4. MCP server](docs/4-mcp-server.md)         | The project index for IDE agents; plans and limits      |
| [6. macOS](docs/6-mac-distribution.md)        | Developer ID, notarize, staple                          |
| [7. Updater](docs/7-updater.md)               | In-app updates                                          |
| [8. Publish](docs/8-publish.md)               | CI secrets, tagging a release, local builds             |
| [9. Windows](docs/9-windows-distribution.md)  | Code signing, SmartScreen, the NSIS installer           |
| [10. Linux](docs/10-linux-distribution.md)    | deb / rpm / AppImage, runtime dependencies, Wayland     |
| [11. Test cases](docs/11-test-cases.md)       | What to check by hand: capture, git, batches, usage     |
| [12. Extending](docs/12-extending.md)         | Adding a capture source, an MCP tool, a command, a pane |
| [API contract](docs/api-contract.md)          | Every request the app makes to the hosted service       |

## Contributing

Pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers setup,
the checks, signing off your commits, and how a change is reviewed and
released. Be kind: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

Found a security problem? Please report it privately:
[SECURITY.md](SECURITY.md).

Maintainers: reviewing, merging and releasing are in
[MAINTAINERS.md](MAINTAINERS.md) and [RELEASING.md](RELEASING.md).

## Licence

[Apache License 2.0](LICENSE). Copyright the OpenPrompt authors; see
[NOTICE](NOTICE). Dependencies and their licences are listed in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

The name "OpenPrompt" and its logo are not covered by the licence:
[TRADEMARKS.md](TRADEMARKS.md).
