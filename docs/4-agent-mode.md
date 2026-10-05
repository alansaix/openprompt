# Agent Mode - technology stack and how the code works

Agent Mode is the workspace's second view (the `Git / Agents` switcher in the top
toolbar). It runs one task through **the agents connected in Settings**
(Claude / Codex / Cursor / Antigravity / Copilot - any combination): the task is planned,
split into sub-tasks, routed to the best model per kind, relayed agent-to-agent,
failed over automatically on usage limits, and the outcome is persisted so future
sessions start from what was learned. That same connected roster is what
**Enhance** and **Commit** use locally; with nobody connected, those two fall
back to the hosted OpenPrompt API.

The view is a chat. A message that reads as conversation ("hi", "thanks",
"how does the enhance flow work?") is answered as chat - one agent replies,
nothing is planned, built or verified. A message that asks for work is a task
and runs the pipeline. While a step runs, the chat shows the agent's words as
they stream, the tools it uses (which files it reads and edits, what it runs),
the files it has touched and the working tree's changes since the turn began;
messages sent meanwhile are queued and start as the next turn.

```
┌────────────────────────────── UI (React) ──────────────────────────────┐
│ App.tsx (mode state) → project-workspace.tsx (Git/Agents switcher)     │
│   → detail-panes.tsx AgentModePane → agent-mode-view.tsx               │
│       built on Vercel AI Elements (conversation / chain-of-thought /   │
│       message / task / prompt-input / shimmer)                         │
└──────────────┬───────────────────────────────▲─────────────────────────┘
        invoke │ agent_run_task,               │ emit "agent-pipeline"
               │ agent_classify_goal,          │ (whole task state on
               │ agent_mode_status,            │  every transition)
               │ agent_cancel_task,            │ emit "agent-stream"
               │ agent_clear_context           │ (the running step, live)
┌──────────────▼───────────────────────────────┴─────────────────────────┐
│ Tauri commands (src-tauri/src/commands/agent.rs)                       │
│   → orchestrator (src-tauri/src/agents.rs)                             │
│       plan → route → execute+relay → failover → commit context         │
│   → agent transport (src-tauri/src/acp.rs)                             │
│       ACP (JSON-RPC 2.0 over stdio) or CLI print mode                  │
│   → OpenViking context store (~/.openprompt/viking/…)                  │
└─────────────────────────────────────────────────────────────────────────┘
```

## Technology stack

| Layer              | Technology                                                                                                             | Used for                                                                                                                                                |
| ------------------ | ---------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Desktop shell      | Tauri 2 (Rust)                                                                                                         | Window, IPC (`invoke`), events (`emit`/`listen`), process spawning                                                                                      |
| Backend language   | Rust (2021 edition)                                                                                                    | Orchestrator, protocol client, context store                                                                                                            |
| JSON handling      | `serde_json`                                                                                                           | All pipeline state is `serde_json::Value`; JSON-RPC framing                                                                                             |
| Agent protocol     | **Agent Client Protocol (ACP)** - JSON-RPC 2.0 over stdio ([agentclientprotocol.com](https://agentclientprotocol.com)) | Talking to Claude via `claude-agent-acp` and Codex via `codex-acp` (`npx @agentclientprotocol/claude-agent-acp` / `npx @agentclientprotocol/codex-acp`) |
| CLI print mode     | `cursor-agent -p --output-format text --trust`, `agy --print`                                                          | Cursor and Antigravity don't speak ACP; one prompt in, stdout out                                                                                       |
| Connected roster   | `settings.agents` (Settings → Coding agents)                                                                           | Universal set for Enhance, Commit and Agent Mode - disconnect one and it drops out of all three                                                         |
| Usage gateway      | `src-tauri/src/gateway.rs` (inspired by [agentgateway.dev](https://agentgateway.dev)'s observability/resiliency ideas) | Per-agent plan + rate-limit windows + activity, limit cooldowns that steer routing                                                                      |
| Token saver        | [rtk](https://github.com/rtk-ai/rtk) (`src-tauri/src/rtk.rs`)                                                          | One click installs rtk's rewrite hooks per connected agent - agents read 60–90% less bash output; savings (`rtk gain`) shown in the usage panel         |
| Persistent context | **OpenViking file-system paradigm** ([docs.openviking.ai](https://docs.openviking.ai))                                 | `viking://` tree of plain files, L0/L1/L2 hierarchical loading                                                                                          |
| Frontend           | React 19 + TypeScript (strict), Vite 7                                                                                 | The Agents view                                                                                                                                         |
| UI kit             | shadcn/ui (base-nova style, `@base-ui/react`), Tailwind CSS 4, lucide-react                                            | Buttons, badges, layout                                                                                                                                 |
| AI chat UI         | **Vercel AI Elements** (`src/components/ai-elements/`)                                                                 | Conversation, Message, ChainOfThought, Task, PromptInput, Shimmer                                                                                       |
| Markdown           | `streamdown` (+ `@streamdown/code` for shiki syntax highlighting)                                                      | Rendering agent output (`MessageResponse`)                                                                                                              |
| Auto-scroll        | `use-stick-to-bottom`                                                                                                  | Conversation stays pinned to the newest output                                                                                                          |
| Notifications      | `sonner`                                                                                                               | Errors and confirmations                                                                                                                                |

No async runtime is used on the Rust side: ACP is hand-rolled JSON-RPC over
`std::process` + reader threads (three methods and one notification don't need
tokio), and each pipeline run lives on one `std::thread`.

## The files

| File                                        | Role                                                                                                                                                                                                                                                                                                                                                                        |
| ------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src-tauri/src/agents.rs`                   | The orchestrator: mode → plan → route → execute → failover → persist, plus `run_team()` (rounds, peer requests, coordinator). Owns the routing table and the OpenViking store.                                                                                                                                                                                              |
| `src-tauri/src/router.rs`                   | Pure scoring for Automatic: `complexity()` of an ask, `model_tier()` from a model name, `pick_model()` / `pick_model_thrifty()`, and `score()` over fit / quota / cost / preference / spread.                                                                                                                                                                               |
| `src-tauri/src/a2a.rs`                      | Serves each team agent over Agent2Agent; `assign_with()` binds a member's next turn to a backend, model, kind and read-only flag.                                                                                                                                                                                                                                           |
| `src-tauri/src/acp.rs`                      | Agent transport. The `AGENTS` table (Claude/Codex/Cursor/Antigravity/Copilot), discovery on PATH, the ACP handshake, print-mode prompting, `prompt_agent_task_on()` / `_readonly()` / `_chat()`, `is_limit_error()`, and `oneshot()` - the Enhance/commit hop between CLIs and the hosted route. Feeds the live view from ACP `session/update`s and Cursor's `stream-json`. |
| `src-tauri/src/live.rs`                     | The live view of one step: a thread-local sink the transports write text deltas, tool calls (kind, title, file) and to-do lists into, published on `agent-stream` at a steady cadence.                                                                                                                                                                                      |
| `src-tauri/src/gateway.rs`                  | The usage gateway: records every pipeline call, reads each provider's local plan/limit files, and keeps the limit-cooldown list `pick_agent()` routes around.                                                                                                                                                                                                               |
| `src-tauri/src/rtk.rs`                      | The token saver: detects the `rtk` binary, installs/removes its rewrite hooks per connected agent, reads `rtk gain` for the savings card.                                                                                                                                                                                                                                   |
| `src-tauri/src/commands/agent.rs`           | Tauri commands: `agent_mode_status`, `agent_run_task`, `agent_cancel_task`, `agent_clear_context` (plus the older `acp_status`/`acp_bind`/`acp_unbind` used by Settings).                                                                                                                                                                                                   |
| `src/store.ts`                              | Typed IPC surface: `AgentTask`, `AgentSubTask`, `AgentPipelineMessage`, `AgentModeStatus`, `runAgentTask()`, `cancelAgentTask()`, `agentModeStatus()`, `clearAgentContext()`.                                                                                                                                                                                               |
| `src/components/agent-mode-view.tsx`        | The whole Agents view, a pure render of emitted backend state.                                                                                                                                                                                                                                                                                                              |
| `src/components/workspace/detail-panes.tsx` | `AgentModePane` - mounts the view in the right-hand detail area.                                                                                                                                                                                                                                                                                                            |
| `src/components/project-workspace.tsx`      | `ModeSwitcher` (the `Git / Agents` top button) and the right-pane swap. The left sidebar never moves.                                                                                                                                                                                                                                                                       |
| `src/App.tsx`                               | Holds `workspaceMode` so the choice survives project switches.                                                                                                                                                                                                                                                                                                              |
| `src/components/agent-setup.tsx`            | Settings: connect/disconnect any combination of CLIs (independent per row); that list is the shared roster.                                                                                                                                                                                                                                                                 |

## How one task runs

### 1. Start

`agent-mode-view.tsx` submits the goal through the AI Elements `PromptInput` →
`runAgentTask(projectId, folder, goal, stages)` → command `agent_run_task` →
`agents::start()`. Guards: non-empty goal, at least one installed CLI, only one
pipeline at a time (`RUNNING: AtomicBool`).

Before that, above the composer, `PreflightNotes` lists what would already fail
(`usage[].problem`, from the binding's `authError` / `problem`): an agent whose
sign-in is gone, a CLI that stopped answering, or one over its quota. The facts
come from `acp::refresh_probes()`, kicked off-thread (once a minute) by every
status load and Settings visit, then announced on the `agent-health` event so
the view reloads: Cursor and Antigravity answer `--list-models` / `models` (a
signed-out CLI says so), Codex answers `codex login status`, Claude is the
`/api/oauth/usage` call that draws its bars (401 → note, 200 → cleared).
Copilot has no offline check; its own sign-in error from a run is kept
(`record_failure()`), as is any agent's. Agents with a problem sit the run out
(`healthy_agents()`) - a signed-out Antigravity used to cost five minutes of
timeout per step before failover moved on - and when every connected agent has
one, Send refuses with the reasons. The run is spawned on a thread and
the command returns `{ started: true }` immediately - from here on the UI is
driven entirely by the `agent-pipeline` event, which carries the **whole task
JSON** on every transition (`publish()` in `agents.rs`), and by `agent-stream`,
which carries the step in flight (below).

### 1b. Chat or task - `is_chat()`

Before anything is planned, `agents::start()` reads the message. Small talk and
acknowledgements ("hi", "thanks!", "ok, nice work"), questions about the
assistant ("what can you do?") and questions about the project ("how does the
enhance flow work?", "why is the build failing?", "explain how routing works")
are **chat**; anything that asks for work is a **task**. The rule is
deliberately biased towards work - a greeting followed by a request ("hi, add a
button to the header"), a request phrased as a question ("can you add a login
page?"), any `@mention`, code, path or file name, an approval or nudge ("go
ahead", "continue", "next", "yes build it") and any message over fourteen words
run as tasks. Only a plain greeting or a real question is answered.

A chat turn (`run_chat()`) skips the prompt row, the planner, the stages and
the file-change scan: one agent - routed like a planning ask, failing over on
limits - answers `chat_prompt()` through `acp::prompt_agent_chat()`, which may
read the repo (read-only flags, permission requests declined, no `write_file`
tool on the hosted agent) but change nothing. The reply is a turn of the thread
like any other (`mode: "chat"`, one `chat` sub-task), so a task sent next sees
the conversation in `thread_digest()`. In the viking transcript a chat turn is
written as `Chat:` rather than `Goal:`, and a thread that was only chat stays in
the chat list but out of the L0/L1 memory the agents are briefed with.

The composer asks the same rule as it is typed (`agent_classify_goal`, debounced)
and shows the answer as a chip - **Chat reply**, or the stages the task would
run (`Plan · Build`); one click flips chat and task for that message, and the
pick travels with the send (`agent_run_task { chat }`). The read is the
backend's, so what the chip says is what Send does.

### 1c. The live view - `agent-stream`

Every step used to be a shimmer until its result landed. Now the transport
streams what the agent does into `live.rs`, a **thread-local sink** (the CLI
call blocks on the thread that runs the step - the pipeline thread, a team
member's `spawn_blocking`, or the a2a handler after `a2a::watch()` - so no
handle is threaded through the transport). `agents.rs` brackets each call with
`live::begin(project, task, step, agent)` / `live::end()`; step `0` is the
planner or a team's coordinator. The sink coalesces text deltas to one
`agent-stream` event every 80 ms, emits tool changes at once, and ends with a
`done` snapshot the step's `agent-pipeline` result then replaces.

| Source                       | Text                                                                                            | Tools / files                                                                                                                                                                     |
| ---------------------------- | ----------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| ACP (Claude, Codex, Copilot) | `agent_message_chunk` deltas; `agent_message` upserts                                           | `tool_call` / `tool_call_update` - ACP `kind` (read/edit/delete/move/search/execute/…), `title`, `locations[].path`, a `diff` block's `path`; the `plan` update is the to-do list |
| Cursor (`stream-json`)       | `assistant` events with `timestamp_ms` and no `model_call_id` (the buffered copies are skipped) | `tool_call` started/completed: `readToolCall`, `writeToolCall`, `editToolCall`, `shellToolCall`, `grepToolCall`, `todoToolCall`… - kind from the name, path/command from `args`   |
| Antigravity (`--print`)      | stdout, line by line                                                                            | -                                                                                                                                                                                 |
| Hosted OpenPrompt agent      | each turn's text blocks                                                                         | `read_file` / `write_file` / `list_files` / `run_command` as they run                                                                                                             |

Cursor's `result.result` is the canonical answer once the stream ends
(`PrintStream::finish()`); Enhance and Commit go through the same fold, so they
are unaffected by the format change. An `edit`/`delete`/`move` with a path adds
the file to the step's touched-files list.

In the chat, the running step's row in the steps list shows its last tool
calls (`Read src/store.ts`, `Run \`cargo test\``, a shimmer while one is
going), the status line names the current activity (`Step 2 of 4 · Editing
src/agents.rs`), and a dashed block under the steps holds the words streamed so
far, the agent's to-do list and the files touched. Beside it, `GitContext`polls`git_info` every 2.5 s while the turn runs and lists the working-tree
files that changed since the turn began (`main · 3 files changed so far`,
settled to `3 files changed this turn` when it ends); the per-file diff
(`N files changed`) still lands after the run, from `track::scan`.

### 1d. Messages during a run

The composer stays open while a task runs. Send queues the message - it shows
in the chat as a queued user bubble with a Remove link - and it starts as the
next turn of the thread the moment the run ends (after any permission ask).
Stop is its own button beside Send while a task runs.

### 2. Stages - Plan, Build and Test, read from the message

Nothing in the composer picks stages; `infer_stages(goal)` reads them from the
text, and the chip shows the result before Send:

| Message                                                                                      | Stages                                 |
| -------------------------------------------------------------------------------------------- | -------------------------------------- |
| a plan asked for - "plan …", "outline …", "how should we …", "design …", "don't change …"    | `plan`                                 |
| a check asked for - "run the tests", "verify …", "check that …", "make sure …", "cargo test" | `test`                                 |
| an approval after a plan - "go ahead", "do it", "continue"                                   | `build`                                |
| a one-line edit - "fix typo in README", "rename foo to bar", "bump tauri to 2.1"             | `build` (`test` too if it names tests) |
| anything else                                                                                | `plan`, `build`                        |
| … that talks about tests, or is long enough nobody would ship it unchecked (≥ 30 words)      | `plan`, `build`, `test`                |

A caller may still name the stages (`agent_run_task { stages }` - `stages_in()`
then applies), which is how older settings and tests drive a run. `Stages::mode()`
turns the combination into the brief the agents work under - Build when anything
is written, Test when only verifying, Plan when only reading - carried on
`task.mode` next to `task.stages`:

| Stage | Off                                                                                                       | On                                                                                                                                                                                                  |
| ----- | --------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Plan  | No planner call: the goal runs as one step (`kind_of(goal)`).                                             | The planner reads the repo, writes a short plan (`task.plan`, shown folded on the turn) and splits the work into 1–5 steps. Alone, it is one read-only `plan` step that writes the plan.            |
| Build | Nothing is written: `prompt_agent_task_readonly()` drops the edit flags and the hosted `write_file` tool. | Full edit rights on the `code` steps.                                                                                                                                                               |
| Test  | No verification step.                                                                                     | A `test` step runs after Build - appended if the planner left it out - or, without Build, the run only verifies: `coerce_kinds()` turns any `code` step into `test` and the brief forbids features. |

The mode the combination sets is enforced at every layer, not just mentioned
in a prompt: Plan alone runs read-only (CLIs _without_ `--force`, `--yolo`,
`--trust`; the hosted agent refuses a stray `write_file`), Test alone keeps
edit rights (tests may need to build) but the brief forbids building features.

`mode_brief()` prepends the same contract to every executor prompt, so the
agent's own words match what the transport allows. `thread_digest()` adds the
previous turns of the conversation (goals + results, trimmed), so "now build
it" after a Plan turn knows which plan.

### 3. Plan

`plan()` asks the best available _reasoning_ agent to decompose the goal into
1–5 ordered sub-tasks, each tagged with a kind, replying with a strict JSON
array. `parse_plan()` is lenient - it takes everything between the first `[`
and the last `]`, so prose or code fences around the JSON don't matter;
`plan_prose()` keeps the words ahead of the array as the Plan stage's output.
If the planner answers something that isn't a plan, the goal runs as a single
`code` sub-task; if the planner hits a usage limit, planning itself fails over.

### 4. Route - Automatic means scored, not hard-coded

`ROUTES` in `agents.rs` still names a fitness order per kind (Claude-first for
reasoning/review, Cursor-first for code/test, Antigravity-first for docs and
research), but on **Automatic** it is one input to a score, not the answer.
`pick_ranked()` builds a `router::Candidate` for every connected agent and
picks the highest `router::score()`:

| Signal     | Where it comes from                                                                    | Effect                                                                                                                                                                   |
| ---------- | -------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Fit        | position on the kind's route (hosted agent: neutral)                                   | up to +40                                                                                                                                                                |
| Quota      | `gateway::headroom()` - % left on the tightest non-soft provider window                | −10 … +30; ≥ 95 % used means exhausted, skipped while anyone else can take it                                                                                            |
| Cost       | `router::model_tier()` of the model the agent would run (economy / standard / premium) | light steps prefer cheap tiers, heavy steps prefer premium - `router::complexity()` reads the ask (length, words like "refactor", "architecture", "migrate", "fix typo") |
| Preference | "Prioritize OpenPrompt" (only while the hosted agent has ≥ 20 % headroom)              | +40                                                                                                                                                                      |
| Spread     | steps this agent already carried in this run                                           | −15 per step (to −45), so a five-step run rotates through the connected agents rather than queueing on the first in the table                                            |
| Balance    | `gateway::recent_share()` - this agent's share of the last day's pipeline calls        | −80 × (share − 1/connected) when above its fair share: one provider that took every recent call yields to the next until the others have carried their part              |

A pinned agent (Build/Test model set in settings) skips the score, and is only
left when it has failed and failover is on. Then, per agent, `auto_model()`
picks _which_ model to run when no model is pinned: `router::pick_model()`
matches the step's complexity to the tiers the CLI offers (Haiku/Flash-class
for light steps, Opus/GPT-5-class for heavy ones, the CLI's default in
between). Every step records the model on `subtask.model`, and the UI shows
"Cursor · sonnet" so the pick is visible. A CLI can list a model its account
cannot run ("Cannot use this model"): `acp::is_model_error()` spots that reply,
the step is retried on the CLI's default, and the model is kept on the
binding's `unusableModels` so `offered_models()` never offers it again. On
print-mode CLIs `--model` goes _before_ the print flags - `agy --print` reads
the next argument as the prompt.

**The hosted agent (OpenPrompt → Bedrock) is metered per token, so its pick is
the cheapest fit.** `openprompt_agent::models()` reads the account's Bedrock
catalog (`GET /api/desktop/agent`, cached ten minutes) and
`router::pick_model_thrifty()` chooses the economy tier for light steps (Nova
Micro/Lite, Haiku), standard for normal ones (Sonnet, Nova Pro-class), premium
only for heavy ones (Opus, Nova Premier) - stepping _down_ a tier before ever
stepping up. `openprompt_agent::run()` sends the pick as `model` on the turn
and, because the route bills whatever the account slot says, points the slot
for that kind (`plan` / `code` / `test`) at it first - one `PUT` per change,
never per turn. A model pinned as `openprompt:<model>` on the Plan/Build/Test
row is sent as-is.

The gateway's **cooldown list** still steers: an agent that recently answered
with a limit error is routed _around_ while alternatives exist, and still used
when it's the only one left - a cooldown steers, it never blocks.

Installed = `acp::available_agent_ids()`, a PATH scan against the `AGENTS`
table (with the login shell's PATH, because a GUI app doesn't inherit it -
see `login_path()` in `acp.rs`).

### 5. Execute + relay (agent-to-agent communication)

Sub-tasks run in order. `subtask_prompt()` builds each executor's prompt from:

1. the mode brief (what this run may and may not do),
2. the persistent OpenViking context (L0 abstract + L1 overview) **plus the
   project index digest** Git Mode maintains (tech stack, evolution, work log,
   truncated to 4 000 chars) - one universal context across both modes,
3. the overall goal,
4. **every handoff/failover message earlier agents produced** - this message
   log _is_ the agent-to-agent channel; each agent sees the previous agents'
   results verbatim (capped at `HANDOFF_CHARS` = 4000 chars per message so the
   pipeline can't blow its own context windows),
5. its own sub-task instruction.

A finished sub-task's output becomes a `handoff` message addressed to the next
sub-task's agent and is appended to `task.messages`.

### 5b. Teams - named agents working a goal together

A project can define **team agents** (Settings → Team, the project sidebar, or
by typing `@NewName` in the composer and picking "New agent"): a name, a brief
("Frontend: owns `src/components`, React 19…"), and optionally a pinned agent
or model (`cursor:sonnet`) or a remote A2A URL. `@mention` two or more of them
and the goal runs as a team instead of a pipeline (`run_team()`):

1. **Round 1** - every mentioned agent gets the goal, its own brief, the
   roster (who else is on the team and what they own), and the mode brief. They
   run in parallel, each as its own step, and each is served over the A2A
   server too (`a2a.rs` - `assign_with()` carries the round's `kind`,
   `read_only` and model).
2. **Peer requests** - a member ends its report with `@QA: run the e2e suite
against the new endpoint` and `peer_requests()` turns each such line into a
   `request` message that becomes part of that peer's ask next round.
3. **Coordinator** - after a round, `coordinate()` asks a `review`-kind agent
   (routed like any other step) for a verdict: is the goal reached, a one-line
   summary, and what each member should do next. Its answer is a `review`
   message and `task.summary`.
4. **Next round** - members with work run again with the coordinator's ask,
   their peers' requests and `team_progress()` (everyone's latest output,
   trimmed). Idle members sit out. This repeats until the coordinator says done
   or `agentMode.teamRounds` (default 3, 1 in Plan mode) is spent; the last
   round's verdict is taken as final.

Each member's step accumulates its rounds (`#### Round N` sections); the UI
shows the coordinator's summary first and each member's report folded under it.
Plan mode makes every member read-only, Test mode gives every member a `test`
kind.

### 6. Failover (uninterrupted switching on usage limits)

Every agent error is classified by `acp::is_limit_error()` - a deliberately
broad phrase list covering how each provider says it (`rate limit`, `quota`,
`usage limit`, Claude's `hit your limit`, Codex's `usage_limit_reached`,
Cursor's `usage limit`, Antigravity's `RESOURCE_EXHAUSTED`, throttling, the
hosted agent's `HTTP 402/429` and the free plan's `used all of … allowance`,
…). A false positive is cheap: it just hands the sub-task to the next agent.
The hosted agent reports 402/429 as "Usage limit reached on the OpenPrompt
agent" for exactly this reason, so it is one more provider the run continues
past, not a special case.

"Continue when quota runs out" applies to **every activated provider** -
OpenPrompt, Claude, Codex, Cursor, Antigravity, Copilot - and not only in Agent
Mode: Enhance and commit messages go through `acp::oneshot()`, which orders the
connected CLIs and the hosted route ("Prioritize OpenPrompt" with headroom left
puts the hosted route first), records each outcome in the gateway, and on a
limit continues to the other side. With the toggle off only the first side
runs.

On a limit error, `execute()` picks the next agent on the sub-task's route
(`pick_agent()` skips everything already tried), records the attempt in
`subtask.attempts[]` with `limit: true`, and appends a `failover` message -
so the replacement agent is told the switch happened and receives the full
message log. Work continues with zero lost context. Non-limit errors also fail
over (a dead CLI shouldn't stall the pipeline) but are recorded as plain
errors. Only when every routed agent has failed is the sub-task marked
`failed`; the pipeline still continues with the remaining sub-tasks.

Cancellation (`agent_cancel_task`) sets `CANCEL: AtomicBool`; it's checked at
every sub-task boundary and before every attempt, and finished results are
kept.

### 7. Commit to OpenViking

`viking_commit()` persists the finished task following OpenViking's
file-system paradigm - a `viking://` tree of plain files with three levels per
entry, so future prompts load context on demand instead of wholesale:

```
~/.openprompt/viking/user/default/sessions/<projectId>/
├── .abstract.md    # L0 - ~100 tokens: one line per past task (newest 8)
├── .overview.md    # L1 - ~2k tokens: truncated transcripts (newest 4)
└── task-<ts>.md    # L2 - full transcript: goal, sub-tasks, outputs, messages
```

`viking_load()` puts L0+L1 into every planner and executor prompt; L2 stays on
disk. The store lives in the app data dir (not the repo), so it survives
deleted chats, new sessions, and different IDEs - the URI shown in the UI is
`viking://user/default/sessions/<projectId>/`. `agent_clear_context` deletes
the tree.

The flow is two-way: a committed task marks the project dirty, and the next
autosync folds the newest 20 `task-*.md` transcripts into the **universal
project index** (`context_files`, under their `viking://` URIs) - so Enhance
and search in Git Mode see what the agents did too.

### 8. The project index, for every agent (`mcp.rs`, `context/share.rs`)

An agent runs in one folder, but a project can be several (a frontend and a
backend). Two things give it the rest:

- **Every Agent Mode turn** carries a "Project context" section between the
  briefing and the conversation (`context::agent_context`): the project's
  folders with the working one marked, the part of the saved context the
  message is about (≤ 3 000 chars), and the lines of the indexed files - from
  any folder - that match it (≤ 8 000 chars in all). Nothing is added for a
  single-folder project with context off.
- **OpenPrompt's MCP server** - the app's own binary run as
  `openprompt --openprompt-mcp [--folder <path>]` - offers three read-only
  tools, cheapest first: `project_context` (folders + saved context, trimmed to
  a `focus`), `search_project` (where something is in the index - files of
  every folder, prompts, notes, agent transcripts - and the lines around it)
  and `read_project` (exact lines of one indexed file, prompt or note). ACP
  sessions get it in `session/new` `mcpServers` for Agent Mode runs (not
  Connect, Enhance or commit asks), and a read-only session may still call it.
  Cursor's print mode adds `--approve-mcps` so it can run the server without a
  prompt.

**Paying for the part a task needs (`context/focus.rs`).** The whole saved
context is a few thousand tokens, and handing it to every task - or every
Agent Mode message - meant paying that each time for mostly unrelated history.
So what goes out is chosen against the request, not cut at a length:

| Call                                          | What comes back                                                                                                                                                                                                                               |
| --------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `project_context { focus }`                   | Goal, instructions, stack and folders whole; the notes the focus names (others by title and `openprompt://note/<id>`); the hotspots it names; the latest 3 prompts plus up to 6 earlier ones about it (BM25 over prompt text). ≤ 6 000 chars. |
| `project_context` (no focus)                  | The overview: every note while they fit, top hotspots, the latest 5 prompts.                                                                                                                                                                  |
| `project_context { full: true }`              | Everything saved, as before (≤ 12 000 chars).                                                                                                                                                                                                 |
| `search_project { detail: "paths" }`          | One line per file: `path:line - the best matching line`.                                                                                                                                                                                      |
| `search_project` (default `snippets`)         | The lines around each match with their line numbers - the lines holding the most of the query's words first, ± 3 lines, ≤ 40 per file, ≤ 8 000 chars.                                                                                         |
| `search_project { detail: "chunks" }`         | The matching ~50-line chunks whole, as before.                                                                                                                                                                                                |
| `read_project { path, start_line, end_line }` | Lines of one file in the project's index (≤ 400 per call; fresh from disk when the file is still there), or a prompt, note or chat by its `openprompt://` path. A path relative to a project folder works when one indexed file ends with it. |

Matching is shared by all of them: identifiers count whole and split
(`deleteProject` also finds `delete_project`), filler words never match, and a
chunk scores by BM25, then by how many of the request's words it holds, then
recency. A file whose best chunk holds less than half the words the best file
holds is left out - one shared word is not the same subject. Enhance and the
commit-message / role-brief asks use the same focused digest and line excerpts
(without the tool hints: they have no tools to call).

The same server is registered once per IDE (Settings → Agents → _Project index
in your IDEs_, `settings.ideIndex`, on by default): Cursor and `cursor-agent`
(`~/.cursor/mcp.json`), Claude Code (`claude mcp add-json --scope user`), Codex
(only our `[mcp_servers.openprompt]` table in `~/.codex/config.toml`), VS Code
(`Code/User/mcp.json`), Antigravity and the `agy` CLI
(`~/.gemini/antigravity/mcp_config.json`, `~/.gemini/config/mcp_config.json`).
VS Code also gets `Code/User/prompts/openprompt.instructions.md` (`applyTo:
'**'`, so it rides along with every chat): VS Code shows a model MCP tools by
name only, in a "load before use" list, drops the server's instructions, and
Copilot tells the model its notes live in `/memories/` - without the file, "get
my name from my notes" never reached `project_context`. Codex and Antigravity
don't show a server's instructions either, so they get the same guidance as a
fenced `<!-- openprompt:start -->` block in their global rules - Codex's
`~/.codex/AGENTS.md`, and `~/.gemini/config/GEMINI.md` for the Antigravity IDE
and `agy` (checked: `agy` reads that file). It also says OpenPrompt notes are
not files on disk: without it, Antigravity searched the whole disk for "notes"
and read unrelated files. Claude Code and Cursor need none of this. Each of
these goes in and comes out with the server entry, and a user's own rules in
those files are left as written. JSON files are backed up before each change.

On Windows the IDEs run a copy of the app, `~/.openprompt/bin/openprompt-mcp.exe`,
not the app itself: an IDE keeps its server running while it is open and Windows
won't replace a running .exe, so pointing them at the app blocked `tauri dev`
from rebuilding it (and would block an update). Startup refreshes the copy -
renaming a running one aside, which Windows allows - re-registers any installed
IDE that lacks the entry, and repoints entries left by another copy of the app.
The server works out the project from the tool's `folder` argument, `--folder`,
the client's MCP roots, then its working directory. A folder inside a project
folder is that project, and so is a parent of a project's folders when only
that project sits below it (VS Code's agent passes the parent of a
multi-folder workspace). Anywhere that isn't a monitored project with context
on, it says so and returns nothing. Nothing is written into the repo.

**Telling the model where it stands.** A tool is only used when the model
thinks it needs it, and a generic "an index exists" did not make a frontend
session look before writing a `fetch` - asked for a page that queries "the
local server", Claude made up `/api/users` with the backend one project folder
away. So the server's `instructions` and the `project_context` /
`search_project` descriptions lead with the workspace's place in its project
(`context::workspace_scope`): _"This workspace (Frontend) is one folder of the
OpenPrompt project "Project-API". Its other folders are not in this workspace:
Backend: … (3 indexed files, JavaScript, Express). … Before writing code that
talks to another part of the project, call `search_project` for it instead of
guessing."_ Instructions are read once per session, so the server also polls
the store every 4 s and, when the project or its folders change - typically
the project created after the IDE session started - sends
`notifications/tools/list_changed` (it advertises `tools.listChanged`); the
client re-reads the descriptions. A session started before the server was
registered at all still needs a restart: clients read their MCP config when a
chat starts.

The clients do not see the same things, so each gets it a different way:

| Client                  | Server process                                 | Reads server instructions?                                    | Knows the workspace from                        |
| ----------------------- | ---------------------------------------------- | ------------------------------------------------------------- | ----------------------------------------------- |
| Claude Code             | one per chat, started in the workspace         | yes                                                           | its start directory                             |
| Codex                   | one per session, started in the workspace      | no - `~/.codex/AGENTS.md` block, tool descriptions            | its start directory                             |
| Cursor                  | **one for every window**, started outside them | yes, snapshotted per workspace (`~/.cursor/projects/*/mcps`)  | only the tool's `folder`                        |
| VS Code (Copilot)       | one per window                                 | no - `openprompt.instructions.md`; tools by name until loaded | its MCP roots; Copilot passes the parent folder |
| Antigravity IDE / `agy` | per window, started outside the workspace      | no - `GEMINI.md` block, tool descriptions                     | only the tool's `folder`                        |

So: a session whose workspace is known is told its own place (above). One
whose workspace is unknown - Cursor's shared server, Antigravity - is told
every project that spans several folders (`context::projects_scope`, at most
10), each folder with what it holds, and the model finds its own path in the
list; that list changes with the projects, and the same `tools/list_changed`
announces it. Home, the folders above it and drive roots never resolve to a
project: Cursor's server starts in one, and the "parent of one project's
folders" rule would have sent every window to the project below it. `folder`
is required on every tool, and a call without one is told to pass the
workspace rather than answered about the server's own start directory. The
static rules for the clients that never see instructions (the Codex and
Antigravity blocks, the VS Code instructions file) carry the same rule: call
`project_context` at the start of a task, and when it touches code outside the
workspace - an API it calls, routes, models, shared types - find it with
`search_project`; never invent endpoints.

The same rules hold on macOS and Windows (`paths::path_key`, `paths::spellings`,
`paths::home_keys`): folder matching ignores case on both - their default
volumes do, and macOS can hand a process its working directory in the case a
shell typed - and a workspace is also tried as the filesystem resolves it, so a
symlinked folder (`/var` is `/private/var` on macOS; a `~/Projects` link to
another disk) or a junction or `subst` drive on Windows reaches the project
stored under its real path. "Home" is `HOME` and, on Windows, `USERPROFILE` as
well. One thing is macOS's alone: opened straight from Downloads (App
Translocation) or from its disk image, the app runs from a path that vanishes
when it quits, so it does not register itself in any IDE then - Settings and
the project page say to move it to Applications (`install::exe_problem`).
Windows always registers its copy in `~/.openprompt/bin`, which stays put.

Each client's last connection and tool call is written by the server to
`~/.openprompt/mcp-clients/<ide>.json` (its `clientInfo.name` maps to the IDE:
`claude-code`, `cursor-vscode`, `codex-mcp-client`, `Visual Studio Code`…), and
Settings shows it under each IDE - _Last used 3m ago in Project-API_, _Not
connected yet_, or _Last call found no project_ - because "added" is not
"reached".

Sharing can be off (Settings → Agents → _Project index in your IDEs_), and an
installed IDE can lack the entry. The project's settings page then says so
above every section, with **Turn on** / **Add** (`IdeIndexNotice`), and
creating a project while sharing is off raises the same warning as a toast -
before, a project looked set up while its agents could not see past their own
folder, and nothing said why.

It is the same on macOS and Linux, where the IDEs run the app's own binary
(nothing locks a running one there). An AppImage registers `$APPIMAGE` - the
file itself - not `current_exe`, which is the image's temporary mount
(`paths::stable_exe`; the Claude Code hooks use it too).

## The transport (`acp.rs`)

Two routes, one shape - a prompt in, a text answer out:

- **ACP** (Claude, Codex, Copilot - `copilot --acp --stdio` needs no adapter):
  spawn the adapter, `initialize` (protocol v1 and v2
  spellings sent together), `session/new` with an absolute `cwd`,
  `session/prompt`, then pump `session/update` notifications
  (`agent_message_chunk` / `agent_message`) until v1's `stopReason` or v2's
  idle `state_update`. Permission requests are declined, unknown requests get
  a JSON-RPC error reply (an unanswered request would hang the turn). 120 s
  conversation budget.
- **Print mode** (Cursor, Antigravity): one subprocess,
  `<cli> <flags> <prompt>` in the project folder, stdout read line by line on
  a thread (stderr drained on another so a chatty CLI can't deadlock). Cursor
  runs with `--output-format stream-json --stream-partial-output`, and
  `PrintStream` folds the NDJSON into the answer while feeding the live view;
  Antigravity's plain stdout streams as it lands.

`prompt_agent(agent_id, cwd, text)` is the orchestrator's entry point: it
honours the command Settings bound (when it's the same agent) and otherwise
discovers the same command Connect would have stored.

## The UI (`agent-mode-view.tsx`)

Built on Vercel AI Elements, rendered as a chat:

- **Header strip** - roster badges (installed agents solid, missing ones
  dimmed), a **New chat** button (drops the finished conversation, keeps the
  remembered context), the **Usage** toggle, the OpenViking chip
  (`N tasks remembered`, clear, re-detect).
- **Inline connect** - with an empty roster the conversation area shows the
  same `AgentSetup` interface Settings uses, so agents are connected in place;
  it is one shared roster, an agent connected here also runs Enhance/Commit.
- **Usage panel** (toggled) - one card per agent, each with the provider's
  own live gauges (label + reset countdown, bar, "% used" - the layout each
  tool's own usage screen uses), the subscription plan badge, prompts
  captured today/this week, pipeline calls, limit hits, and a red
  "quota over" / amber "cooling" badge while the agent sits out routing.
  All four agents report real percentages now - see the source table below.
  On top sits the **Token saver** card ([rtk](https://github.com/rtk-ai/rtk)):
  when the `rtk` binary is installed, one click runs `rtk init` for every
  connected agent (Claude/Codex/Cursor globally, Antigravity per project), so
  their bash output is compressed 60–90% before it hits the context window -
  the windows above fill slower. The card shows `rtk gain`'s savings dashboard
  while enabled; Disable runs `rtk init -g --uninstall`.
- **`Conversation`** - the goal as the user `Message`; the run as the
  assistant turn, built to be scanned top-down:
  1. one status line - a mode chip (`Plan` / `Build · team`), then either the
     live state (`Planning…`, `Step 2 of 4 · Editing src/agents.rs`,
     `Round 2 · Run \`npm test\``) or the outcome (`Built by Cursor, Claude · 3
     steps · 48s`, `Planned by Claude · switch to Build to run it`, `2 of 4 steps
     failed`);
  2. the result - the plan as markdown, the coordinator's summary for a team,
     or the last step's report - expanded;
  3. the steps `ChainOfThought` (kind icon, `Cursor · sonnet`, failover chips,
     the running step's last tool calls), open while running, folded once done;
  4. while a step runs, `LiveStep` - the agent's words streamed so far, its
     to-do list, the files it has touched;
  5. earlier steps' / each member's reports as collapsed `Task`s;
  6. `GitContext` - the branch and the working-tree files changed since the
     turn began, live; then `N files changed` with the per-file diff, or `No
files changed.`;
  7. `Details · 12.4k tokens · 5 messages` - token split per step and the
     agent-to-agent channel (handoffs, requests, reviews, failovers).
     A **chat turn** (`ChatTurn`) is just the reply, streamed, with who answered
     under it - no chip, steps or file changes.
- **`PromptInput`** - one chip in the footer saying what Send will do with
  the draft: **Chat reply**, or the stages read from it (`Plan · Build`); click
  to flip chat and task. Above it the pre-run notes (`PreflightNotes`); `@`
  autocomplete over the team roster with "New agent …" when the typed name
  matches nobody; Enter-to-send; a Stop button beside Send while a task runs
  (Send then queues the message). The textarea is never disabled - a greyed
  composer read as a hung app - so with no CLI or no folder the placeholder
  says so and Send explains on press.

The component holds no pipeline logic: state = last `agent-pipeline` payload
(filtered by `projectId`), the `agent-stream` snapshots of the steps in flight
(keyed `taskId:step`, dropped when the step's result lands), plus one
`agent_mode_status` fetch on mount/refresh.

## The usage gateway (`gateway.rs`)

The observability + resiliency slice of an "agent gateway" (the idea
[agentgateway](https://github.com/agentgateway/agentgateway) applies to fleet
traffic), scaled to one desktop app. Every number comes from the user's own
sign-in, read the same way each tool's own usage screen (and the community
usage monitors) read it - nothing is sent anywhere except the provider that
issued the credential.

| Agent       | Plan                                                                                                                                     | Live limit windows (all with used-% + reset time)                                                                                                                                                                                                                                                                                                                                      |
| ----------- | ---------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Codex       | `rate_limits.plan_type` from the newest session, else the `chatgpt_plan_type` claim in `~/.codex/auth.json`'s id-token (decoded offline) | The provider's own `rate_limits` snapshot in `~/.codex/sessions/**` - 5-hour + weekly windows (cached 60 s)                                                                                                                                                                                                                                                                            |
| Claude      | `oauthAccount.organizationType` in `~/.claude.json` (`claude_pro` → "Pro")                                                               | Anthropic's usage endpoint (the one behind Claude Code's `/usage` screen), authenticated with the OAuth token from `~/.claude/.credentials.json` or the macOS keychain: current session (5-hour) + weekly, plus per-model weekly buckets on plans that have them. Fallback when unreachable (API-key sign-in, offline): tokens **measured** from `~/.claude/projects/**` session logs. |
| Cursor      | `membershipType` from the same response (`pro_plus` → "Pro+")                                                                            | The dashboard's `usage-summary` endpoint, authenticated with the session token the IDE keeps in its local `state.vscdb`: monthly included-usage %, the named-model sub-pool %, billing-cycle reset.                                                                                                                                                                                    |
| Antigravity | `planName` from the IDE's `GetUserStatus`                                                                                                | The Antigravity language server's quota summary on 127.0.0.1 (port + CSRF token from its process args): 5-hour + weekly buckets per model pool (Gemini, Claude/GPT). Requires the IDE to be running.                                                                                                                                                                                   |

Live snapshots are cached 5 minutes (Anthropic's endpoint rate-limits harder
polling), failures retry after 1 minute. Every pipeline call's outcome
(`ok` / `limit` / `error`) is appended to `~/.openprompt/agent-usage.json`,
trimmed to 7 days; a `limit` outcome starts a 30-minute cooldown.
**Quota-over is detected proactively for every agent**: when a provider
window shows ≥ 95 % used, the agent counts as exhausted until the provider's
reset time - so sub-tasks switch to another agent _before_ a call fails, not
only after. Sub-pool windows (Claude's per-model buckets, Cursor's
named-model pool, Antigravity's third-party pool) are _soft_: they render as
gauges but never exhaust the whole agent, since other models keep working.
`gateway::cooling()` (recorded cooldowns + provider-reported exhaustion)
feeds `pick_agent()`; the Usage panel shows a red "quota over · resets in …"
badge for the provider-reported case and an amber "cooling" badge for the
error-driven one. `gateway::usage()` assembles the per-agent rows and rides
along in `agent_mode_status`.

## Testing

`cargo test --lib agents` / `cargo test --lib router` / `cargo test --lib acp`
/ `cargo test --lib live` cover the pure logic: chat-or-task classification
(`chat_or_task`), Cursor stream-json folding (`print_stream_folds_ndjson`), the
per-thread live sink, mode resolution and kind coercion, scored routing (fit,
quota, cost tier, preference, spread) and failover order, complexity and model
tier heuristics, peer-request and verdict parsing, lenient plan parsing, the
relay prompt carrying mode brief + goal + context + handoffs, limit-error
classification, command resolution, and "disconnected means no command". Two `#[ignore]`d tests in `acp.rs` run the
real handshake and a real commit-message ask against a signed-in CLI:
`cargo test -- --ignored real_agent --nocapture`.
