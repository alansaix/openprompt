# 11. Test cases (end to end)

The checks a release has to pass, across the desktop app (this repo), OpenPrompt
web (the `pit` repo) and the AI tools the app watches. They are written so a
person can run them by hand and an automation agent can run them later: each
case says what to do and what to look at to decide pass or fail.

What "right" means comes from the other docs: capture and pit in
[2. Git Mode](./2-git-mode.md), git in [3. Git operations](./3-git-operations.md),
agents, limits and the notch in [4. MCP server](./4-mcp-server.md), and in the
`pit` repo `docs/3-git-and-pit.md` (push, pull, teams, who may push) and
`docs/5-stripe.md` (every billing case). When a case and a doc disagree, one of
them is a bug: fix whichever is wrong in the same change.

**P0** cases are the release smoke run. The rest run before a minor release, or
when the area changed.

## 0. Test bed

### Machines and accounts

| Name      | What                                                                                                         |
| --------- | ------------------------------------------------------------------------------------------------------------ |
| Device A  | The owner's machine, macOS. Every AI tool below installed and signed in.                                     |
| Device B  | A member's machine: a second macOS user or VM. Windows and Linux VMs for the `PLAT` cases.                   |
| OWNER     | OpenPrompt web test account. Its own GitHub account, admin of the test repos.                                |
| MEMBER1-3 | Test accounts, each with its own GitHub account. MEMBER3 is the 4th person, past the plan's 3 seats.         |
| OUTSIDER  | A test account on no team.                                                                                   |
| `e2e-web` | Private GitHub repo owned by OWNER: a small frontend that calls `e2e-api`.                                   |
| `e2e-api` | Private GitHub repo owned by OWNER: a small backend with a few routes (for example `GET /api/orders/:id`).   |
| Project P | Made on Device A from `e2e-web` + `e2e-api`. Project Q: made from one other repo, for the second-team cases. |

Accounts are test accounts on the **sandbox** backend only (`npx ampx sandbox` +
`npm run dev` in the `pit` repo, site on `http://localhost:3000`). Point the app
at it in Settings → Connections.

### Stripe sandbox

Set up as `pit/docs/5-stripe.md` §3: a Stripe **sandbox**, the four lookup keys,
the webhook, the portal. Never a live key, never a real card. Stripe's published
test cards:

| Card                  | Behaviour                                  |
| --------------------- | ------------------------------------------ |
| `4242 4242 4242 4242` | Succeeds                                   |
| `4000 0027 6000 3184` | Asks for 3-D Secure on every charge        |
| `4000 0000 0000 0341` | Attaches, then every charge on it declines |
| `4000 0000 0000 9995` | Declines: insufficient funds               |

Use a Stripe **test clock** on the test customer to move past a renewal.

### AI tools and how to drive them

| #   | Surface                                  | `source`      | Tokens logged       | Driven by                                    |
| --- | ---------------------------------------- | ------------- | ------------------- | -------------------------------------------- |
| T1  | Claude Code CLI (`claude`)               | `claude`      | yes                 | Terminal; headless `claude -p` also counts   |
| T2  | Claude Code extension in VS Code/Cursor  | `claude`      | yes                 | GUI                                          |
| T3  | Claude Desktop → Code                    | `claude`      | yes                 | GUI                                          |
| T4  | Claude Desktop → Cowork                  | `claude`      | yes                 | GUI; folder from the session's chosen folder |
| T5  | Claude Desktop plain chat                | —             | —                   | GUI. **Not captured** (Enhance only)         |
| T6  | Cursor IDE chat / agent                  | `cursor`      | no                  | GUI                                          |
| T7  | Cursor agent window                      | `cursor`      | no                  | GUI                                          |
| T8  | `cursor-agent` CLI                       | `cursor`      | no                  | Terminal                                     |
| T9  | Codex CLI                                | `codex`       | yes                 | Terminal; headless `codex exec` also counts  |
| T10 | Codex IDE extension                      | `codex`       | yes                 | GUI                                          |
| T11 | Codex Desktop                            | `codex`       | yes                 | GUI                                          |
| T12 | Antigravity agent manager                | `antigravity` | no                  | GUI                                          |
| T13 | Antigravity IDE                          | `antigravity` | no                  | GUI                                          |
| T14 | `agy` CLI                                | `antigravity` | no                  | Terminal                                     |
| T15 | VS Code Copilot Chat                     | `vscode`      | yes                 | GUI                                          |
| T16 | VS Code agent host (Copilot SDK session) | `vscode`      | yes                 | GUI                                          |
| T17 | Copilot CLI                              | `copilot`     | yes, at session end | Terminal                                     |

The standard prompt, so every tool makes a change that can be checked exactly
(`<T>` is the surface's number, `<ts>` a timestamp):

> Create the file `e2e/<T>-<ts>.txt` containing exactly one line, `hello <T>`, and change nothing else.

### What to look at

The app's database is SQLite in WAL mode: read it with
`sqlite3 -readonly ~/.openprompt/prompts.db` while the app runs.

| What                      | Where                                                                                                                                                                 |
| ------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Captured prompts          | `SELECT id, source, project_id, folder, branch, commit_sha, batch_id, pit_commit, substr(text,1,60), dedupe_id FROM prompts ORDER BY id DESC LIMIT 5`                 |
| A prompt's file changes   | `SELECT folder, path, before IS NULL AS created, after IS NULL AS deleted, added, removed, reverted FROM changes WHERE prompt_id = ?`                                 |
| A prompt's tokens         | `SELECT model, input, output, cache_read, cache_write, requests FROM prompt_usage WHERE prompt_id = ?`                                                                |
| Batches and pit commits   | `batches`, `pit_commits` tables                                                                                                                                       |
| Projects, repos, settings | `~/.openprompt/store.json`                                                                                                                                            |
| What was pushed           | `~/.openprompt/pithub-sync.json`; the site's pages; `SyncPart` rows in the sandbox data API                                                                           |
| MCP registration          | `~/.cursor/mcp.json`, `claude mcp list`, `~/.codex/config.toml`, VS Code `User/mcp.json`, `~/.gemini/antigravity/mcp_config.json`, `~/.gemini/config/mcp_config.json` |
| MCP last use per IDE      | `~/.openprompt/mcp-clients/<ide>.json`, and Settings → Capture under each IDE                                                                                         |
| Git                       | `git -C <repo> status --porcelain`, `git log`, `git diff`; GitHub with `gh`                                                                                           |
| Repo collaborators        | `gh api repos/<owner>/e2e-web/collaborators`, `gh api user/repository_invitations`                                                                                    |
| Stripe                    | Sandbox dashboard or `stripe` CLI: the customer's subscription, its two items' quantities and prices, `metadata`, invoices, credit balance                            |
| Webhook                   | Stripe → Webhooks → Event deliveries; the `stripeWebhook` CloudWatch log line `<event>: sub_… is <status> for N team(s)`                                              |

## 1. Install, first launch, permissions (`INS`)

| ID     | Case                     | Steps                                                             | Expected                                                                                                    |
| ------ | ------------------------ | ----------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| INS-01 | P0 First launch          | Fresh machine (no `~/.openprompt`), open the app                  | Opens without signing in. Welcome screen offers adding a repository.                                        |
| INS-02 | Accessibility (macOS)    | Deny, then grant Accessibility                                    | Red banner while denied; gone within seconds of granting. Capture still works without it; Enhance does not. |
| INS-03 | Monitor permission       | Leave "Monitor my AI tools" ungranted, prompt in T1               | Nothing captured. Grant it, prompt again: only the new prompt is captured.                                  |
| INS-04 | Old history not imported | Have older transcripts on disk before first launch                | No prompt from before the first launch appears (offsets seeded to end of file).                             |
| INS-05 | Run from Downloads / DMG | Launch the app from the DMG or Downloads (App Translocation)      | Settings and the project page say to move it to Applications; no IDE gets a path that vanishes.             |
| INS-06 | Update                   | Install the previous release, then update in-app (Settings → App) | Update applies, projects, prompts and sign-ins survive.                                                     |

## 2. Repos and projects (`REP`)

| ID     | Case                 | Steps                                                          | Expected                                                                                                    |
| ------ | -------------------- | -------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| REP-01 | P0 Add existing repo | Repos → Add repository → existing folder `e2e-web`             | On the list with "No project". Nothing captured from it yet.                                                |
| REP-02 | Clone repo           | Add repository → Clone → `e2e-api` (GitHub connected)          | Cloned into the chosen folder, on the list.                                                                 |
| REP-03 | New repo             | Add repository → New repository                                | Folder created with `git init`, on the list.                                                                |
| REP-04 | P0 Make a project    | Projects → new project P, tick both repos                      | P monitors both; both rows show P. Monitoring starts at once.                                               |
| REP-05 | One project per repo | Make project Q and look for `e2e-web` in its list              | Not offered: P already monitors it.                                                                         |
| REP-06 | Remove repo          | Remove `e2e-web` from the list while P monitors it; then after | Refused while monitored. After it leaves P: removed from the list, folder on disk untouched.                |
| REP-07 | Nested projects      | Project N on a subfolder of a P repo; prompt in that subfolder | Filed under N (longest folder wins).                                                                        |
| REP-08 | Pause / resume       | Pause P from its ⋯ menu, prompt in T1, resume, prompt again    | Paused prompt not saved, its edits not tracked. After resume only the new prompt is saved.                  |
| REP-09 | Rename project       | Rename P                                                       | New name everywhere; same `uid` in `store.json`; next push renames it on the web, not a second project.     |
| REP-10 | Delete project       | Delete Q                                                       | Its prompts, changes, usage, index and notes gone from `prompts.db`; repo stays on the list; web untouched. |
| REP-11 | Delete last project  | Delete every project                                           | Every table empty, file vacuumed; credentials, device id and offsets kept.                                  |

## 3. Capture (`CAP`)

### Every surface

Run the standard prompt in each surface T1-T17 inside `e2e-web`, then check:

| ID      | Check                                                                                                                                                                                                   |
| ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| CAP-T.a | P0 for T1, T3, T6, T9, T15, T17. One new row in `prompts` with the surface's `source`, `project_id` = P, `folder` = `e2e-web`, within 30 s of the turn ending (Cursor writes its turn once it is over). |
| CAP-T.b | Its text is the prompt as typed: no injected `<environment_context>`, `<user_query>` or harness tags.                                                                                                   |
| CAP-T.c | `branch` and `commit_sha` match `git -C e2e-web rev-parse --abbrev-ref HEAD` / `--short HEAD` at capture time; the prompt pane shows them as badges.                                                    |
| CAP-T.d | It shows in Captures for the checked-out batch, and the sidebar's Monitoring list counts it for that tool.                                                                                              |
| CAP-T.e | Exactly one change row: `e2e/<T>-<ts>.txt`, created, `added` = 1, `removed` = 0 (see `CHG`).                                                                                                            |
| CAP-T.f | Tokens (`USE`) for the surfaces the table above says log them, and for Cursor from its usage list (USE-12); none for Antigravity.                                                                       |
| T5      | Claude Desktop plain chat: **no** row. It is not a capture source.                                                                                                                                      |

### Rules

| ID     | Case                      | Steps                                                                                    | Expected                                                                                |
| ------ | ------------------------- | ---------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| CAP-01 | P0 Folder in no project   | Prompt in T1 in a folder no project owns                                                 | Not saved; its edits not tracked.                                                       |
| CAP-02 | Tool switched off         | Turn Codex off (Captures bar → Monitoring, or Settings → Capture), prompt in T9, turn on | Nothing while off and nothing late after: the next prompt typed is the first one saved. |
| CAP-03 | Disk engine off           | Settings → Capture → Session files off, prompt, on again                                 | As CAP-02, for every tool.                                                              |
| CAP-04 | Rescan                    | After CAP-02, press Rescan                                                               | The gap's prompts are filled in, each once.                                             |
| CAP-05 | No duplicates             | Quit and reopen the app; Rescan twice                                                    | No prompt appears twice (`dedupe_id` unique).                                           |
| CAP-06 | Filtered turns            | In T1 run a slash command, start a subagent, interrupt a turn                            | None of them is captured as a prompt.                                                   |
| CAP-07 | Copilot other clients     | Let a git client ask Copilot for a commit message                                        | Not captured.                                                                           |
| CAP-08 | Folderless prompt adopted | Antigravity prompt whose transcript has no folder yet, then an edit in `e2e-web`         | Filed under P once the folder shows, within 10 minutes; unclaimed ones purged after 30. |
| CAP-09 | Multi-root VS Code        | Open a workspace with both P repos, prompt in T15                                        | Filed under P.                                                                          |
| CAP-10 | Two tools at once         | T1 and T9 working in parallel in the same repo                                           | Each prompt gets only its own tool's files.                                             |

## 4. File changes and revert (`CHG`)

| ID     | Case                         | Steps                                                                   | Expected                                                                         |
| ------ | ---------------------------- | ----------------------------------------------------------------------- | -------------------------------------------------------------------------------- |
| CHG-01 | P0 Diff matches git          | Ask T1 to edit 3 lines of an existing file                              | The prompt's diff equals `git diff` for that file: same lines added and removed. |
| CHG-02 | Create / delete / rename     | Ask a tool to create one file, delete one, rename one                   | Created (no before), deleted (no after); a rename shows as delete + create.      |
| CHG-03 | Hand edit is no prompt's     | After a turn ends, edit a file by hand, wait 20 s                       | Not added to any prompt.                                                         |
| CHG-04 | Edit before the next         | Leave an edit pending, send the next prompt                             | Pending edits from the earlier turn stay with the earlier prompt.                |
| CHG-05 | Two repos, one prompt        | Ask T1 to change one file in each P repo                                | One prompt, changes in both folders; its tokens counted once (`USE-07`).         |
| CHG-06 | Revert all files             | Prompt pane → Revert all files                                          | Each file back to its before; prompt shows reverted counts.                      |
| CHG-07 | Revert skips edited file     | Edit one of the prompt's files by hand, then Revert all files           | That file is skipped and named; the others revert.                               |
| CHG-08 | Discard one file             | Diff sheet → Discard on one file                                        | Only that file reverts.                                                          |
| CHG-09 | Skipped files                | Ask a tool to write a > 512 KB file, a binary, a file in `node_modules` | Not tracked as text changes; an image shows Before/After side by side.           |
| CHG-10 | Pulled prompt not revertable | On Device B, open a prompt pulled from Device A                         | No revert offered: it never touches this device's files.                         |

## 5. Git in the Repos tab (`GIT`, `GH`)

| ID     | Case                     | Steps                                                          | Expected                                                                                                     |
| ------ | ------------------------ | -------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| GH-01  | P0 Device flow           | Settings → Connections → Connect with GitHub                   | Code shown, browser opens, approve: connected as the right login. `github.json` sealed, not in `store.json`. |
| GH-02  | Token instead            | Use a token instead with a `repo`-scope PAT; then a bad token  | Good one connects; bad one refused and not saved.                                                            |
| GH-03  | Revoked token            | Revoke the app on github.com while the app is closed, reopen   | Shows disconnected.                                                                                          |
| GIT-01 | P0 Commit selected files | Change 3 files, untick 1, write a summary, Commit              | Commit has the 2 ticked files; the third still changed. Empty summary or nothing ticked is refused.          |
| GIT-02 | P0 Push                  | Push a branch with no upstream                                 | Published with upstream; Push hidden when nothing ahead.                                                     |
| GIT-03 | Push without GitHub      | Disconnect GitHub, try Push to a GitHub remote                 | Blocked with a toast pointing to Settings.                                                                   |
| GIT-04 | Pull and fetch           | Push a commit from elsewhere, Fetch                            | Behind count shows; Pull appears and brings the commit.                                                      |
| GIT-05 | Branches                 | New, checkout local and remote, rename, delete the current one | Each works; deleting the current branch checks out the default first; bad names refused.                     |
| GIT-06 | Merge conflict           | Merge a branch that conflicts                                  | Clear conflict message; conflicted files in Changes.                                                         |
| GIT-07 | Stash                    | Stash with an untracked file, then pop                         | Untracked file stashed and restored.                                                                         |
| GIT-08 | Discard                  | Discard one file                                               | Only that path restored; no "discard all" without paths.                                                     |
| GIT-09 | Pull request link        | On a published non-default branch, Create Pull Request         | Opens `github.com/<owner>/<repo>/pull/new/<branch>`.                                                         |
| GIT-10 | History and diffs        | Open History, a merge commit, a file in it                     | Graph lanes right, file diff right, images side by side.                                                     |
| GIT-11 | Outside change           | Commit from a terminal                                         | The tab shows it within 5 s.                                                                                 |
| GIT-12 | Git and pit stay apart   | Commit, switch branch, rebase with git                         | No pit batch, commit or prompt changes; prompts keep the lines they changed.                                 |

## 6. Pit: batches, commits, push, pull (`PIT`, `DEV`)

| ID     | Case                       | Steps                                                                                   | Expected                                                                                                                 |
| ------ | -------------------------- | --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| PIT-01 | P0 New batch               | Batches → New batch `feature-x`                                                         | Made and checked out; next prompt's `batch_id` is its id. Captures shows only its prompts.                               |
| PIT-02 | Batch names                | Make `Feature-X`, then `main`                                                           | Both refused (case does not count, `main` is taken).                                                                     |
| PIT-03 | Toolbar checkout           | Captures toolbar → Current batch → main                                                 | main checked out; Captures and the sidebar count follow.                                                                 |
| PIT-04 | P0 Pit commit              | Open `feature-x`, commit "step 1"                                                       | Its uncommitted prompts get `pit_commit`; no git commit anywhere (`git log` unchanged).                                  |
| PIT-05 | Undo                       | Undo "step 1"                                                                           | Commit gone, prompts stay in the batch, uncommitted.                                                                     |
| PIT-06 | Move                       | Move an uncommitted prompt to main, then to project Q; try a committed one              | First two move (to Q only if captured on this device); a committed prompt cannot move.                                   |
| PIT-07 | Delete batch               | Delete `feature-x` with prompts and commits                                             | Prompts and commits are in main.                                                                                         |
| PIT-08 | P0 Push                    | Push P                                                                                  | Button counts waiting prompts first (`Push · N`), then 0. The web shows P, its batches, commits, prompts, files, tokens. |
| PIT-09 | Only changes sent          | Push again with nothing new                                                             | Nothing written (hashes match).                                                                                          |
| PIT-10 | Push keeps running         | Start Push, switch to Repos and back                                                    | Push finishes, its toast shows, the pane shows it running until it ends. A second Push while one runs does nothing.      |
| PIT-11 | Push needs the connection  | Disconnect OpenPrompt web                                                               | Push and Pull disabled.                                                                                                  |
| PIT-12 | No code sent               | Inspect the pushed parts                                                                | No source file, git commit, branch, token or local path; remotes without credentials.                                    |
| PIT-13 | Deleted on the web         | Delete P on the web, push from Device A                                                 | Sent whole again; device kept everything.                                                                                |
| PIT-14 | 300 prompt cap             | Push a project with > 300 prompts                                                       | Newest 300 on the web; a commit whose prompts are all older is not listed.                                               |
| PIT-15 | Deleted batch on the web   | Delete a batch locally, push                                                            | The batch is gone from the web.                                                                                          |
| DEV-01 | P0 Bring here              | Device B, same account: Settings → Connections lists P; Bring here into an empty folder | Both repos cloned, project made with the same `uid`, earlier prompts copied into their batches and commits.              |
| DEV-02 | Pulled prompts are marked  | On Device B, inspect a copied prompt, then push from B                                  | `dedupe_id` starts `pithub:`; first 600 chars, files with counts, tokens. Not sent back, not counted twice on the web.   |
| DEV-03 | P0 Pull                    | Prompt on A, push; Pull on B                                                            | B shows A's new prompt in the right batch.                                                                               |
| DEV-04 | Repo without GitHub remote | Bring here a project with a local-only repo                                             | That repo is skipped and named.                                                                                          |
| DEV-05 | Last push wins             | Move a prompt to different batches on A and B, push A then B                            | The web shows B's batch.                                                                                                 |

## 7. Usage (`USE`)

Usage comes from each tool's own transcript. For a check, total the same turn
from the transcript by hand and compare.

| ID     | Case                   | Steps                                                                       | Expected                                                                                                   |
| ------ | ---------------------- | --------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| USE-01 | P0 Claude tokens       | One T1 turn; sum its `message.usage`, one per message id, from the `.jsonl` | `prompt_usage` input/output/cache read/cache write equal the sum; model right.                             |
| USE-02 | Codex tokens           | One T9 turn                                                                 | Equals how far `token_count`'s running total grew in that turn.                                            |
| USE-03 | VS Code tokens         | One T15 turn                                                                | Equals the request's `promptTokens` / `completionTokens`.                                                  |
| USE-04 | Copilot CLI tokens     | Two prompts in one T17 session, then end it                                 | The session total lands on its last prompt once `session.shutdown` is written.                             |
| USE-05 | No tokens              | One T12 turn                                                                | Prompts and code counted, no tokens, nothing invented.                                                     |
| USE-06 | Two models in one turn | A turn that uses two models (for example a subagent on another model)       | Split by model, not folded into one.                                                                       |
| USE-07 | Lines                  | After CHG-01 and CHG-05                                                     | Lines added/removed equal `git diff --numstat`; a two-repo prompt's tokens counted once.                   |
| USE-08 | Filters                | Batch vs All batches, time range, tool, model                               | Totals re-slice correctly; the batch choice is remembered.                                                 |
| USE-09 | By batch / Committed   | Commit some prompts                                                         | By batch: main first, each batch's figures; Committed counts prompts in a pit commit and distinct commits. |
| USE-10 | Reset                  | Settings → App → Usage: Reset beside P, confirm                             | Usage starts over; Captures, diffs and batches unchanged; the web's numbers unchanged.                     |
| USE-11 | Web equals app         | After PIT-08, open `/protected/usage` and P's Usage tab                     | Per model, batch and member totals equal the app's for the pushed prompts.                                 |
| USE-12 | Cursor tokens          | One T6 turn, then wait up to five minutes                                   | Each model call in Cursor's usage list for that conversation is added once; the model is the call's.       |

## 8. Notch and plan limits (`NOT`)

Compare each ring with the tool's own usage screen, read within 5 minutes
(Anthropic's numbers are cached 5 min; Refresh clears it).

| ID     | Case                | Steps                                                                                           | Expected                                                                                                                 |
| ------ | ------------------- | ----------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| NOT-01 | P0 Claude Code ring | Compare with `claude` → `/usage`                                                                | Session (5 h) and weekly % match; per-model weekly buckets shown as soft rings where the plan has them.                  |
| NOT-02 | Claude Desktop ring | Claude Desktop signed in to another account than Claude Code; compare with its Settings → Usage | Its own ring, matching; stays (not flickering) while its token is expired. Same account as Claude Code: one Claude ring. |
| NOT-03 | P0 Codex ring       | Compare with Codex's `/status`                                                                  | 5-hour and weekly windows match.                                                                                         |
| NOT-04 | Cursor ring         | Compare with the Cursor dashboard usage                                                         | Monthly included % and the named-model pool match; reset date right.                                                     |
| NOT-05 | Antigravity ring    | With the IDE running, compare with its quota view; then quit it                                 | Pools match while running; with the IDE closed the ring says it cannot read.                                             |
| NOT-06 | Copilot ring        | Compare with Copilot's own quota (CLI or github.com)                                            | Chat, completions, premium requests and reset date match; pools the plan lacks are left out.                             |
| NOT-07 | Working state       | Run a turn in T1                                                                                | Its ring shows working while the turn runs (needs IDE monitoring in Permissions).                                        |
| NOT-08 | Settings → Notch    | Toggle Show the notch, Small/Medium/Large, Left/Right, drag, Reset position, Refresh usage now  | Each applies at once and survives a restart; Reset puts it mid-edge; Refresh asks the providers again.                   |
| NOT-09 | Tools on the notch  | Untick tools one by one                                                                         | Rings go; the last one cannot be unticked ("Keep at least one tool on the notch").                                       |
| NOT-10 | Snooze              | Hide the notch from itself for a while                                                          | Settings says hidden until a time, with Show now.                                                                        |
| NOT-11 | Linux Wayland       | Pick Left / Right                                                                               | The note says it may not apply; nothing crashes.                                                                         |

## 9. Agents and the project index (`MCP`)

| ID     | Case                         | Steps                                                                                                                                                                | Expected                                                                                                                                                                                                                                                                                                             |
| ------ | ---------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| MCP-01 | P0 Registered everywhere     | Share context with every agent on                                                                                                                                    | An `openprompt` entry in every installed tool's config (Copilot CLI's `mcp-config.json`; `~/.claude.json` when there is no `claude` command); VS Code instructions file, Codex `AGENTS.md`, `GEMINI.md` and `copilot-instructions.md` blocks present. Settings lists all seven tools, the ones not installed greyed. |
| MCP-02 | Off removes, own rules kept  | Add your own line to `~/.codex/AGENTS.md` and an MCP server of your own, turn sharing off, then on                                                                   | Only OpenPrompt's entries and blocks go and come back; yours stay; JSON files backed up.                                                                                                                                                                                                                             |
| MCP-03 | P0 Each agent reaches it     | In each of T1, T6, T9, T13, T15 in `e2e-web`, ask "Use OpenPrompt's project_context and tell me this project's folders"                                              | Each answers with both P folders; Settings → Capture shows _Last used … in P_ for that IDE.                                                                                                                                                                                                                          |
| MCP-04 | P0 Cross-folder              | In `e2e-web`, ask each agent to "add a page that shows order 42 from our backend"                                                                                    | It calls `search_project` and uses the real route from `e2e-api` (`/api/orders/:id`), not an invented one.                                                                                                                                                                                                           |
| MCP-05 | Outside a project            | Ask from a folder in no project                                                                                                                                      | The server says so and returns nothing; Settings shows _Last call found no project_.                                                                                                                                                                                                                                 |
| MCP-06 | Project made mid-session     | Start a T1 chat, then make the project                                                                                                                               | The agent sees the project without a restart (`tools/list_changed`).                                                                                                                                                                                                                                                 |
| MCP-07 | Context off                  | Turn the project's context off                                                                                                                                       | Its agents get nothing for it.                                                                                                                                                                                                                                                                                       |
| MCP-08 | Notes are not files          | Save a note, ask Antigravity to "get my name from my notes"                                                                                                          | It reads it through `project_context` / `read_project`, without searching the disk.                                                                                                                                                                                                                                  |
| MCP-09 | Index page and Preview       | Project settings → Index; Preview a task                                                                                                                             | Per-repo files, tokens, skipped files with reasons; Preview's answer equals what an agent gets.                                                                                                                                                                                                                      |
| MCP-10 | P0 Skills in every tool      | Add to P an _every task_ skill "Always end replies with DONE" and a _when it matches_ skill `release`; ask each of T1, T6, T9, T13, T15 in `e2e-web` "cut a release" | Every reply ends with DONE; each agent calls `project_skill` with `release` and follows it. Nothing new in the repos.                                                                                                                                                                                                |
| MCP-11 | Skill edits reach open chats | With a T1 chat open, edit `release`, switch the DONE skill off                                                                                                       | Without a restart the agent gets the new `release` text and stops ending with DONE (`tools/list_changed`, `prompts/list_changed`).                                                                                                                                                                                   |
| MCP-12 | Skill as a slash command     | In Claude Code inside `e2e-web`, type `/mcp__openprompt__release`                                                                                                    | The command is offered and runs with the skill's instructions.                                                                                                                                                                                                                                                       |

## 10. Team context: the main promise (`CTX`)

Every agent on every member's machine should know what the team did, from git
(the code) and pit (the prompts behind it). P is a paid team project with OWNER
on Device A and MEMBER1 on Device B (`TEAM-01`-`TEAM-04` done).

| ID     | Case                            | Steps                                                                                                                 | Expected                                                                                                        |
| ------ | ------------------------------- | --------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| CTX-01 | P0 Owner's work reaches member  | A: in T1 "add `GET /api/orders/:id/refund` to e2e-api", git commit + push, pit push. B: git pull both repos, pit Pull | B's Captures shows OWNER's prompt (author OWNER) in its batch; B's working tree has the code.                   |
| CTX-02 | P0 Member's agents know it      | On B, in each of T1, T6, T9, T13, T15 in `e2e-web`: "What did the team change in the orders API recently, and why?"   | Each answers from OWNER's prompt and the refund route it added, through `project_context` / `search_project`.   |
| CTX-03 | Member's work reaches owner     | Reverse CTX-01/02 with MEMBER1 working                                                                                | OWNER's agents find MEMBER1's change and prompt.                                                                |
| CTX-04 | Different tools across people   | OWNER works in Codex, MEMBER1 asks in Cursor (and the other way)                                                      | The tool does not matter: the prompt from one is found by the other.                                            |
| CTX-05 | Web shows both                  | Open P on the web as OWNER and as MEMBER1                                                                             | Both members' batches and prompts; a teammate's batch is theirs, main is the viewer's; usage by member adds up. |
| CTX-06 | Outsider sees nothing           | OUTSIDER signs in, Pull, web                                                                                          | P is not listed anywhere for OUTSIDER.                                                                          |
| CTX-07 | Removed member stops getting it | OWNER removes MEMBER1; MEMBER1 pushes and pulls                                                                       | Push refused at once; P no longer readable on the web for MEMBER1.                                              |

## 11. Enhance and commit messages (`ENH`)

| ID     | Case                    | Steps                                                           | Expected                                                                                      |
| ------ | ----------------------- | --------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| ENH-01 | P0 Full                 | Type a 20+ character draft in Cursor's chat for P; notch → Full | Draft replaced in the chat box with a rewrite that uses P's context; notch shows the outcome. |
| ENH-02 | Wording                 | Same, notch → Wording                                           | Grammar only, about the same length, no context added.                                        |
| ENH-03 | Every chat box          | ENH-01 in Claude Desktop, VS Code, Codex, Antigravity           | Arms (≥ 15 chars) and writes back in each.                                                    |
| ENH-04 | Not connected           | Disconnect OpenPrompt web, try Enhance                          | Clear error, nothing replaced.                                                                |
| ENH-05 | P0 Commit message       | Changes tab → sparkle button                                    | Message from the diff, following P's instructions; source is Pithub.                          |
| ENH-06 | Commit message fallback | Disconnect OpenPrompt web, press it again                       | Message from the prompt history, with the reason shown.                                       |

## 12. App settings (`SET`)

Each setting survives a restart.

| ID     | Section     | Check                                                                                                                                                                                                                                                                              |
| ------ | ----------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| SET-01 | Capture     | Engines (Session files, Enhance accessibility) and each monitored tool switch do what CAP-02/03 say; Share context with every agent as MCP-02.                                                                                                                                     |
| SET-02 | Notch       | As NOT-08 to NOT-10.                                                                                                                                                                                                                                                               |
| SET-03 | Connections | P0 Connect / Disconnect OpenPrompt web (email and Google), GitHub connect / token / disconnect, Bring here list (DEV-01), Delete account (ACC-01).                                                                                                                                 |
| SET-04 | Team        | Read only: teams, role, members with GitHub logins, empty seats, invitations, paid state; **Manage on the web** opens `/protected/team`; it reads again when the window gets focus.                                                                                                |
| SET-05 | Appearance  | Light, Dark, System follow at once; Tour starts.                                                                                                                                                                                                                                   |
| SET-06 | Permissions | Revoking monitoring stops capture (INS-03).                                                                                                                                                                                                                                        |
| SET-07 | App         | Run on boot starts it at login; Keep running in background keeps capture alive with the window closed; Updates checks; Uninstall (ACC-02).                                                                                                                                         |
| SET-08 | Bug report  | The bug icon at the sidebar's bottom (beside the chevron; above it collapsed) opens Report a bug; Send arrives at `BUG_REPORT_EMAIL` with version and platform; offline, Email it instead opens a mail to `VITE_BUG_REPORT_EMAIL`, and with it unset there is no Email it instead. |

## 13. Project settings (`PST`)

| ID     | Check                                                                                                                                                                                                         |
| ------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| PST-01 | Instructions reach `project_context` and commit messages (ENH-05).                                                                                                                                            |
| PST-02 | Context off / Index off change what agents and Enhance get (MCP-07).                                                                                                                                          |
| PST-03 | Added index paths (file and folder) show in the Index page and in `search_project`; removing takes them out after Sync.                                                                                       |
| PST-04 | Sync shows progress to done; > 600 files in a folder shows the warning; secrets, lockfiles, > 256 KB files are left out.                                                                                      |
| PST-05 | With sharing off, the project page says so with Turn on / Add; making a project then toasts the same warning.                                                                                                 |
| PST-06 | Skills tab: add, edit, switch off, delete; the tab's count follows the skills switched on; a second skill with the same name (any case or spacing) is refused; 30 is the cap. |

## 14. OpenPrompt web (`WEB`)

| ID     | Case                   | Steps                                                                                   | Expected                                                                                                                                                                                                      |
| ------ | ---------------------- | --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| WEB-01 | P0 Sign up / in        | Email sign-up, then Google                                                              | Both work; the desktop's sign-in lands on `/desktop/signed-in` and the app comes back connected.                                                                                                              |
| WEB-02 | Session gate           | Open `/protected/projects` signed out                                                   | Sent to `/login`.                                                                                                                                                                                             |
| WEB-03 | Empty until push       | New account                                                                             | Every list empty, one note saying why.                                                                                                                                                                        |
| WEB-04 | P0 Pages show the push | After PIT-08: overview, projects, P, a batch, a prompt, repos, usage                    | Figures, prompts, diffs and tokens equal the app's.                                                                                                                                                           |
| WEB-05 | Delete project         | Delete P on its page                                                                    | Dialog names what leaves; after: gone here, device untouched, next push restores it (PIT-13).                                                                                                                 |
| WEB-06 | Account                | Change profile name / picture                                                           | Shows in the header menu and on the team page.                                                                                                                                                                |
| WEB-07 | Docs                   | Open `/docs` and every page                                                             | Every label and path it names exists in the current app (Settings → Connections, Team, App…).                                                                                                                 |
| WEB-08 | Download               | Open `/download`, then build with `NEXT_PUBLIC_DESKTOP_VERSION` unset                   | Offers the release `NEXT_PUBLIC_DESKTOP_VERSION` names for each OS, this computer's first; links resolve. Unset: no version shown, each button opens the latest release's page.                               |
| WEB-09 | Small screens          | 375 px wide                                                                             | Sidebar becomes a row; no sideways page scroll.                                                                                                                                                               |
| WEB-10 | Bug report             | Report a bug at the sidebar's bottom, empty email, then with one                        | Each arrives at `BUG_REPORT_EMAIL` with the page; Reply-To is the email when given; 6th in 10 min is refused.                                                                                                 |
| WEB-11 | Mail unset             | Deploy with `SENDER_EMAIL`, `BUG_REPORT_EMAIL` or `CONTACT_EMAIL` unset; send that form | Nothing is mailed; the form says bug reports (or contact messages) are not set up yet.                                                                                                                        |
| WEB-12 | Welcome email          | Sign up with email (confirm the code), then with Google; reset a password               | Each new account gets one welcome email from `SENDER_EMAIL`: logo, the three steps, Download button; Reply-To is support. The reset sends none. With `SENDER_EMAIL` unset, sign-up works and no mail is sent. |

## 15. Teams and people (`TEAM`, `GHT`)

| ID      | Case                     | Steps                                                                | Expected                                                                                                        |
| ------- | ------------------------ | -------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| TEAM-01 | P0 Make a team           | OWNER: Team → new team for P                                         | Made, **not paid yet**, add field says **Pay first to add people**. App's Settings → Team shows it after focus. |
| TEAM-02 | One team per project     | Make a second team for P                                             | Refused.                                                                                                        |
| TEAM-03 | P0 Invite and accept     | After BILL-02, invite MEMBER1; MEMBER1 accepts on the web            | MEMBER1 is a member; P listed for them; their app's Settings → Team shows it and the invitation goes.           |
| TEAM-04 | P0 Member brings it      | MEMBER1 on Device B: Bring here                                      | Repos cloned with MEMBER1's GitHub (GHT-01), prompts of every member copied.                                    |
| TEAM-05 | Decline                  | Invite MEMBER2, MEMBER2 declines                                     | Invitation gone; seat free again.                                                                               |
| TEAM-06 | Seat limit               | With 3 people on the team, invite MEMBER3                            | Needs a seat (BILL-06); without one, refused on invite and on accept.                                           |
| TEAM-07 | Member pushes own work   | MEMBER1 prompts and pushes                                           | Accepted; their parts carry the team; OWNER sees MEMBER1's batch on the web and after Pull.                     |
| TEAM-08 | P0 Outsider push refused | OUTSIDER signs in on Device A (which has P) and pushes P             | Refused with the owner's email; nothing written; Device A's projects not copied into OUTSIDER's account.        |
| TEAM-09 | Remove / leave           | OWNER removes MEMBER1; MEMBER2 leaves                                | Each one's next push refused at once; P gone from their web; their devices keep their copy.                     |
| TEAM-10 | Delete team              | OWNER deletes the team                                               | Members lose P on the web; on each device P is unlinked from the team at the next read.                         |
| TEAM-11 | Unpaid team              | Plan ended (BILL-22)                                                 | Members kept; cannot invite; an open invitation cannot be accepted; the app says not paid / waiting for owner.  |
| GHT-01  | P0 Repo access           | MEMBER1 connects GitHub in the app, OWNER's app reads teams / pushes | MEMBER1 invited as collaborator (push) on both repos; MEMBER1's Bring here accepts the invitation, then clones. |
| GHT-02  | Taken off on leave       | MEMBER1 leaves (TEAM-09)                                             | Removed from both repos at OWNER's next read; a collaborator OWNER added by hand stays.                         |
| GHT-03  | No admin                 | A repo OWNER cannot administer                                       | Settings → Team shows the problem; nothing else breaks.                                                         |

## 16. Billing in the Stripe sandbox (`BILL`)

Each row: do it on the web as OWNER, confirm the dialog showed the price before
anything was sent, then check Stripe and both apps. "Plan" is OWNER's one
subscription; "team item" and "seat item" its two items.

| ID      | Case                               | Expected in Stripe                                                                                   | Expected in the apps                                                               |
| ------- | ---------------------------------- | ---------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| BILL-01 | Prices shown                       | Lookup keys `pit_team_monthly` 4.90, `pit_team_yearly` 49, extra member 1.49 / 14.90                 | Web and app show the same; yearly says two months free.                            |
| BILL-02 | P0 First team, monthly (4242)      | Checkout → new subscription, team item qty 1, paid invoice $4.90                                     | Back on Team, "Thanks…", within seconds **paid monthly, renews …**; can invite.    |
| BILL-03 | First team, yearly (new owner)     | Subscription on yearly prices, $49                                                                   | **paid yearly**.                                                                   |
| BILL-04 | Cancel a dialog                    | Nothing                                                                                              | Nothing changes.                                                                   |
| BILL-05 | P0 Add to my plan                  | Same subscription, team item qty 2, invoice for the days left ≈ the dialog's estimate                | Second team paid; still one bill.                                                  |
| BILL-06 | P0 Add a seat (+)                  | Seat item qty +1, prorated invoice                                                                   | Team can take a 4th member.                                                        |
| BILL-07 | Take a seat off (−)                | Nothing                                                                                              | Billing shows 1 unused extra seat.                                                 |
| BILL-08 | + again                            | Nothing (takes the unused seat, no dialog)                                                           | Seat back on the team.                                                             |
| BILL-09 | Remove unused seat (Billing)       | Seat item qty −1, no credit; `metadata.leaving_seats` / `leaving_until` set                          | Usable until renewal; next bill lower.                                             |
| BILL-10 | Remove seats on a team             | Picks up to the seats no member or invitation fills; then as BILL-09                                 | Count capped correctly.                                                            |
| BILL-11 | Delete a paid team                 | Nothing                                                                                              | It becomes a free team; its extra seats free seats.                                |
| BILL-12 | New team while a free team waits   | Nothing                                                                                              | New team paid at once.                                                             |
| BILL-13 | Remove unused team, take it back   | Team item qty −1 unprorated, `leaving_teams`; making a team in the same period: qty +1, no charge    | Billing says it leaves on renewal; new team paid at no charge.                     |
| BILL-14 | Remove a team in use               | As BILL-11 then BILL-13                                                                              | Members lose access (dialog said so).                                              |
| BILL-15 | Remove the last team               | `cancel_at_period_end`                                                                               | Teams say **ends …**, stay paid until then.                                        |
| BILL-16 | P0 Monthly → yearly                | Both items on yearly prices in one change; new period today; charged the year minus the unused month | Every team **paid yearly**.                                                        |
| BILL-17 | Yearly → monthly                   | Both items monthly; unused year becomes credit balance                                               | **paid monthly**; next invoices paid from credit.                                  |
| BILL-18 | Switch a plan set to end           | Nothing                                                                                              | Switch disabled: renew in Manage billing first.                                    |
| BILL-19 | 3-D Secure on a switch (3184)      | Nothing changes until the invoice is paid                                                            | App hands over Stripe's invoice page; switch applies once paid.                    |
| BILL-20 | Declined card (0341 / 9995)        | Nothing added (`error_if_incomplete`)                                                                | Error shown; nothing used for free.                                                |
| BILL-21 | Manage billing                     | Portal: card update, invoices, cancel at period end; no plan switch or quantities offered            | After cancel, teams say **ends …**.                                                |
| BILL-22 | Plan ends (test clock past period) | Subscription `canceled`                                                                              | **not paid yet** again; TEAM-11.                                                   |
| BILL-23 | Failed renewal (0341, test clock)  | `past_due` while Stripe retries, then cancelled                                                      | Paid while `past_due`; cannot invite once cancelled.                               |
| BILL-24 | Pay again after the end            | New subscription, same Stripe customer                                                               | Other teams offer Add to my plan.                                                  |
| BILL-25 | Delete account with a plan         | Subscription cancelled at once                                                                       | ACC-01.                                                                            |
| BILL-26 | Webhook resend / out of order      | Resend old events from the dashboard                                                                 | State never goes back to an older one.                                             |
| BILL-27 | Wrong webhook secret               | Deliveries answer 400                                                                                | Team stays unpaid until the secret is fixed and the event resent.                  |
| BILL-28 | Team deleted before the webhook    | Paid subscription with no team                                                                       | Kept as one free team.                                                             |
| BILL-29 | Two first payments in two tabs     | Two subscriptions                                                                                    | Documented fix works: cancel one, Add to my plan on its team.                      |
| BILL-30 | Billing off                        | `STRIPE_SECRET_KEY=off`                                                                              | Teams free; apps say **free here**; no Stripe call.                                |
| BILL-31 | Member's view                      | MEMBER1 on an unpaid team                                                                            | App says **waiting for its owner to pay**; no billing actions offered to a member. |

## 17. Account deletion and uninstall (`ACC`)

| ID     | Case           | Steps                                               | Expected                                                                                                                                                                                                                                                    |
| ------ | -------------- | --------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| ACC-01 | Delete account | From Settings → Connections (and once from the web) | Typed word required. Everything pushed is gone from every device's view, owned teams deleted, plan cancelled, sign-in gone, places in other teams gone; the app wipes its data and restarts signed out. Projects it owned can be pushed by another account. |
| ACC-02 | Uninstall      | Settings → App → Uninstall OpenPrompt               | Typed word required. Prompt history, settings, sealed sign-ins and the Keychain key, MCP entries and notes in every IDE, Claude Code hooks, login item and the app removed. Your own IDE rules kept. Web untouched.                                         |

## 18. Platforms (`PLAT`)

| ID      | Case                                                                                                                                |
| ------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| PLAT-01 | Windows: IDEs run `~/.openprompt/bin/openprompt-mcp.exe`; an update or `tauri dev` rebuild is not blocked while an IDE has it open. |
| PLAT-02 | Windows: folder matching ignores case; a junction or `subst` drive reaches the project.                                             |
| PLAT-03 | Windows: Enhance through UI Automation in VS Code and Cursor.                                                                       |
| PLAT-04 | Linux AppImage: IDE entries point at `$APPIMAGE`, not the temporary mount; still work after a reboot.                               |
| PLAT-05 | Linux: Enhance through AT-SPI.                                                                                                      |
| PLAT-06 | macOS: a symlinked project folder (`/var` vs `/private/var`) is matched.                                                            |
| PLAT-07 | Every OS: CAP-T, PIT-08, DEV-03, MCP-03 pass.                                                                                       |

## P0 smoke run

INS-01, REP-01, REP-04, CAP-T (T1, T3, T6, T9, T15, T17), CAP-01, CHG-01,
GH-01, GIT-01, GIT-02, PIT-01, PIT-04, PIT-08, DEV-01, DEV-03, USE-01, NOT-01,
NOT-03, MCP-01, MCP-03, MCP-04, CTX-01, CTX-02, ENH-01, ENH-05, SET-03, WEB-01,
WEB-04, TEAM-01, TEAM-03, TEAM-04, TEAM-08, GHT-01, BILL-02, BILL-05, BILL-06,
BILL-16.

## For the automation agent

- Sandbox only: the sandbox backend, a Stripe sandbox and test accounts. Stop if
  a page or key looks live (`sk_live_`, `rk_live_`, `openprompt.tech`).
- Drive CLIs from a terminal; drive desktop tools (Claude Desktop, Cursor,
  Codex Desktop, Antigravity, VS Code) and the app itself with computer use;
  drive the web with a browser.
- Decide pass or fail from the observables in §0, not from what a screen says
  alone. Record the case ID, the evidence (query output, screenshot) and the
  result.
- Destructive cases (REP-10/11, ACC-01/02, BILL-25) run last, on throwaway
  accounts and data.
