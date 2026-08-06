import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  BotIcon,
  BrainIcon,
  CodeIcon,
  CoinsIcon,
  DatabaseIcon,
  EyeIcon,
  FileTextIcon,
  FlaskConicalIcon,
  GaugeIcon,
  ListTodoIcon,
  MessageSquarePlusIcon,
  RefreshCwIcon,
  SearchIcon,
  TimerIcon,
  SparklesIcon,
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
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { AgentSetup } from '@/components/agent-setup';
import {
  agentModeStatus,
  cancelAgentTask,
  clearAgentContext,
  enhanceAgentDraft,
  newAgentChat,
  rtkDisable,
  rtkEnable,
  rtkStatus,
  runAgentTask,
  type AgentModeStatus,
  type AgentSubTask,
  type AgentTask,
  type AgentUsage,
  type RtkStatus,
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
  const [clearOpen, setClearOpen] = React.useState(false);
  const [clearing, setClearing] = React.useState(false);
  const [rtk, setRtk] = React.useState<RtkStatus | null>(null);
  const [rtkBusy, setRtkBusy] = React.useState(false);
  // controlled composer draft, so Smart Enhance can rewrite it in place
  const [draft, setDraft] = React.useState('');
  const [enhancing, setEnhancing] = React.useState(false);

  // token saver: fetched when the usage panel opens, not on every render
  React.useEffect(() => {
    if (showUsage) {
      rtkStatus()
        .then(setRtk)
        .catch(() => setRtk(null));
    }
  }, [showUsage]);

  const enableRtk = async () => {
    setRtkBusy(true);
    try {
      const r = await rtkEnable(folder || null);
      const failed = Object.entries(r.agents).filter(([, v]) => v !== 'ok');
      if (failed.length === 0) toast('rtk hooks installed for every connected agent');
      else failed.forEach(([id, v]) => toast.warning(`${id}: ${v}`));
      setRtk(r.status);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setRtkBusy(false);
    }
  };

  const disableRtk = async () => {
    setRtkBusy(true);
    try {
      const r = await rtkDisable();
      setRtk(r.status);
      toast('rtk hooks removed');
    } catch (e) {
      toast.error(String(e));
    } finally {
      setRtkBusy(false);
    }
  };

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
  // Who's working right now — planner while planning, the running sub-task's
  // agent once the pipeline is underway. Idle = nothing highlighted.
  const activeAgent =
    task?.phase === 'planning'
      ? task.planner
      : task?.phase === 'running'
        ? (task.subtasks.find(s => s.status === 'running')?.agent ?? null)
        : null;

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
    setDraft('');
    void start(goal);
  };

  // Same Smart Enhance the tray offers for outside apps, on the in-app draft.
  const enhanceDraft = async () => {
    const text = draft.trim();
    if (!text || enhancing) return;
    setEnhancing(true);
    try {
      const r = await enhanceAgentDraft(projectId, folder, text);
      setDraft(r.text);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setEnhancing(false);
    }
  };

  const clearContext = async () => {
    setClearing(true);
    try {
      const r = await clearAgentContext(projectId);
      toast(`Cleared ${r.cleared} context file(s)`);
      setClearOpen(false);
      refresh();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setClearing(false);
    }
  };

  // fresh conversation, same remembered context (viking is untouched)
  const newChat = async () => {
    try {
      await newAgentChat();
      setTask(null);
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
        {AGENT_IDS.map(id => {
          const on = available.includes(id);
          const active = activeAgent === id;
          return (
            <Badge
              key={id}
              variant={active ? 'secondary' : 'outline'}
              className={cn(
                'h-6 rounded-sm px-2 text-sm font-normal',
                active && 'gap-1.5 border-primary/30 bg-primary/10 text-foreground',
                !on && 'opacity-40'
              )}
              title={
                active
                  ? `${label(id)} is working on this task`
                  : on
                    ? `${label(id)} is connected and can take sub-tasks`
                    : `${label(id)} isn't connected — sub-tasks fail over past it`
              }
            >
              {active && (
                <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden />
              )}
              {label(id)}
            </Badge>
          );
        })}
        <div className="ml-auto flex items-center gap-1.5">
          {task && !running && (
            <Button
              variant="ghost"
              size="sm"
              className="h-7 gap-1.5 px-2 text-sm text-muted-foreground"
              title="Start a fresh conversation — the remembered context is kept"
              onClick={() => void newChat()}
            >
              <MessageSquarePlusIcon className="size-3.5" />
              New chat
            </Button>
          )}
          <Button
            variant={showUsage ? 'secondary' : 'ghost'}
            size="sm"
            className="h-7 gap-1.5 px-2 text-sm text-muted-foreground"
            title="Per-agent usage: plan, limit windows, activity and cooldowns"
            onClick={() => setShowUsage(v => !v)}
          >
            <GaugeIcon className="size-3.5" />
            Usage
          </Button>
          <Badge
            variant="outline"
            className="h-6 gap-1.5 rounded-sm px-2 text-sm font-normal text-muted-foreground"
            title={`${status.contextUri} — persistent agent context, reloaded every run`}
          >
            <DatabaseIcon className="size-3.5" />
            {status.contextTasks} saved
          </Badge>
          {status.contextTasks > 0 && (
            <Button
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground"
              title="Clear saved agent context"
              onClick={() => setClearOpen(true)}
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

      <AlertDialog open={clearOpen} onOpenChange={open => !clearing && setClearOpen(open)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Clear saved context?</AlertDialogTitle>
            <AlertDialogDescription>
              This removes {status.contextTasks} saved task
              {status.contextTasks === 1 ? '' : 's'} for this project. New chats will start without
              that memory.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={clearing}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              disabled={clearing}
              onClick={e => {
                e.preventDefault();
                void clearContext();
              }}
            >
              {clearing ? 'Clearing…' : 'Clear'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* Chat fills the rest; Usage floats over it so opening the panel
          never shifts the conversation down. */}
      <div className="relative min-h-0 flex-1">
        {showUsage && (
          <div className="absolute inset-x-0 top-0 z-20 max-h-full overflow-y-auto border-b bg-card/95 p-4 shadow-md backdrop-blur-sm">
            <div className="mx-auto w-full max-w-5xl space-y-3">
              <TokenSaverCard
                rtk={rtk}
                busy={rtkBusy}
                onEnable={() => void enableRtk()}
                onDisable={() => void disableRtk()}
              />
              <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
                {status.usage.map(u => (
                  <UsageCard key={u.id} usage={u} />
                ))}
              </div>
            </div>
          </div>
        )}

        <Conversation className="h-full min-h-0">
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
            ) : available.length === 0 ? (
              // same connect interface as Settings — one roster everywhere
              <div className="mx-auto w-full max-w-xl space-y-3 py-10">
                <div className="space-y-1 text-center">
                  <BotIcon className="mx-auto size-8 text-muted-foreground" />
                  <p className="text-base font-medium">Connect your agents to start</p>
                  <p className="text-sm font-normal leading-relaxed text-muted-foreground">
                    This is the same roster as Settings — an agent connected here also runs Enhance
                    and Commit, and disconnecting it removes it everywhere.
                  </p>
                </div>
                <AgentSetup compact onConnected={refresh} />
              </div>
            ) : (
              <ConversationEmptyState
                icon={<BotIcon className="size-8" />}
                title="Run a task with all your agents"
                description="Describe a task below. It's planned, split into sub-tasks and routed to the best model for each kind — Claude plans and reviews, Cursor and Codex write code, Antigravity handles docs and research. If an agent hits its usage limit, the sub-task continues on the next one with full context."
              >
                {status.contextAbstract.trim() ? (
                  <div className="mt-2 w-full max-w-md space-y-1 text-left">
                    <p className="text-sm font-medium text-muted-foreground">
                      Remembered from earlier sessions
                    </p>
                    <pre className="max-h-28 overflow-y-auto whitespace-pre-wrap rounded-lg border bg-card px-3 py-2 text-sm font-normal leading-relaxed text-muted-foreground">
                      {status.contextAbstract.trim()}
                    </pre>
                  </div>
                ) : null}
              </ConversationEmptyState>
            )}
          </ConversationContent>
          <ConversationScrollButton />
        </Conversation>
      </div>

      {/* Composer */}
      <div className="shrink-0 border-t bg-card p-3">
        <div className="mx-auto w-full max-w-3xl">
          <PromptInput onSubmit={submit}>
            <PromptInputBody>
              <PromptInputTextarea
                value={draft}
                onChange={e => setDraft(e.target.value)}
                placeholder={
                  available.length === 0
                    ? 'No agent connected — connect one above to use Agent Mode.'
                    : !folder
                      ? 'Link a folder to this project — the agents run inside it.'
                      : 'Describe a task — it will be planned, split and routed automatically.'
                }
                disabled={available.length === 0 || !folder || running || enhancing}
              />
            </PromptInputBody>
            <PromptInputFooter>
              <PromptInputTools>
                <p className="truncate px-1 text-sm text-muted-foreground">
                  Claude plans · Cursor/Codex code · auto failover
                </p>
              </PromptInputTools>
              <div className="flex shrink-0 items-center gap-1">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-7 gap-1.5 px-2 text-sm font-normal text-muted-foreground"
                  title="Rewrite the draft with project context before running it"
                  disabled={!draft.trim() || enhancing || running}
                  onClick={enhanceDraft}
                >
                  <SparklesIcon className={cn('size-3.5', enhancing && 'animate-pulse')} />
                  {enhancing ? 'Enhancing…' : 'Enhance'}
                </Button>
                <PromptInputSubmit
                  status={running ? 'streaming' : starting ? 'submitted' : undefined}
                  disabled={!running && !canRun}
                  onStop={
                    running ? () => cancelAgentTask().catch(e => toast.error(String(e))) : undefined
                  }
                />
              </div>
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
              <MessageResponse className="text-sm font-normal leading-relaxed">
                {st.output}
              </MessageResponse>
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
                  <p className="text-sm text-muted-foreground">
                    <span className="font-medium text-foreground">{label(m.from)}</span>
                    {' → '}
                    <span className="font-medium text-foreground">{label(m.to)}</span>
                    <Badge
                      variant={
                        m.kind === 'failover' || m.kind === 'error' ? 'destructive' : 'outline'
                      }
                      className="ml-1.5 h-5 rounded-sm px-1.5 text-xs font-normal"
                    >
                      {m.kind}
                    </Badge>
                  </p>
                  <p className="line-clamp-4 whitespace-pre-wrap text-sm font-normal leading-relaxed text-muted-foreground">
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
          ? `Every routed agent failed — last error: ${
              st.attempts.at(-1)?.error.slice(0, 200) ?? 'unknown'
            }`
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

/**
 * Slim rtk row — enable/disable only. Long install copy and the `rtk gain`
 * dump lived here before; they made the panel feel like a settings page.
 */
function TokenSaverCard({
  rtk,
  busy,
  onEnable,
  onDisable,
}: {
  rtk: RtkStatus | null;
  busy: boolean;
  onEnable: () => void;
  onDisable: () => void;
}) {
  const status =
    rtk === null
      ? 'Checking…'
      : !rtk.installed
        ? 'Not installed — brew install rtk'
        : rtk.on
          ? 'On — agents read less bash output'
          : 'Installed — enable to cut token use';
  return (
    <div className="flex items-center gap-3 rounded-xl border bg-card px-4 py-3">
      <CoinsIcon className="size-4 shrink-0 text-muted-foreground" />
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium">Token saver</p>
        <p className="truncate text-sm font-normal leading-relaxed text-muted-foreground">
          {status}
        </p>
      </div>
      {rtk?.installed && (
        <Button
          size="sm"
          variant={rtk.on ? 'outline' : 'default'}
          className="h-8 shrink-0 px-3 text-sm"
          disabled={busy}
          onClick={rtk.on ? onDisable : onEnable}
        >
          {busy ? '…' : rtk.on ? 'Disable' : 'Enable'}
        </Button>
      )}
    </div>
  );
}

/** Compact gauge for one limit window (5h, weekly, per-model…). */
function UsageBar({ label, usedPercent, resetsAt }: AgentUsage['windows'][number]) {
  const pct = Math.min(100, Math.max(0, usedPercent));
  const shown = pct > 0 && pct < 1 ? '<1' : String(Math.round(pct));
  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2 text-sm">
        <span className="min-w-0 truncate font-normal text-muted-foreground" title={label}>
          {label}
        </span>
        <span className="shrink-0 tabular-nums text-foreground">{shown}%</span>
      </div>
      <div className="h-1.5 overflow-hidden rounded-full bg-muted">
        <div
          className={cn(
            'h-full rounded-full transition-[width]',
            pct >= 90 ? 'bg-destructive' : pct >= 70 ? 'bg-amber-500' : 'bg-primary'
          )}
          style={{ width: `${Math.max(pct, 1.5)}%` }}
        />
      </div>
      {resetsAt != null && (
        <p className="text-sm font-normal text-muted-foreground">resets {untilText(resetsAt)}</p>
      )}
    </div>
  );
}

/**
 * Full usage per agent — every window the provider reports (5h, weekly,
 * per-model) — kept short: name, plan, bars, one status chip. No essays.
 */
function UsageCard({ usage: u }: { usage: AgentUsage }) {
  const now = Date.now();
  const exhausted = u.exhaustedUntil != null && u.exhaustedUntil > now;
  const cooling = !exhausted && u.cooldownUntil != null && u.cooldownUntil > now;
  const status = exhausted
    ? `Quota over · ${untilText(u.exhaustedUntil!)}`
    : cooling
      ? `Cooling · ${untilText(u.cooldownUntil!)}`
      : !u.installed
        ? 'Not installed'
        : u.windows.length === 0
          ? 'No live usage'
          : null;

  return (
    <div
      className={cn(
        'flex flex-col gap-3 rounded-xl border bg-card p-4',
        !u.installed && 'opacity-50',
        exhausted && 'border-destructive/40',
        cooling && 'border-amber-500/40'
      )}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <p className="truncate text-sm font-medium">{u.label}</p>
          <p className="text-sm font-normal text-muted-foreground">
            {u.plan ?? (u.installed ? 'Signed in' : 'Offline')}
          </p>
        </div>
        {(exhausted || cooling) && (
          <TimerIcon
            className={cn('size-4 shrink-0', exhausted ? 'text-destructive' : 'text-amber-600')}
          />
        )}
      </div>

      {u.windows.length > 0 ? (
        <div className="space-y-3">
          {u.windows.map((w, i) => (
            <UsageBar key={i} {...w} />
          ))}
        </div>
      ) : (
        <p className="text-sm font-normal text-muted-foreground">{status ?? '—'}</p>
      )}

      {u.windows.length > 0 && status && (
        <p className="text-sm font-normal text-muted-foreground">{status}</p>
      )}
    </div>
  );
}
