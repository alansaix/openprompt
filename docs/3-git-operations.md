# Git operations - technology stack and how the code works

The repository half of Git Mode: the branch toolbar, the Changes and History
tabs, commit-message generation, and the GitHub connection. Prompt capture,
indexing and Enhance are documented in [`2-git-mode.md`](./2-git-mode.md).

```
project-workspace.tsx (toolbar · 5s poll)      changes-pane / history-pane / diff-sheet
        │ invoke                                        │ invoke
        ▼                                               ▼
┌─────────────────────────── Tauri commands ────────────────────────────────┐
│ git_info · git_project · git_log · git_branches · git_action              │
│ git_file_diff · git_commit_file_diff · suggest_commit                     │
│ github_status/connect/disconnect/device_authorize/device_poll/clone      │
└──────────────┬──────────────────────────────┬──────────────────────────────┘
               ▼                              ▼
      src-tauri/src/git.rs            src-tauri/src/github.rs
      (shells out to `git -C …`)      (device-flow OAuth / token,
               │                       ~/.openprompt/github.json)
               └── auth: ephemeral http.extraheader on github.com HTTPS ─────┘
```

## Technology stack

| Layer           | Technology                                                                                                                    | Used for                                            |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------- |
| Git             | The system **`git` binary** via `std::process::Command` (`git -C <folder> …`) - deliberately no libgit2/`git2` crate          | All repository reads and writes                     |
| Env hardening   | `GIT_TERMINAL_PROMPT=0`, `GIT_OPTIONAL_LOCKS=0`                                                                               | No hanging prompts, no lock contention with the IDE |
| GitHub auth     | OAuth **device flow** (`github.com/login/device/code`) or pasted PAT; `ureq` for the API calls                                | Push/fetch/clone on private repos                   |
| Token storage   | `~/.openprompt/github.json`, `0o600`, atomic tmp+rename                                                                       | Kept out of `store.json`                            |
| Commit messages | Connected agent CLI over ACP → hosted `openprompt.tech` API → prompt-history heuristic                                        | Three-level fallback                                |
| Frontend        | React 19, shadcn/ui (base-ui), custom SVG commit graph (`src/lib/commit-graph.ts`)                                            | Toolbar, panes, history rail                        |
| Diff rendering  | Hand-rolled unified diff (`diff-sheet.tsx`): common prefix/suffix trim + LCS (capped at `m*n ≤ 250 000`), collapsible context | No external diff library                            |

## 1. Reading repository state (`src-tauri/src/git.rs`)

Everything goes through one runner (`git_output`), which also injects
authentication: when a GitHub token exists, each call gets one ephemeral
config via `GIT_CONFIG_KEY_0=http.https://github.com/.extraheader` /
`GIT_CONFIG_VALUE_0=AUTHORIZATION: basic base64(x-access-token:<token>)`.
That is the whole auth story - no credential helper, no URL rewriting, scoped
to `github.com` over HTTPS.

| Command                | Implementation                                                                  | Returns                                                                                                          |
| ---------------------- | ------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| `git_info`             | `status --porcelain=v1 -b -z` + repo root, prefix, origin URL, stash count      | `GitInfo`: branch, upstream, ahead/behind, per-file `x`/`y` status letters, staged/untracked/conflicted flags    |
| `git_log`              | one `git log --numstat --topo-order -n 50` with `%x1e`/`%x1f` record separators | `GitCommit[]`: hash, author, timestamp (ms), refs, **full parent hashes**, subject, body, per-file added/removed |
| `git_branches`         | `branch` / `branch -r` with a custom format + default-branch detection          | `{ current, default, local[], remote[] }`                                                                        |
| `git_file_diff`        | `show HEAD:<path>` vs the file on disk                                          | text `{before, after}`, image `{beforeB64, afterB64, mime}`, or size-only for other binaries                     |
| `git_commit_file_diff` | `show <commit>^:<path>` vs `show <commit>:<path>`                               | same shape                                                                                                       |
| `git_project`          | `git_info` across all project folders                                           | aggregate totals                                                                                                 |

Errors go through `friendly_error`: auth failures become "Connect GitHub in
Settings…" (no token) or "GitHub sign-in failed - reconnect in Settings."
(token present); everything else prefers git's own last `fatal:`/`remote:`
line over credential-helper stack traces.

## 2. Write operations (`git_action`)

One command, eleven actions, each with safety rails:

| Action                | Git ops                                                                                                                      | Rails                                                                                             |
| --------------------- | ---------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| `branch`              | `check-ref-format --branch` → `checkout -b <name> [from]`                                                                    | name validated first                                                                              |
| `checkout`            | `checkout <name>`                                                                                                            |                                                                                                   |
| `commit`              | `add -A` (everything, or the selected paths as `:/`-magic repo-root pathspecs) → `diff --cached --quiet` guard → `commit -m` | empty message and empty index rejected                                                            |
| `fetch`               | `fetch --all --prune`                                                                                                        |                                                                                                   |
| `pull`                | `pull`                                                                                                                       |                                                                                                   |
| `push`                | `push`, or `push -u origin <branch>` when unpublished                                                                        | detached HEAD rejected                                                                            |
| `merge`               | `merge --no-edit <name>`                                                                                                     | leftover `MERGE_HEAD` → clear conflict message; conflicts land in the Changes tab                 |
| `stash` / `stash-pop` | `stash push --include-untracked` / `stash pop`                                                                               |                                                                                                   |
| `rename-branch`       | `check-ref-format` + `branch -m`                                                                                             |                                                                                                   |
| `delete-branch`       | checkout default first if deleting current → `branch -D`                                                                     |                                                                                                   |
| `discard`             | `restore --staged --worktree <paths>` + `clean -fd`                                                                          | **requires** explicit paths - never an implicit "all"; `safe_rel` rejects absolute paths and `..` |

## 3. GitHub connection (`src-tauri/src/github.rs`)

Two ways in, one storage:

- **Device flow** - `github_device_authorize` POSTs to
  `github.com/login/device/code` (scope `repo read:user`), the UI shows the
  user code and opens the verification URL; `github_device_poll` exchanges the
  device code for a token when the user approves.
- **Token paste** - `github_connect` validates the PAT against
  `GET api.github.com/user` and persists it only on success.

Either way the result lands in `~/.openprompt/github.json` (`token`, `login`,
`name`, `avatar`, `method: "oauth" | "token"`), sealed by `secrets.rs` (see
Git Mode → Storage) and written `0o600`. On every app
start a background thread runs `github::revalidate`: an HTTP 401/403 clears
the stored token (revoked while the app was closed reads as disconnected);
plain network errors leave it alone. `github_clone` clones `owner/repo` or any
URL over HTTPS using the same header auth, returning a path ready to attach as
a project folder.

## 4. Commit-message generation (`commands/repo.rs::suggest_commit`)

The Sparkles button in the commit form. The diff is built by `git::diff`:
`git diff HEAD` for tracked files (or `--cached` on an unborn branch) plus
synthetic patches for untracked files, truncated at 48 k chars total / 4 k per
new file. The project's context comes along: `context::request_context` gives
the instructions, the digest and the indexed files the diff touches, from every
folder of the project. Then `acp::oneshot` runs the providers in the order
"Prioritize OpenPrompt" decides (on Pro and Team the hosted route first, unless
it just hit a limit), continuing past one that is out of quota when "Continue
when quota runs out" is on:

1. **Agent** - when `commitAgent` is on: `acp::commit_message` sends the diff
   and the context to a connected CLI (the diff is unpublished source; it never
   leaves the machine). Reply is split into summary + description
   (`split_message` strips fences, quotes and lead-ins).
2. **Hosted API** - `POST openprompt.tech/api/desktop/commit` with the base64
   diff, led by the project's instructions as diff comments
   (`acp::diff_with_conventions`) so commit-message rules in them are honoured.
3. **Prompt history** - `suggest_from_prompts` joins the `prompts` and
   `changes` tables for the selected paths: the newest matching prompt becomes
   the summary (≤ 72 chars), others become bullets; with no matching prompts
   it degrades to `Update <path>` / `Update N files`.

The response says which source answered (`source: "agent" | "api" |
"prompts"`) and carries the agent's error when it fell back - the UI shows
that reason honestly instead of pretending the fallback was the plan.

## 5. Frontend

- **Toolbar** (`project-workspace.tsx`) - resizable segments: folder picker,
  branch dropdown (new / rename / merge / delete, local + remote checkout),
  Fetch (always), Pull (only when `behind > 0` with an upstream), Push (when
  `ahead > 0` or the branch is unpublished; blocked with a toast when the
  remote is GitHub and no token is connected), and Create Pull Request (a
  published non-default branch on a GitHub remote opens
  `github.com/<owner>/<repo>/pull/new/<branch>`).
- **Changes tab** (`workspace/changes-pane.tsx`) - Staged / Changes sections
  with per-file checkboxes (opt-out `unticked` set: everything selected by
  default), status letters, conflict markers, the commit form
  (summary + description), Generate message, stash / restore / discard.
- **History tab** (`workspace/history-pane.tsx` + `src/lib/commit-graph.ts`) -
  `layoutCommits` walks the topo-ordered log and assigns lanes; each row draws
  an SVG rail (through / incoming / outgoing lanes, hollow nodes for merges)
  next to ref chips, subject, hash, author, date. Selecting a commit opens
  `CommitDetailPane` (message body, per-file +/− counts); selecting a file
  loads `git_commit_file_diff`.
- **Diffs** (`diff-sheet.tsx`) - unified single-column GitHub style with
  old/new line numbers, LCS-matched lines, long context collapsed to 3+3 with
  an expander, side-by-side Before/After for images, size-only for other
  binaries. Plain monospace, no syntax highlighting.
- **Refresh** - `project-workspace.tsx` polls `git_info` + `git_branches` +
  `git_log` every 5 s and after every action; open diffs re-fetch when the
  working-tree change count moves.
