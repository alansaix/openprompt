# Pricing plans - Free, Pro and Team

OpenPrompt has three tiers: **Free**, **Pro** and **Team** (per seat). The
desktop app and the website (`openprompt.tech`) share one Cognito account, so
the same plan applies in both places. Limits are enforced by the website and
mirrored in the desktop UI (Settings → Plan & usage, and the web dashboard).

Marketing copy lives in `openprompt-web/lib/landing/plans.ts`. The numbers
below are what the product enforces (`PLANS` in
`openprompt-web/lib/shared/entitlements.ts`, mirrored for offline use in
`src-tauri/src/account.rs`).

## At a glance

|                                                     | Free |       Pro | Team (per seat) |
| --------------------------------------------------- | ---: | --------: | --------------: |
| Smart Enhance a day                                 |  500 |     1,000 |           5,000 |
| Quick Enhance a day                                 |  500 |     1,000 |           5,000 |
| Commit messages a day                               |  500 |     1,000 |           5,000 |
| Projects                                            |    5 |        10 |             100 |
| Named agents per project                            |    3 | Unlimited |       Unlimited |
| Agent Mode on the agents you connect                |  Yes |       Yes |             Yes |
| Prompt capture, project index, MCP server, Git mode |  Yes |       Yes |             Yes |

A team owner can raise, lower or uncap any of a seat's numbers on the website.

Agent Mode has no allowance on any plan: it runs only on the coding agents the
user connects (Claude, Codex, Cursor, Antigravity, Copilot), on their own
accounts with those vendors, and never on OpenPrompt's hosted models.

## What counts against the daily allowances

Each of the three features has its own allowance, and **every call counts,
whichever model wrote it** - OpenPrompt's hosted model or the user's own
connected agent (Claude, Codex, Cursor…):

| Operation       | Hosted call counted by                           | Connected-agent call counted by                    |
| --------------- | ------------------------------------------------ | -------------------------------------------------- |
| Smart Enhance   | `POST /api/desktop/enhance` (`mode` ≠ `wording`) | `POST /api/desktop/account` `{ spend: "enhance" }` |
| Quick Enhance   | `POST /api/desktop/enhance` (`mode=wording`)     | `POST /api/desktop/account` `{ spend: "wording" }` |
| Commit messages | `POST /api/desktop/commit`                       | `POST /api/desktop/account` `{ spend: "commit" }`  |

The desktop checks the allowance once before it starts (`account::check`), so a
spent allowance is one message rather than one per provider. A hosted call is
counted by its route; a connected agent's is reported after it answers
(`account::record`), so a failover from the CLI to the hosted route still counts
once. Spent, a commit message falls back to the local prompt index.

**Not counted on any plan**

- Prompt capture and local SQLite storage
- Project index / sync / the MCP server's answers
- Agent Mode runs (they only ever use the agents the user connected)

## Quota window

- **24 hours** on every plan (`DEFAULT_RESET_SECONDS` in
  `lib/shared/entitlements.ts`).
- Counters reset lazily on the next read after `periodStart + resetSeconds`.
- Offline the desktop does not guess: a stale snapshot never blocks.

## Projects

|              | Free | Pro | Team (per seat) |
| ------------ | ---: | --: | --------------: |
| Max projects |    5 |  10 |             100 |

Enforced by the desktop's `create_project` (`account::project_limit`); projects
past the cap are locked, oldest kept (`account::lock_limit`). The count is
reported to the website with `POST /api/desktop/account` `{ projectCount }`.
Projects themselves always live on the machine (`~/.openprompt/store.json` +
SQLite); the website only shows the count for “N of 5”.

## Project indexing

Indexing is available on every plan. It is local work on the user's machine and
is not billed.

Indexed sources:

- Saved prompts and their change files
- Project folders
- Extra folders/files the user adds under Project index
- Agent Mode task memory (when present)

## Sign-in and plan source of truth

1. Desktop signs in via Cognito hosted UI (Google) → ID token in
   `~/.openprompt/auth.json`.
2. Desktop calls `GET /api/desktop/account` (base from `OPENPROMPT_API_BASE` or
   `https://openprompt.tech`).
3. Website is the authority for tier and remaining quota; desktop caches the
   snapshot and fails fast when an allowance is spent.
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

| Surface                             | File / route                                                |
| ----------------------------------- | ----------------------------------------------------------- |
| Marketing pricing                   | `openprompt-web/lib/landing/plans.ts`                       |
| Plans and quota arithmetic          | `openprompt-web/lib/shared/entitlements.ts`, `lib/quota.ts` |
| Desktop account cache / project cap | `src-tauri/src/account.rs`                                  |
| Desktop plan card                   | `src/components/plan-card.tsx`                              |
| Desktop team rules                  | `src-tauri/src/policy.rs`, `src/lib/use-team-rules.ts`      |
| Web dashboard plan panel            | `openprompt-web/components/dashboard/plan-panel.tsx`        |
| Metered enhance / commit            | `openprompt-web/app/api/desktop/{enhance,commit}/route.ts`  |
| Connected-agent calls counted       | `openprompt-web/app/api/desktop/account/route.ts` (`spend`) |

## Changing the numbers

Update `PLANS` in `openprompt-web/lib/shared/entitlements.ts` (and the copy in
`lib/landing/plans.ts`), keep `FREE_DAILY_CALLS` and `FREE_PROJECT_LIMIT` in
`src-tauri/src/account.rs` in sync for offline defaults, and run `npm test` in
`openprompt-web`. New plans apply to accounts as they are provisioned; an
existing account keeps the ceilings stored on it until its plan is set again
(Stripe, or the admin console).
