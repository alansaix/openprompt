# Git operations - technology stack and how the code works

The sidebar's **Repos** tab: the repository list, the branch toolbar, the
Changes and History tabs, commit-message generation, and the GitHub connection.
Git works in any repository on the list, whether or not a project monitors it. Prompt capture,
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
| Commit messages | A model on Pithub (`generateCommitMessage`) → prompt-history heuristic                                                        | Two-level fallback                                  |
| Frontend        | React 19, shadcn/ui (base-ui), custom SVG commit graph (`src/lib/commit-graph.ts`)                                            | Toolbar, panes, history rail                        |
| Diff rendering  | Hand-rolled unified diff (`diff-sheet.tsx`): common prefix/suffix trim + LCS (capped at `m*n ≤ 250 000`), collapsible context | No external diff library                            |

## 0. The repository list (`commands/projects.rs`, `store.rs`)

A repository is added first, on its own: the welcome screen and the Repos
tab's **Add repository** open the Create dialog in its `repo` mode (new
repository, existing folder, or clone), which ends in `add_repo`. Nothing in a
repository is monitored until a project takes it.

| Command       | What it does                                                                                           |
| ------------- | ------------------------------------------------------------------------------------------------------ |
| `add_repo`    | Puts a folder on the list (`store.json` → `repos`). The folder is canonicalised like a project folder. |
| `remove_repo` | Takes it off the list. The folder on disk is not touched. Refused while a project monitors it.         |
| `get_store`   | Returns `repos`: the stored list, then any project folder not on it (`store::repo_list`).              |

A project's folders are always on the list, so projects made before the list
existed need no migration. A folder that leaves a project, or whose project is
deleted, stays on the list (`store::keep_repos`): leaving a project only ends
the monitoring. One project monitors a repository (`folder_owner`), so a
repository's row shows that project or "No project", and its menu offers
**Open project**, or **Monitor in a project** with the projects to pick from,
**New project…** and **Remove from list…**, which asks first: the folder stays on disk.

A new project is made from repositories: the Create dialog asks for a name
and lists the repositories no project monitors yet, and the ticked ones become
its folders. It has no routes of its own. **Add repository** in it opens the
`repo` step, and comes back with what that step added, ticked.

## 1. Reading repository state (`src-tauri/src/git.rs`)

Everything goes through one runner (`git_output`), which also injects
authentication: when a GitHub token exists, each call gets one ephemeral
config via `GIT_CONFIG_KEY_0=http.https://github.com/.extraheader` /
`GIT_CONFIG_VALUE_0=AUTHORIZATION: basic base64(x-access-token:<token>)`.
That is the whole auth story - no credential helper, no URL rewriting, scoped
to `github.com` over HTTPS.

| Command                | Implementation                                                                                                      | Returns                                                                                                          |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| `git_info`             | `status --porcelain=v1 -b -z` + repo root, prefix, origin URL, stash count                                          | `GitInfo`: branch, upstream, ahead/behind, per-file `x`/`y` status letters, staged/untracked/conflicted flags    |
| `git_log`              | one `git log --numstat --topo-order -n 50` with `%x1e`/`%x1f` record separators                                     | `GitCommit[]`: hash, author, timestamp (ms), refs, **full parent hashes**, subject, body, per-file added/removed |
| `git_branches`         | `branch` / `branch -r` with a custom format + default-branch detection                                              | `{ current, default, local[], remote[] }`                                                                        |
| `git_file_diff`        | `show HEAD:<path>` vs the file on disk                                                                              | text `{before, after}`, image `{beforeB64, afterB64, mime}`, or size-only for other binaries                     |
| `git_commit_file_diff` | `show <commit>^:<path>` vs `show <commit>:<path>`                                                                   | same shape                                                                                                       |
| `git_project`          | `git_info` across all project folders (the window no longer calls it: the Repos tab asks `git_info` per repository) | aggregate totals                                                                                                 |

Errors go through `friendly_error`: auth failures become "Connect GitHub in
Settings…" (no token) or "GitHub sign-in failed - reconnect in Settings."
(token present); everything else prefers git's own last `fatal:`/`remote:`
line over credential-helper stack traces.

## 2. Write operations (`git_action`)

One command, twenty-two actions, each with safety rails:

| Action                | Git ops                                                                                                                                                   | Rails                                                                                                                           |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `branch`              | `check-ref-format --branch` → `checkout -b <name> [from]`                                                                                                 | name validated first                                                                                                            |
| `checkout`            | `checkout <name>`                                                                                                                                         |                                                                                                                                 |
| `commit`              | `add -A` (everything, or the selected paths as `:/`-magic repo-root pathspecs) → `diff --cached --quiet` guard → `commit -m`, for the selected paths only | empty message and empty index rejected; a file staged outside the app and not selected stays staged; a merge is committed whole |
| `fetch`               | `fetch --all --prune`                                                                                                                                     |                                                                                                                                 |
| `pull`                | `pull`                                                                                                                                                    |                                                                                                                                 |
| `push`                | `push`, or `push -u origin <branch>` when unpublished                                                                                                     | detached HEAD rejected                                                                                                          |
| `merge`               | `merge --no-edit <name>`                                                                                                                                  | leftover `MERGE_HEAD` → clear conflict message; conflicts land in the Changes tab                                               |
| `stash` / `stash-pop` | `stash push --include-untracked` / `stash pop`                                                                                                            |                                                                                                                                 |
| `rename-branch`       | `check-ref-format` + `branch -m`                                                                                                                          |                                                                                                                                 |
| `delete-branch`       | checkout default first if deleting current → `branch -D`                                                                                                  |                                                                                                                                 |
| `discard`             | `restore --staged --worktree <paths>` + `clean -fd`                                                                                                       | **requires** explicit paths - never an implicit "all"; `safe_rel` rejects absolute paths and `..`                               |
| `stage` / `unstage`   | `add -A -- <paths>` / `restore --staged -- <paths>`                                                                                                       | **requires** explicit paths                                                                                                     |
| `ignore`              | adds each pattern (a path, a folder or `*.ext`) to the root `.gitignore` → `rm -r -q --cached --ignore-unmatch`                                           | paths anchored to the repo root, a pattern already there is skipped; files stay on disk                                         |
| `rebase`              | `rebase <name>`                                                                                                                                           | conflicts → `rebase --abort`, with a message to merge instead                                                                   |
| `revert`              | `revert --no-edit <commit>`                                                                                                                               | conflicts → `revert --abort`                                                                                                    |
| `cherry-pick`         | `checkout <from>` when another branch is named → `cherry-pick <commit>`                                                                                   | conflicts → `cherry-pick --abort`                                                                                               |
| `reset`               | `reset --soft`, `--mixed` (the default) or `--hard <commit>`                                                                                              | any other mode rejected                                                                                                         |
| `checkout-commit`     | `checkout --detach <commit>`                                                                                                                              |                                                                                                                                 |
| `tag`                 | `check-ref-format --allow-onelevel` → `tag <name> [commit]`, or `tag -a … -m` when a message is given                                                     | name validated first                                                                                                            |
| `amend`               | `add -A -- <paths>` when paths are given → `commit --amend -m`                                                                                            | empty message rejected; refused when there is no commit yet                                                                     |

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
new file. Then two routes, in order:

1. **Pithub** - the `generateCommitMessage` query on Pithub's data API
   (`hosted.rs`), asked with the Pithub sign-in: a model on the hosted service
   writes it from the diff, led by the project's instructions as diff comments
   (`diff_with_conventions`) so commit-message rules in them are honoured.
   The service may refuse with a message saying when to try again. There is no
   local model and no CLI route, so this is the only one that reads the diff.
   Not connected to Pithub, or refused by it, it falls through to 2.
2. **Prompt history** - `suggest_from_prompts` joins the `prompts` and
   `changes` tables for the selected paths: the newest matching prompt becomes
   the summary (≤ 72 chars), others become bullets; with no matching prompts
   it degrades to `Update <path>` / `Update N files`. Nothing leaves the
   machine on this route.

The response says which source answered (`source: "api" | "prompts"`) and
carries Pithub's error when it fell back - the UI shows that reason
honestly instead of pretending the fallback was the plan.

## 5. Frontend

- **Toolbar** (`project-workspace.tsx`) - shown on the Repos tab. The
  repository is picked in the sidebar; the resizable segments are the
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
