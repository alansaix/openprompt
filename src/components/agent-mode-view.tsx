import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  BotIcon,
  BrainIcon,
  CodeIcon,
  DatabaseIcon,
  EyeIcon,
  FileTextIcon,
  FlaskConicalIcon,
  GaugeIcon,
  ListTodoIcon,
  RefreshCwIcon,
  SearchIcon,
  TimerIcon,
  Trash2Icon,
  XCircleIcon,
} from 'lucide-react';
import { toast } from 'sonner';

import {
  ChainOfThought,
  ChainOfThoughtContent,
  ChainOfThoughtHeader,
  ChainOfThoughtSearchResult,
  ChainOfThoughtSearchResults,
  ChainOfThoughtStep,
} from '@/components/ai-elements/chain-of-thought';
import {
  Conversation,
  ConversationContent,
  ConversationEmptyState,
  ConversationScrollButton,
} from '@/components/ai-elements/conversation';
import { Message, MessageContent, MessageResponse } from '@/components/ai-elements/message';
import {
  PromptInput,
  PromptInputBody,
  PromptInputFooter,
  PromptInputSubmit,
  PromptInputTextarea,
  PromptInputTools,
  type PromptInputMessage,
} from '@/components/ai-elements/prompt-input';
import { Shimmer } from '@/components/ai-elements/shimmer';
import { Task, TaskContent, TaskTrigger } from '@/components/ai-elements/task';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import {
  agentModeStatus,
  cancelAgentTask,
  clearAgentContext,
  runAgentTask,
  type AgentModeStatus,
  type AgentSubTask,
  type AgentTask,
  type AgentUsage,
} from '@/store';

/** Display names for the pipeline agents (mirrors AGENTS in acp.rs). */
const AGENT_LABELS: Record<string, string> = {
  claude: 'Claude',
  codex: 'Codex',
  cursor: 'Cursor',
  antigravity: 'Antigravity',
  pipeline: 'Pipeline',
  openviking: 'OpenViking',
};
/** Roster order, matching the AGENTS table in acp.rs. */
const AGENT_IDS = ['claude', 'codex', 'cursor', 'antigravity'] as const;
const label = (id: string | null | undefined) => (id ? (AGENT_LABELS[id] ?? id) : '—');

/** Icon per sub-task kind, for the chain-of-thought steps. */
const KIND_ICONS = {
  reasoning: BrainIcon,
  code: CodeIcon,
  test: FlaskConicalIcon,
  review: EyeIcon,
  docs: FileTextIcon,
  research: SearchIcon,
} as Record<string, typeof BrainIcon>;

/**
 * Agent Mode: run one task through the collaborative pipeline, rendered as a
 * chat (Vercel AI Elements). The goal is the user message; the pipeline's
 * plan, hand-offs and failovers stream back as the assistant turn — a
 * chain-of-thought of routed sub-tasks, each result rendered as markdown.
 *
 * Everything shown is a render of backend state: the `agent-pipeline` event
 * carries the whole task on every transition, so no pipeline logic lives here.
 */
export function AgentModeView({ projectId, folder }: { projectId: string; folder: string }) {
  const [status, setStatus] = React.useState<AgentModeStatus | null>(null);
  const [task, setTask] = React.useState<AgentTask | null>(null);
  const [starting, setStarting] = React.useState(false);
  const [showUsage, setShowUsage] = React.useState(false);

  const refresh = React.useCallback(() => {
    agentModeStatus(projectId)
      .then(s => {
        setStatus(s);
        // adopt the backend's task unless it belongs to another project
        setTask(t => {
          const next = s.task && s.task.projectId === projectId ? s.task : null;
          return next ?? (t && t.projectId === projectId ? t : null);
        });
      })
      .catch(e => toast.error(String(e)));
  }, [projectId]);

  React.useEffect(() => {
    refresh();
  }, [refresh]);

  React.useEffect(() => {
    let alive = true;
    const un = listen<AgentTask>('agent-pipeline', e => {
      if (!alive || e.payload.projectId !== projectId) return;
      setTask(e.payload);
      // a finished run changes the persisted context — refetch its summary
      if (e.payload.phase !== 'planning' && e.payload.phase !== 'running') refresh();
    });
    return () => {
      alive = false;
      un.then(f => f());
    };
  }, [projectId, refresh]);

  const running = task?.phase === 'planning' || task?.phase === 'running';
  const available = status?.available ?? [];
  const canRun = available.length > 0 && !!folder && !running && !starting;

  const start = async (goal: string) => {
    setStarting(true);
    try {
      await runAgentTask(projectId, folder, goal);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setStarting(false);
    }
  };

  const submit = (message: PromptInputMessage) => {
    const goal = message.text.trim();
    if (!goal || !canRun) return;
    void start(goal);
  };

  const clearContext = async () => {
    try {
      const r = await clearAgentContext(projectId);
      toast(`Cleared ${r.cleared} context file(s)`);
      refresh();
    } catch (e) {
      toast.error(String(e));
    }
  };

  if (!status) {
    return (
      <div className="flex flex-1 items-center justify-center p-12">
        <Shimmer className="text-sm">Checking which agents can run here…</Shimmer>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Roster + persistent OpenViking context, one slim strip */}
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b bg-card px-3 py-2">
        <BotIcon className="size-4 shrink-0 opacity-70" />
        <span className="text-sm font-medium">Agent pipeline</span>
        {AGENT_IDS.map(id => (
          <Badge
            key={id}
            variant="outline"
            className={cn('font-normal', !available.includes(id) && 'opacity-40')}
            title={
              available.includes(id)
                ? `${label(id)} is installed and can take sub-tasks`
                : `${label(id)} isn't installed — sub-tasks fail over past it`
            }
          >
            {label(id)}
          </Badge>
        ))}
        <div className="ml-auto flex items-center gap-1.5">
          <Button
            variant={showUsage ? 'secondary' : 'ghost'}
            size="sm"
            className="h-7 gap-1.5 px-2 text-xs text-muted-foreground"
            title="Per-agent usage: plan, limit windows, activity and cooldowns"
            onClick={() => setShowUsage(v => !v)}
          >
            <GaugeIcon className="size-3.5" />
            Usage
          </Button>
          <Badge
            variant="outline"
            className="max-w-56 gap-1.5 font-normal text-muted-foreground"
            title={`${status.contextUri} — persistent agent context (OpenViking), reloaded in every run and every new session`}
          >
            <DatabaseIcon className="size-3" />
            <span className="truncate">
              {status.contextTasks} task{status.contextTasks === 1 ? '' : 's'} remembered
            </span>
          </Badge>
          {status.contextTasks > 0 && (
            <Button
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground"
              title="Forget the persisted agent context for this project"
              onClick={clearContext}
            >
              <Trash2Icon />
            </Button>
          )}
          <Button
            variant="ghost"
            size="icon"
            className="size-7 text-muted-foreground"
            title="Re-detect installed agents"
            onClick={refresh}
          >
            <RefreshCwIcon />
          </Button>
        </div>
      </div>

      {/* Per-agent usage: plan, provider windows, activity, cooldowns */}
      {showUsage && (
        <div className="grid shrink-0 grid-cols-1 gap-2 border-b bg-muted/30 p-3 sm:grid-cols-2 xl:grid-cols-4">
          {status.usage.map(u => (
            <UsageCard key={u.id} usage={u} />
          ))}
        </div>
      )}

      {/* The run, as a conversation */}
      <Conversation className="min-h-0 flex-1">
        <ConversationContent className="mx-auto w-full max-w-3xl">
          {task ? (
            <>
              <Message from="user">
                <MessageContent>{task.goal}</MessageContent>
              </Message>
              <Message from="assistant">
                <div className="w-full min-w-0 space-y-3">
                  <PipelineTurn task={task} />
                </div>
              </Message>
            </>
          ) : (
            <ConversationEmptyState
              icon={<BotIcon className="size-8" />}
              title="Run a task with all your agents"
              description="Describe a task below. It's planned, split into sub-tasks and routed to the best model for each kind — Claude plans and reviews, Cursor and Codex write code, Antigravity handles docs and research. If an agent hits its usage limit, the sub-task continues on the next one with full context."
            >
              {status.contextAbstract.trim() ? (
                <div className="mt-2 w-full max-w-md space-y-1 text-left">
                  <p className="text-xs font-medium uppercase tracking-wide text-muted-foreground">
                    Remembered from earlier sessions
                  </p>
                  <pre className="max-h-28 overflow-y-auto whitespace-pre-wrap rounded-lg border bg-card px-3 py-2 text-xs text-muted-foreground">
                    {status.contextAbstract.trim()}
                  </pre>
                </div>
              ) : null}
            </ConversationEmptyState>
          )}
        </ConversationContent>
        <ConversationScrollButton />
      </Conversation>

      {/* Composer */}
      <div className="shrink-0 border-t bg-card p-3">
        <div className="mx-auto w-full max-w-3xl">
          <PromptInput onSubmit={submit}>
            <PromptInputBody>
              <PromptInputTextarea
                placeholder={
                  available.length === 0
                    ? 'No agent CLI installed — connect one in Settings first.'
                    : !folder
                      ? 'Link a folder to this project — the agents run inside it.'
                      : 'Describe a task — it will be planned, split and routed automatically.'
                }
                disabled={available.length === 0 || !folder || running}
              />
            </PromptInputBody>
            <PromptInputFooter>
              <PromptInputTools>
                <p className="px-1 text-xs text-muted-foreground">
                  Claude plans · Cursor &amp; Codex code · Antigravity researches — automatic
                  failover on usage limits
                </p>
              </PromptInputTools>
              <PromptInputSubmit
                status={running ? 'streaming' : starting ? 'submitted' : undefined}
                disabled={!running && !canRun}
                onStop={
                  running ? () => cancelAgentTask().catch(e => toast.error(String(e))) : undefined
                }
              />
            </PromptInputFooter>
          </PromptInput>
        </div>
      </div>
    </div>
  );
}

/** The assistant's side of the run: chain-of-thought of routed sub-tasks,
 *  then each result as markdown, then the raw agent-to-agent channel. */
function PipelineTurn({ task }: { task: AgentTask }) {
  const running = task.phase === 'planning' || task.phase === 'running';
  const seconds =
    task.finishedAt && task.finishedAt > task.startedAt
      ? Math.max(1, Math.round((task.finishedAt - task.startedAt) / 1000))
      : null;

  return (
    <>
      <ChainOfThought defaultOpen>
        <ChainOfThoughtHeader>
          {task.phase === 'planning'
            ? 'Planning the pipeline…'
            : `Pipeline — ${task.subtasks.length} sub-task${task.subtasks.length === 1 ? '' : 's'}, planned by ${label(task.planner)}`}
        </ChainOfThoughtHeader>
        <ChainOfThoughtContent>
          {task.phase === 'planning' && (
            <ChainOfThoughtStep
              icon={BrainIcon}
              label={<Shimmer>Decomposing the task into routed sub-tasks…</Shimmer>}
              status="active"
            />
          )}
          {task.subtasks.map(st => (
            <SubTaskStep key={st.id} subtask={st} />
          ))}
          {task.messages
            .filter(m => m.kind === 'context')
            .map((m, i) => (
              <ChainOfThoughtStep
                key={`ctx-${i}`}
                icon={DatabaseIcon}
                label="Committed to the OpenViking context"
                description={m.text}
                status="complete"
              />
            ))}
        </ChainOfThoughtContent>
      </ChainOfThought>

      {/* Results, as they land */}
      {task.subtasks
        .filter(st => st.output)
        .map(st => (
          <Task key={st.id} defaultOpen={st.status === 'running' || task.phase !== 'running'}>
            <TaskTrigger title={`${st.id}. ${st.title} — ${label(st.agent)}`} />
            <TaskContent>
              <MessageResponse className="text-sm">{st.output}</MessageResponse>
            </TaskContent>
          </Task>
        ))}

      {/* The raw agent-to-agent channel, for the curious */}
      {task.messages.length > 0 && (
        <Task defaultOpen={false}>
          <TaskTrigger title={`Agent-to-agent messages (${task.messages.length})`} />
          <TaskContent>
            <div className="divide-y rounded-lg border bg-card">
              {task.messages.map((m, i) => (
                <div key={i} className="space-y-0.5 px-3 py-2">
                  <p className="text-xs text-muted-foreground">
                    <span className="font-medium text-foreground">{label(m.from)}</span>
                    {' → '}
                    <span className="font-medium text-foreground">{label(m.to)}</span>
                    <Badge
                      variant={
                        m.kind === 'failover' || m.kind === 'error' ? 'destructive' : 'outline'
                      }
                      className="ml-1.5 h-4 px-1.5 text-[10px] font-normal"
                    >
                      {m.kind}
                    </Badge>
                  </p>
                  <p className="line-clamp-4 whitespace-pre-wrap text-xs leading-relaxed text-muted-foreground">
                    {m.text}
                  </p>
                </div>
              ))}
            </div>
          </TaskContent>
        </Task>
      )}

      {/* Outcome line */}
      {!running && (
        <p
          className={cn(
            'text-sm',
            task.phase === 'error' ? 'text-destructive' : 'text-muted-foreground'
          )}
        >
          {task.phase === 'done' &&
            `Done${seconds ? ` in ${seconds}s` : ''} — context saved for the next session.`}
          {task.phase === 'cancelled' && 'Cancelled — finished sub-tasks were kept and saved.'}
          {task.phase === 'error' && (task.error ?? 'The pipeline failed.')}
        </p>
      )}
    </>
  );
}

/** One routed sub-task as a chain-of-thought step: kind icon, live status,
 *  the agent it's on, and a chip per failover attempt. */
function SubTaskStep({ subtask: st }: { subtask: AgentSubTask }) {
  const failed = st.status === 'failed';
  const Icon = failed ? XCircleIcon : (KIND_ICONS[st.kind] ?? ListTodoIcon);
  const status =
    st.status === 'done' || failed ? 'complete' : st.status === 'running' ? 'active' : 'pending';
  const limitSwitches = st.attempts.filter(a => a.limit).length;

  return (
    <ChainOfThoughtStep
      className={cn(failed && 'text-destructive')}
      icon={Icon}
      label={
        st.status === 'running' ? (
          <Shimmer>{`${st.id}. ${st.title} — running on ${label(st.agent)}`}</Shimmer>
        ) : (
          `${st.id}. ${st.title}`
        )
      }
      description={
        failed
          ? 'Every routed agent failed — see attempts below.'
          : `${st.kind} · ${label(st.agent)}${limitSwitches ? ` · continued after ${limitSwitches} usage-limit switch${limitSwitches === 1 ? '' : 'es'}` : ''}`
      }
      status={status}
    >
      {st.attempts.length > 0 && (
        <ChainOfThoughtSearchResults>
          {st.attempts.map((a, i) => (
            <ChainOfThoughtSearchResult
              key={i}
              className={a.limit ? 'text-amber-600' : 'text-destructive'}
              title={a.error}
            >
              {label(a.agent)}: {a.limit ? 'usage limit' : 'error'}
            </ChainOfThoughtSearchResult>
          ))}
        </ChainOfThoughtSearchResults>
      )}
    </ChainOfThoughtStep>
  );
}

/** "in 2h 15m" — how long until an epoch-ms timestamp. */
function untilText(at: number) {
  const mins = Math.max(1, Math.round((at - Date.now()) / 60_000));
  if (mins >= 24 * 60) return `in ${Math.round(mins / (24 * 60))}d`;
  if (mins >= 60) return `in ${Math.floor(mins / 60)}h ${mins % 60}m`;
  return `in ${mins}m`;
}

/** 1234 → "1.2k", 3400000 → "3.4M" — token counts at a glance. */
function fmtTokens(n: number) {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

/** One provider-reported limit window as a labelled gauge — label and reset
 *  countdown on the left, the bar in the middle, "% used" on the right (the
 *  layout each provider's own usage screen uses). */
function UsageBar({ label: name, usedPercent, resetsAt }: AgentUsage['windows'][number]) {
  const pct = Math.min(100, Math.max(0, usedPercent));
  const shown = pct > 0 && pct < 1 ? '<1' : String(Math.round(pct));
  return (
    <div className="flex items-center gap-2.5">
      <div className="w-32 shrink-0 leading-tight">
        <div className="truncate text-[11px]" title={name}>
          {name}
        </div>
        {resetsAt != null && (
          <div className="text-[10px] text-muted-foreground">resets {untilText(resetsAt)}</div>
        )}
      </div>
      <div className="h-1.5 min-w-0 flex-1 overflow-hidden rounded-full bg-muted">
        <div
          className={cn(
            'h-full rounded-full transition-[width]',
            pct >= 90 ? 'bg-destructive' : pct >= 70 ? 'bg-amber-500' : 'bg-primary'
          )}
          style={{ width: `${Math.max(pct, 1.5)}%` }}
        />
      </div>
      <span className="w-14 shrink-0 text-right text-[11px] text-muted-foreground">
        {shown}% used
      </span>
    </div>
  );
}

/**
 * One agent's usage as the gateway sees it: the subscription plan, the
 * provider's own rate-limit gauges (every agent has a live source — Codex's
 * session snapshot, Claude's usage endpoint, Cursor's dashboard summary,
 * Antigravity's local language server), activity counts, and the
 * limit-cooldown routing steers around.
 */
function UsageCard({ usage: u }: { usage: AgentUsage }) {
  const now = Date.now();
  const exhausted = u.exhaustedUntil != null && u.exhaustedUntil > now;
  const cooling = !exhausted && u.cooldownUntil != null && u.cooldownUntil > now;
  return (
    <div className={cn('space-y-2 rounded-lg border bg-card p-3', !u.installed && 'opacity-50')}>
      <div className="flex items-center gap-1.5">
        <span className="text-sm font-medium">{u.label}</span>
        <Badge variant="secondary" className="h-4.5 px-1.5 text-[10px] font-normal">
          {u.plan ? `${u.plan} plan` : u.installed ? 'plan not reported' : 'not installed'}
        </Badge>
        {exhausted && (
          <Badge
            variant="destructive"
            className="ml-auto h-4.5 gap-1 px-1.5 text-[10px] font-normal"
            title="The provider reports this quota as used up — sub-tasks route to other agents until it resets"
          >
            <TimerIcon className="size-2.5" />
            quota over · resets {untilText(u.exhaustedUntil!)}
          </Badge>
        )}
        {cooling && (
          <Badge
            variant="outline"
            className="ml-auto h-4.5 gap-1 border-amber-500/50 px-1.5 text-[10px] font-normal text-amber-600"
            title="Hit a usage limit — sub-tasks route to other agents until this passes"
          >
            <TimerIcon className="size-2.5" />
            cooling {untilText(u.cooldownUntil!)}
          </Badge>
        )}
      </div>

      {u.windows.length > 0 ? (
        u.windows.map((w, i) => <UsageBar key={i} {...w} />)
      ) : u.measured ? (
        // no published budget → the actual measurement, from the tool's own logs
        <div className="space-y-0.5 text-[11px] text-muted-foreground">
          <div className="flex items-baseline justify-between">
            <span>5-hour window</span>
            <span className="font-medium text-foreground">
              {fmtTokens(u.measured.tokens5h)} tokens · {u.measured.requests5h} call
              {u.measured.requests5h === 1 ? '' : 's'}
            </span>
          </div>
          <div className="flex items-baseline justify-between">
            <span>this week</span>
            <span className="font-medium text-foreground">
              {fmtTokens(u.measured.tokens7d)} tokens · {u.measured.requests7d} call
              {u.measured.requests7d === 1 ? '' : 's'}
            </span>
          </div>
          <p className="pt-0.5 leading-relaxed">
            Measured from the tool&apos;s own session logs — the provider publishes no numeric
            budget, so this is real usage without a percentage.
          </p>
        </div>
      ) : (
        <p className="text-[11px] leading-relaxed text-muted-foreground">
          Limit type: {u.limitKinds}.{' '}
          {!u.installed
            ? 'Install the CLI to include it in the pipeline.'
            : u.id === 'antigravity'
              ? 'Live usage is read from the Antigravity IDE — open it and the gauges appear here.'
              : u.id === 'codex'
                ? 'Gauges appear after the first Codex session reports its rate-limit snapshot.'
                : 'No live usage right now — sign in to the tool and the gauges appear here.'}
        </p>
      )}

      <p className="text-[11px] text-muted-foreground">
        {u.prompts24h} prompt{u.prompts24h === 1 ? '' : 's'} today · {u.prompts7d} this week
        {u.pipelineCalls7d > 0 &&
          ` · ${u.pipelineCalls7d} pipeline call${u.pipelineCalls7d === 1 ? '' : 's'}`}
        {u.limitHits7d > 0 && (
          <span className="text-amber-600">
            {' '}
            · {u.limitHits7d} limit hit{u.limitHits7d === 1 ? '' : 's'}
          </span>
        )}
      </p>
    </div>
  );
}
