# Pricing plans - Free vs Pro

OpenPrompt has two tiers: **Free** and **Pro**. The desktop app and the website
(`openprompt.tech`) share one Cognito account, so the same plan applies in both
places. Limits are enforced on the hosted API and mirrored in the desktop UI
(Settings → Plan & usage, and the web dashboard).

Marketing copy lives in `openprompt-web/components/pricing.tsx`. The numbers
below are what the product actually enforces today
(`openprompt-web/lib/quota.ts`, `src-tauri/src/account.rs`).

## At a glance

|                                                              | Free                           | Pro               |
| ------------------------------------------------------------ | ------------------------------ | ----------------- |
| Price                                                        | $0                             | $4.90 / month     |
| Hosted model calls                                           | Metered per window (see below) | Unlimited         |
| Projects                                                     | Up to **5**                    | Unlimited         |
| Project indexing                                             | Yes                            | Yes               |
| Prompt capture (Claude, Cursor, Codex, Antigravity, VS Code) | Yes                            | Yes               |
| Project context for IDE agents (MCP server)                  | Yes                            | Yes               |
| Git mode                                                     | Yes                            | Yes               |
| Agent Mode (connected CLIs)                                  | Yes                            | Yes               |
| Local agent Enhance / commit                                 | Yes (not metered)              | Yes (not metered) |
| Hosted Enhance / Fix Wording / commit messages               | Metered                        | Unlimited         |

## What counts against the Free allowance

Only calls that hit the **hosted OpenPrompt API** are metered:

| Operation                             | Free limit per window | Route                                            |
| ------------------------------------- | --------------------: | ------------------------------------------------ |
| Smart Enhance                         |                    10 | `POST /api/desktop/enhance` (`mode` ≠ `wording`) |
| Fix Wording                           |                    20 | `POST /api/desktop/enhance` (`mode=wording`)     |
| Commit messages                       |                    10 | `POST /api/desktop/commit`                       |
| **All hosted model calls (umbrella)** |                **30** | Sum of the three above                           |

The umbrella (`model`) is stricter than the sum of the three feature caps. When
it is spent, every hosted call is blocked even if a single feature still has
units left.

**Not metered on any plan**

- Prompt capture and local SQLite storage
- Project index / sync / the MCP server's answers
- Agent Mode runs over a connected CLI
- Enhance or commit message generation when a connected agent handles it locally

Connect a coding agent in Settings to keep working after the Free hosted pool is
spent - local agent work never draws from the quota.

## Quota window

- Default window length: **24 hours** (`DEFAULT_RESET_SECONDS = 86400` in
  `lib/quota.ts`).
- Counters reset lazily on the next read after `periodStart + resetSeconds`.
- Pro has no window (`resetsAt` / per-op limits are `null`).

The marketing site may describe this as a “weekly pool”; the running product
uses the window above unless a dashboard test switch shortens `resetSeconds`.

## Projects

|                           | Free                                                | Pro      |
| ------------------------- | --------------------------------------------------- | -------- |
| Max projects              | 5                                                   | No limit |
| Enforced where            | Desktop `create_project` (`account::project_limit`) | -        |
| Count reported to website | `POST /api/desktop/account` with `{ projectCount }` | Same     |

Projects themselves always live on the machine (`~/.openprompt/store.json` +
SQLite). The website only shows the count for “N of 5”.

## Project indexing

Indexing is available on **Free and Pro**. It is local work on the user’s
machine and is not billed.

Indexed sources:

- Saved prompts and their change files
- Project folders
- Extra folders/files the user adds under Project index
- Agent Mode task memory (when present)

Pro’s product difference is unlimited hosted usage (and unlimited projects), not
a separate “indexing off” switch on Free.

## Sign-in and plan source of truth

1. Desktop signs in via Cognito hosted UI (Google) → ID token in
   `~/.openprompt/auth.json`.
2. Desktop calls `GET /api/desktop/account` (base from `OPENPROMPT_API_BASE` or
   `https://openprompt.tech`).
3. Website is the authority for tier and remaining quota; desktop caches the
   snapshot and fails fast when Free is spent.
4. Every metered route re-checks server-side - a stale or edited local cache
   cannot bypass limits.

## Team rules

A team's root user can lock actions for seat holders on openprompt.tech
(Team → Rules): deleting chats, prompts, notes or projects; creating chats
and notes; managing team agents; connecting agents, GitHub or apps; pausing
monitoring; turning capture or usage sync off; exporting. They can also limit
which agents run, and which GitHub repositories may become projects. The full
list and how it is delivered: `openprompt-web/docs/5-team-rules.md`.

- The rules arrive as `rules` on `GET /api/desktop/account` (an ID-token claim
  the sign-in trigger adds) and land in `src-tauri/src/policy.rs`, which keeps
  them in `~/.openprompt/team-rules.json` with the account they came from.
- Each rule is refused in the Rust command it guards (`policy::check` and
  friends), not only hidden in the UI; `useTeamRules` locks the controls, and
  Settings → Plan shows what is off.
- With a repository list, a project folder must be a git clone whose remote is a
  listed repository; New Repository is off and Clone offers only listed ones.
- They stay on sign-out, offline, and when another account signs in. Only the
  account they came from can lift them (seat taken back, or the team turns them
  off); another team's rules replace them.
- The root user is never restricted. This is a policy the app keeps, not a
  sandbox: someone with admin rights on the machine can edit its files.

## Where this shows up in the apps

| Surface                             | File / route                                               |
| ----------------------------------- | ---------------------------------------------------------- |
| Marketing pricing                   | `openprompt-web/components/pricing.tsx`                    |
| Quota arithmetic                    | `openprompt-web/lib/quota.ts`                              |
| Desktop account cache / project cap | `src-tauri/src/account.rs`                                 |
| Desktop plan card                   | `src/components/plan-card.tsx`                             |
| Desktop team rules                  | `src-tauri/src/policy.rs`, `src/lib/use-team-rules.ts`     |
| Web dashboard plan panel            | `openprompt-web/components/dashboard/plan-panel.tsx`       |
| Metered enhance / commit            | `openprompt-web/app/api/desktop/{enhance,commit}/route.ts` |

## Changing the Free numbers

Update `FREE_LIMITS` and `FREE_PROJECT_LIMIT` in `openprompt-web/lib/quota.ts`,
keep `FREE_PROJECT_LIMIT` in `src-tauri/src/account.rs` in sync for offline
defaults, and run `npm run check:quota` in `openprompt-web`.
