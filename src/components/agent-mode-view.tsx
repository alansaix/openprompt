import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  BrainIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  ChevronsDownUpIcon,
  ChevronsUpDownIcon,
  CodeIcon,
  CoinsIcon,
  DatabaseIcon,
  EyeIcon,
  FileTextIcon,
  FlaskConicalIcon,
  GaugeIcon,
  ListTodoIcon,
  RefreshCwIcon,
  SearchIcon,
  Settings2Icon,
  TimerIcon,
  SparklesIcon,
  WaypointsIcon,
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
  type PromptInputMessage,
} from '@/components/ai-elements/prompt-input';
import { Shimmer } from '@/components/ai-elements/shimmer';
import { Task, TaskContent, TaskTrigger } from '@/components/ai-elements/task';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { AgentSetup } from '@/components/agent-setup';
import { AgentSettingsView } from '@/components/agent-settings-view';
import { PermissionDialog } from '@/components/permission-dialog';
import { permissionKey } from '@/lib/legal';
import {
  agentModeStatus,
  grantPermission,
  permissionStatus,
  ACCOUNT_EVENT,
  cancelAgentTask,
  enhanceAgentDraft,
  getAgentContextTask,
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
  openprompt: 'OpenPrompt',
  claude: 'Claude',
  codex: 'Codex',
  cursor: 'Cursor',
  antigravity: 'Antigravity',
  pipeline: 'Pipeline',
  openviking: 'OpenViking',
};
/** Roster order, matching the AGENTS table in acp.rs. */
const AGENT_IDS = ['openprompt', 'claude', 'codex', 'cursor', 'antigravity'] as const;
const label = (id: string | null | undefined) => (id ? (AGENT_LABELS[id] ?? id) : '-');

/** Icon per sub-task kind, for the chain-of-thought steps. */
const KIND_ICONS = {
  reasoning: BrainIcon,
  code: CodeIcon,
  test: FlaskConicalIcon,
  review: EyeIcon,
  docs: FileTextIcon,
  research: SearchIcon,
} as Record<string, typeof BrainIcon>;

type AgentModeViewProps = {
  projectId: string;
  /** Named in the permission prompt, so the ask is about a project not an id. */
  projectName?: string;
  folder: string;
  /** Saved chat id from the sidebar, or null for the live / new conversation. */
  selectedChatId: string | null;
  onSelectChat: (id: string | null) => void;
  /** Fired when the sidebar list should reload (run finished, etc.). */
  onContextChanged?: () => void;
  /** Bumped when the sidebar New chat button clears the live task. */
  liveClearKey?: number;
};

/** Agent Mode: run one task through the collaborative pipeline, rendered as a chat (Vercel AI Elements). */
export function AgentModeView({
  projectId,
  projectName,
  folder,
  selectedChatId,
  onSelectChat,
  onContextChanged,
  liveClearKey = 0,
}: AgentModeViewProps) {
  /** May the agent touch this project? Asked once, then remembered. */
  const [permitted, setPermitted] = React.useState(false);
  /** The task waiting on that permission, replayed once it is granted. */
  const [pendingGoal, setPendingGoal] = React.useState<string | null>(null);
  /**
   * The task just sent, shown until the backend reports it.
   *
   * Without it the conversation stays empty through planning, so a prompt
   * appears to have been swallowed and only shows up once the work is done.
   */
  const [optimisticGoal, setOptimisticGoal] = React.useState<string | null>(null);

  React.useEffect(() => {
    if (!projectId) {
      setPermitted(false);
      return;
    }
    let alive = true;
    permissionStatus()
      .then(p => {
        if (!alive) return;
        // Both: watching the folders, and letting a model rewrite them.
        setPermitted(
          Boolean(p.granted[permissionKey('folders', projectId)]) &&
            Boolean(p.granted[permissionKey('agent', projectId)])
        );
      })
      .catch(() => alive && setPermitted(false));
    return () => {
      alive = false;
    };
  }, [projectId]);

  const [status, setStatus] = React.useState<AgentModeStatus | null>(null);
  const [liveTask, setLiveTask] = React.useState<AgentTask | null>(null);
  const [savedTask, setSavedTask] = React.useState<AgentTask | null>(null);
  const [loadingSaved, setLoadingSaved] = React.useState(false);
  const [starting, setStarting] = React.useState(false);
  const [showUsage, setShowUsage] = React.useState(false);
  const [showSettings, setShowSettings] = React.useState(false);
  const [rtk, setRtk] = React.useState<RtkStatus | null>(null);
  const [rtkBusy, setRtkBusy] = React.useState(false);
  // controlled composer draft, so Smart Enhance can rewrite it in place
  const [draft, setDraft] = React.useState('');
  const [enhancing, setEnhancing] = React.useState(false);
  const [refreshing, setRefreshing] = React.useState(false);
  const viewingSaved = selectedChatId !== null;
  const task = viewingSaved ? savedTask : liveTask;
  // The just-sent task, while the backend has not reported one yet. Dropped the
  // moment a live task exists, so there is never a duplicate bubble.
  const pendingSend = !viewingSaved && !liveTask ? optimisticGoal : null;

  React.useEffect(() => {
    if (liveTask) setOptimisticGoal(null);
  }, [liveTask]);

  const loadRtk = React.useCallback(() => {
    return rtkStatus()
      .then(setRtk)
      .catch(() => setRtk(null));
  }, []);

  // token saver: load when the usage panel opens, and again on every refresh
  React.useEffect(() => {
    if (showUsage) void loadRtk();
  }, [showUsage, loadRtk]);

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

  const loadStatus = React.useCallback(
    (force = false) => {
      setRefreshing(true);
      return Promise.all([agentModeStatus(projectId, force), rtkStatus()])
        .then(([s, rtkNext]) => {
          setStatus(s);
          setRtk(rtkNext);
          // adopt the backend's live task unless it belongs to another project
          setLiveTask(t => {
            const next = s.task && s.task.projectId === projectId ? s.task : null;
            if (next) return next;
            // Keep the local task only while a run is in flight (first publish
            // can lag). Otherwise honor a cleared backend (New chat).
            if (s.running && t && t.projectId === projectId) return t;
            return null;
          });
        })
        .catch(e => toast.error(String(e)))
        .finally(() => setRefreshing(false));
    },
    [projectId]
  );

  const refresh = React.useCallback(() => {
    void loadStatus(true);
  }, [loadStatus]);

  React.useEffect(() => {
    void loadStatus(false);
  }, [loadStatus]);

  React.useEffect(() => {
    if (!liveClearKey) return;
    setLiveTask(null);
    setDraft('');
  }, [liveClearKey]);

  // Load a saved transcript when the sidebar picks one.
  React.useEffect(() => {
    if (!selectedChatId) {
      setSavedTask(null);
      setLoadingSaved(false);
      return;
    }
    let alive = true;
    setLoadingSaved(true);
    getAgentContextTask(projectId, selectedChatId)
      .then(t => {
        if (alive) setSavedTask(t);
      })
      .catch(e => {
        if (alive) {
          toast.error(String(e));
          onSelectChat(null);
        }
      })
      .finally(() => {
        if (alive) setLoadingSaved(false);
      });
    return () => {
      alive = false;
    };
  }, [projectId, selectedChatId, onSelectChat]);

  React.useEffect(() => {
    let alive = true;
    const un = listen<AgentTask>('agent-pipeline', e => {
      if (!alive || e.payload.projectId !== projectId) return;
      setLiveTask(e.payload);
      // a finished run changes the persisted context - refresh status + sidebar
      if (e.payload.phase !== 'planning' && e.payload.phase !== 'running') {
        void loadStatus();
        onContextChanged?.();
      }
    });
    return () => {
      alive = false;
      un.then(f => f());
    };
  }, [projectId, loadStatus, onContextChanged]);

  React.useEffect(() => {
    let alive = true;
    const un = listen(ACCOUNT_EVENT, () => {
      if (alive) void loadStatus(false);
    });
    return () => {
      alive = false;
      un.then(f => f());
    };
  }, [loadStatus]);

  const liveRunning = liveTask?.phase === 'planning' || liveTask?.phase === 'running';
  const running = !viewingSaved && liveRunning;
  const available = status?.available ?? [];
  const canRun = available.length > 0 && !!folder && !liveRunning && !starting;
  // Who's working right now - planner while planning, the running sub-task's
  // agent once the pipeline is underway. Idle = nothing highlighted.
  const activeAgent =
    !viewingSaved && liveTask?.phase === 'planning'
      ? liveTask.planner
      : !viewingSaved && liveTask?.phase === 'running'
        ? (liveTask.subtasks.find(s => s.status === 'running')?.agent ?? null)
        : null;

  /**
   * Run a task, once the user has said this project may be worked on.
   *
   * Agent Mode reads and rewrites real files, so it runs against one named
   * project the user picked and explicitly authorised - never against whatever
   * folder happens to be open. The backend refuses without both grants; this
   * asks for the missing one rather than surfacing a refusal.
   */
  const start = async (goal: string, justGranted = false) => {
    if (!projectId || !folder) {
      toast.error('Choose a project first - Agent Mode works inside one project’s folders.');
      setDraft(goal);
      return;
    }
    // `justGranted` matters: this closure captured `permitted` from the render
    // it was created in, so replaying a task straight after the prompt would
    // still read the old `false` and ask a second time.
    if (!permitted && !justGranted) {
      setPendingGoal(goal);
      return;
    }
    setStarting(true);
    // Show the task in the conversation now, rather than when the backend
    // first reports it - a prompt that vanishes for the length of a planning
    // round looks like it was dropped.
    setOptimisticGoal(goal);
    try {
      await runAgentTask(projectId, folder, goal);
    } catch (e) {
      toast.error(String(e));
      // The run never started, so give the text back rather than losing it.
      setOptimisticGoal(null);
      setDraft(goal);
    } finally {
      setStarting(false);
    }
  };

  // Leave a saved transcript and clear the live pane (viking stays).
  const openNewChat = React.useCallback(async () => {
    if (liveRunning) {
      toast.error('Stop the running task before starting a new chat.');
      return false;
    }
    try {
      await newAgentChat();
      setLiveTask(null);
      onSelectChat(null);
      return true;
    } catch (e) {
      toast.error(String(e));
      return false;
    }
  }, [liveRunning, onSelectChat]);

  const submit = (message: PromptInputMessage) => {
    const goal = message.text.trim();
    if (!goal || !canRun) return;
    // Cleared here so the composer empties as you send; `start` puts it back if
    // the run never begins - a refused or cancelled task must not eat the text.
    setDraft('');
    void (async () => {
      if (viewingSaved) {
        const ok = await openNewChat();
        if (!ok) return;
      }
      await start(goal);
    })();
  };

  // Same Smart Enhance the tray offers for outside apps, on the in-app draft.
  const enhanceDraft = async () => {
    const text = draft.trim();
    if (!text || enhancing) return;
    if (viewingSaved) {
      const ok = await openNewChat();
      if (!ok) return;
    }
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

  // Typing in the composer while viewing history jumps to a new chat.
  const onDraftChange = (value: string) => {
    setDraft(value);
    if (!viewingSaved || value.length === 0) return;
    // Leave the saved transcript immediately so more keystrokes don't re-trigger.
    onSelectChat(null);
    void openNewChat();
  };

  if (!status) {
    return (
      <div className="flex flex-1 items-center justify-center p-12">
        <Shimmer className="text-sm">Checking which agents can run here…</Shimmer>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      {/* Asked before the first task on this project, not after: Agent Mode
          reads and rewrites files, so the project it may work on is named and
          authorised explicitly. */}
      {pendingGoal !== null && (
        <PermissionDialog
          open
          kind="agent"
          id={projectId}
          subject={projectName ? `Project: ${projectName}` : undefined}
          onOpenChange={open => !open && setPendingGoal(null)}
          onGranted={() => {
            const goal = pendingGoal;
            setPendingGoal(null);
            setPermitted(true);
            // Agent Mode needs folder access as well, and the prompt above
            // says so ("read this project's files … change them"). Granting
            // only half would have the backend refuse the run the user just
            // authorised.
            void grantPermission(permissionKey('folders', projectId))
              .catch(() => {})
              .finally(() => {
                if (goal) void start(goal, true);
              });
          }}
        />
      )}
      {/* Roster + persistent OpenViking context — keep in sync with AgentChatsPane toolbar (h-11) */}
      <div className="flex h-11 min-w-0 shrink-0 items-center gap-2 border-b bg-card px-3">
        <div className="flex min-w-0 flex-1 items-center gap-2 overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
          {AGENT_IDS.map(id => {
            const on = available.includes(id);
            const active = activeAgent === id;
            return (
              <Badge
                key={id}
                variant={active ? 'secondary' : 'outline'}
                className={cn(
                  'h-6 shrink-0 rounded-sm px-2 text-sm font-normal',
                  active && 'gap-1.5 border-primary/30 bg-primary/10 text-foreground',
                  !on && 'opacity-40'
                )}
                title={
                  active
                    ? `${label(id)} is working on this task`
                    : on
                      ? `${label(id)} is connected and can take sub-tasks`
                      : `${label(id)} isn't connected - sub-tasks fail over past it`
                }
              >
                {active && (
                  <span className="size-1.5 shrink-0 rounded-full bg-emerald-500" aria-hidden />
                )}
                {label(id)}
              </Badge>
            );
          })}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <Button
            variant="outline"
            size="sm"
            className={cn(
              'h-6 gap-1.5 rounded-sm px-2 text-sm font-normal text-muted-foreground',
              showUsage && 'bg-secondary text-secondary-foreground'
            )}
            title={showUsage ? 'Hide usage panel' : 'Show usage: plan, limits and rtk'}
            aria-expanded={showUsage}
            onClick={() => {
              setShowUsage(v => !v);
              setShowSettings(false);
            }}
          >
            <GaugeIcon className="size-3.5" />
            <span className="hidden sm:inline">Usage</span>
            {showUsage ? (
              <ChevronUpIcon className="size-3.5 opacity-70" />
            ) : (
              <ChevronDownIcon className="size-3.5 opacity-70" />
            )}
          </Button>
          <Button
            variant="ghost"
            size="icon"
            className={cn(
              'size-7 text-muted-foreground',
              showSettings && 'bg-secondary text-secondary-foreground'
            )}
            title={showSettings ? 'Hide agent settings' : 'Agent settings'}
            aria-expanded={showSettings}
            onClick={() => {
              setShowSettings(v => !v);
              setShowUsage(false);
            }}
          >
            <Settings2Icon />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            className="size-7 text-muted-foreground"
            title="Refresh agents, usage quotas and rtk"
            disabled={refreshing}
            onClick={refresh}
          >
            <RefreshCwIcon className={cn(refreshing && 'animate-spin')} />
          </Button>
        </div>
      </div>

      {/* Chat fills the rest; Usage floats over it so opening the panel
          never shifts the conversation down. */}
      <div className="relative flex min-h-0 flex-1 flex-col">
        {showUsage && (
          <div className="absolute inset-x-0 top-0 z-20 max-h-full overflow-y-auto border-b bg-card/95 p-4 shadow-md backdrop-blur-sm">
            <div className="mx-auto w-full min-w-0 max-w-5xl space-y-3">
              {available.length === 0 ? (
                <p className="text-sm text-muted-foreground">
                  Connect an agent in Settings to see plan and usage.
                </p>
              ) : (
                <>
                  <TokenSaverCard
                    rtk={rtk}
                    busy={rtkBusy}
                    onEnable={() => void enableRtk()}
                    onDisable={() => void disableRtk()}
                  />
                  <div className="-mx-1 overflow-x-auto overscroll-x-contain px-1 pb-1 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
                    <div className="flex w-max items-stretch gap-3">
                      {status.usage.map(u => (
                        <div key={u.id} className="flex w-60 shrink-0">
                          <UsageCard usage={u} />
                        </div>
                      ))}
                    </div>
                  </div>
                </>
              )}
            </div>
          </div>
        )}

        {showSettings && (
          <div className="absolute inset-0 z-20 overflow-y-auto border-b bg-card/95 shadow-md backdrop-blur-sm">
            <AgentSettingsView
              className="py-4"
              onSaved={() => {
                void refresh();
              }}
            />
          </div>
        )}

        {/* A run keeps going while you read an old chat, and "New chat" refuses
            to interrupt it - so without this there is no way back to the task
            that is still working. */}
        {viewingSaved && liveRunning && (
          <div className="flex shrink-0 flex-wrap items-center gap-2 border-b bg-primary/5 px-3 py-2">
            <Shimmer className="text-sm">A task is still running</Shimmer>
            <Button
              size="sm"
              variant="outline"
              className="ml-auto h-7"
              onClick={() => onSelectChat(null)}
            >
              Back to it
            </Button>
          </div>
        )}

        <Conversation className="min-h-0 flex-1">
          <ConversationContent className="mx-auto w-full max-w-3xl">
            {viewingSaved && loadingSaved ? (
              <div className="flex flex-1 items-center justify-center py-16">
                <Shimmer className="text-sm">Loading saved chat…</Shimmer>
              </div>
            ) : pendingSend ? (
              <>
                <Message from="user">
                  <MessageContent>{pendingSend}</MessageContent>
                </Message>
                <Message from="assistant">
                  <Shimmer className="text-sm">Planning…</Shimmer>
                </Message>
              </>
            ) : task ? (
              <>
                <Message from="user">
                  <MessageContent>{task.goal}</MessageContent>
                </Message>
                <Message from="assistant">
                  <div className="w-full min-w-0 space-y-3">
                    <PipelineTurn task={task} saved={viewingSaved} />
                  </div>
                </Message>
              </>
            ) : available.length === 0 ? (
              // same connect interface as Settings - one roster everywhere
              <div className="mx-auto w-full max-w-xl space-y-3 py-10">
                <div className="space-y-1 text-center">
                  <WaypointsIcon className="mx-auto size-8 text-muted-foreground" />
                  <p className="text-base font-medium">Connect your agents to start</p>
                  <p className="text-sm font-normal leading-relaxed text-muted-foreground">
                    This is the same roster as Settings - an agent connected here also runs Enhance
                    and Commit, and disconnecting it removes it everywhere.
                  </p>
                </div>
                <AgentSetup compact onConnected={refresh} />
              </div>
            ) : (
              <ConversationEmptyState
                icon={<WaypointsIcon className="size-8" />}
                title="Run a task with all your agents"
                description="Describe a task below - agents plan, split, and run it together."
              >
                {status.contextAbstract.trim() ? (
                  <div className="mt-2 w-full min-w-0 max-w-3xl space-y-1 text-left">
                    <p className="text-sm font-medium text-muted-foreground">
                      Remembered from earlier sessions
                    </p>
                    <pre className="max-h-[min(11rem,32vh)] overflow-x-auto overflow-y-auto whitespace-pre-wrap break-words rounded-lg border bg-card px-2.5 py-2 text-sm font-normal leading-relaxed text-muted-foreground sm:max-h-44 sm:px-3">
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

      {/* Composer stays on saved chats too - typing opens a new chat */}
      <div className="shrink-0 border-t bg-card p-3">
        <div className="mx-auto w-full max-w-3xl">
          <PromptInput onSubmit={submit}>
            <PromptInputBody>
              <PromptInputTextarea
                value={draft}
                onChange={e => onDraftChange(e.target.value)}
                placeholder={
                  available.length === 0
                    ? 'No agent connected - connect one above to use Agent Mode.'
                    : !folder
                      ? 'Link a folder to this project - the agents run inside it.'
                      : viewingSaved
                        ? 'Type to start a new chat…'
                        : 'Describe a task - it will be planned, split and routed automatically.'
                }
                disabled={available.length === 0 || !folder || liveRunning || enhancing}
              />
            </PromptInputBody>
            <PromptInputFooter>
              <div className="ml-auto flex shrink-0 items-center gap-1">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-7 gap-1.5 px-2 text-sm font-normal text-muted-foreground"
                  title="Rewrite the draft with project context before running it"
                  disabled={!draft.trim() || enhancing || liveRunning}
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
function PipelineTurn({ task, saved = false }: { task: AgentTask; saved?: boolean }) {
  const running = task.phase === 'planning' || task.phase === 'running';
  const seconds =
    !saved && task.finishedAt && task.finishedAt > task.startedAt
      ? Math.max(1, Math.round((task.finishedAt - task.startedAt) / 1000))
      : null;
  const totalTok = taskTokens(task);
  const plannerTok = tokenDetail(
    (task.plannerInputTokens ?? 0) || estimateTokens(task.goal ?? ''),
    task.plannerOutputTokens
  );

  const resultIds = task.subtasks.filter(st => st.output).map(st => st.id);
  const hasMessages = task.messages.length > 0;
  // Pipeline open by default; result / message sections start collapsed.
  const [pipelineOpen, setPipelineOpen] = React.useState(true);
  const [openResults, setOpenResults] = React.useState<ReadonlySet<number>>(() => new Set());
  const [messagesOpen, setMessagesOpen] = React.useState(false);

  const anyOpen = pipelineOpen || messagesOpen || openResults.size > 0;
  const setResultOpen = (id: number, open: boolean) => {
    setOpenResults(prev => {
      const next = new Set(prev);
      if (open) next.add(id);
      else next.delete(id);
      return next;
    });
  };
  const collapseAll = () => {
    setPipelineOpen(false);
    setOpenResults(new Set());
    setMessagesOpen(false);
  };
  const expandAll = () => {
    setPipelineOpen(true);
    setOpenResults(new Set(resultIds));
    setMessagesOpen(hasMessages);
  };

  return (
    <>
      <div className="flex items-center justify-end">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="h-7 gap-1.5 px-2 text-sm font-normal text-muted-foreground"
          title={
            anyOpen ? 'Collapse pipeline and all sections' : 'Expand pipeline and all sections'
          }
          onClick={() => (anyOpen ? collapseAll() : expandAll())}
        >
          {anyOpen ? (
            <ChevronsDownUpIcon className="size-3.5" />
          ) : (
            <ChevronsUpDownIcon className="size-3.5" />
          )}
          {anyOpen ? 'Collapse all' : 'Expand all'}
        </Button>
      </div>

      <ChainOfThought open={pipelineOpen} onOpenChange={setPipelineOpen}>
        <ChainOfThoughtHeader>
          {task.phase === 'planning'
            ? 'Planning the pipeline…'
            : `Pipeline - ${task.subtasks.length} sub-task${task.subtasks.length === 1 ? '' : 's'}, planned by ${label(task.planner)}${totalTok ? ` · ${fmtTokens(totalTok)} tokens` : ''}`}
        </ChainOfThoughtHeader>
        <ChainOfThoughtContent>
          {task.phase === 'planning' && (
            <ChainOfThoughtStep
              icon={BrainIcon}
              label={<Shimmer>Decomposing the task into routed sub-tasks…</Shimmer>}
              status="active"
            />
          )}
          {task.phase !== 'planning' && plannerTok && (
            <ChainOfThoughtStep
              icon={BrainIcon}
              label="Planning"
              description={`${label(task.planner)} · ${plannerTok}`}
              status="complete"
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

      {totalTok > 0 && (
        <p className="text-sm text-muted-foreground">
          {fmtTokens(totalTok)} tokens
          {task.subtasks.some(st => stepTokens(st) > 0)
            ? ` · ${task.subtasks
                .filter(st => stepTokens(st) > 0)
                .map(st => `${st.id}: ${fmtTokens(stepTokens(st))}`)
                .join(' · ')}`
            : ''}
        </p>
      )}

      {/* Results, as they land */}
      {task.subtasks
        .filter(st => st.output)
        .map(st => (
          <Task
            key={st.id}
            open={openResults.has(st.id)}
            onOpenChange={open => setResultOpen(st.id, open)}
          >
            <TaskTrigger
              title={`${st.id}. ${st.title} - ${label(st.agent)}${
                stepTokens(st) ? ` · ${fmtTokens(stepTokens(st))} tokens` : ''
              }`}
            />
            <TaskContent>
              <MessageResponse className="min-w-0 overflow-x-auto text-sm font-normal leading-relaxed break-words [&_[data-streamdown=code-block]]:my-3">
                {st.output}
              </MessageResponse>
            </TaskContent>
          </Task>
        ))}

      {/* The raw agent-to-agent channel, for the curious */}
      {hasMessages && (
        <Task open={messagesOpen} onOpenChange={setMessagesOpen}>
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
            (saved
              ? `Saved chat from an earlier Agent Mode run${totalTok ? ` · ${fmtTokens(totalTok)} tokens` : ''}.`
              : `Done${seconds ? ` in ${seconds}s` : ''}${totalTok ? ` · ${fmtTokens(totalTok)} tokens` : ''} - context saved for the next session.`)}
          {task.phase === 'cancelled' &&
            `Cancelled${totalTok ? ` · ${fmtTokens(totalTok)} tokens` : ''} - finished sub-tasks were kept and saved.`}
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
  const tokens = tokenDetailFor(st);

  return (
    <ChainOfThoughtStep
      className={cn(failed && 'text-destructive')}
      icon={Icon}
      label={
        st.status === 'running' ? (
          <Shimmer>{`${st.id}. ${st.title} - running on ${label(st.agent)}`}</Shimmer>
        ) : (
          `${st.id}. ${st.title}`
        )
      }
      description={
        failed
          ? `Every routed agent failed - last error: ${
              st.attempts.at(-1)?.error.slice(0, 200) ?? 'unknown'
            }`
          : `${st.kind} · ${label(st.agent)}${tokens ? ` · ${tokens}` : ''}${limitSwitches ? ` · continued after ${limitSwitches} usage-limit switch${limitSwitches === 1 ? '' : 'es'}` : ''}`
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

/** "in 2h 15m" - how long until an epoch-ms timestamp. */
function untilText(at: number) {
  const mins = Math.max(1, Math.round((at - Date.now()) / 60_000));
  if (mins >= 24 * 60) return `in ${Math.round(mins / (24 * 60))}d`;
  if (mins >= 60) return `in ${Math.floor(mins / 60)}h ${mins % 60}m`;
  return `in ${mins}m`;
}

/** Slim rtk row - enable/disable only. */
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
        ? 'Not installed - brew install rtk'
        : rtk.on
          ? 'On - agents read less bash output'
          : 'Installed - enable to cut token use';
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
function UsageBar({ label, usedPercent, resetsAt, used, limit }: AgentUsage['windows'][number]) {
  const pct = Math.min(100, Math.max(0, usedPercent));
  const shown = pct > 0 && pct < 1 ? '<1' : String(Math.round(pct));
  const amount =
    used != null && limit != null ? `${fmtTokens(used)} / ${fmtTokens(limit)}` : `${shown}%`;
  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2 text-sm">
        <span className="min-w-0 truncate font-normal text-muted-foreground" title={label}>
          {label}
        </span>
        <span className="shrink-0 tabular-nums text-foreground">{amount}</span>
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

function fmtTokens(n: number) {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1000) return `${(n / 1000).toFixed(1)}k`;
  return String(n);
}

/** ~4 characters per token, for saved chats / CLIs that never stored a count. */
function estimateTokens(text: string) {
  const n = text.length;
  return n === 0 ? 0 : Math.ceil(n / 4);
}

function stepUsage(st: AgentSubTask) {
  const input = st.inputTokens ?? 0;
  const output = st.outputTokens ?? 0;
  if (input + output > 0) return { input, output };
  return {
    input: estimateTokens(st.instruction ?? ''),
    output: estimateTokens(st.output ?? ''),
  };
}

function stepTokens(st: AgentSubTask) {
  const u = stepUsage(st);
  return u.input + u.output;
}

function taskTokens(task: AgentTask) {
  const planner =
    (task.plannerInputTokens ?? 0) + (task.plannerOutputTokens ?? 0) ||
    estimateTokens(task.goal ?? '');
  return planner + task.subtasks.reduce((n, st) => n + stepTokens(st), 0);
}

function tokenDetail(input?: number, output?: number) {
  const i = input ?? 0;
  const o = output ?? 0;
  if (i + o === 0) return null;
  return `${fmtTokens(i + o)} tokens (${fmtTokens(i)} in · ${fmtTokens(o)} out)`;
}

function tokenDetailFor(st: AgentSubTask) {
  const u = stepUsage(st);
  return tokenDetail(u.input, u.output);
}

/** Full usage per agent - every window the provider reports (5h, weekly, per-model) - kept short: name, plan, bars, one status chip. */
function UsageCard({ usage: u }: { usage: AgentUsage }) {
  const now = Date.now();
  const exhausted = u.exhaustedUntil != null && u.exhaustedUntil > now;
  const cooling = !exhausted && u.cooldownUntil != null && u.cooldownUntil > now;
  const hasMeasured =
    u.measured != null &&
    (u.measured.tokens5h > 0 ||
      u.measured.requests5h > 0 ||
      u.measured.tokens7d > 0 ||
      u.measured.requests7d > 0);
  const status = exhausted
    ? `Quota over · ${untilText(u.exhaustedUntil!)}`
    : cooling
      ? `Cooling · ${untilText(u.cooldownUntil!)}`
      : !u.installed
        ? 'Not installed'
        : u.windows.length === 0 && !hasMeasured
          ? 'No live usage'
          : null;

  return (
    <div
      className={cn(
        'flex h-full w-full flex-col gap-3 rounded-xl border bg-card p-4',
        !u.installed && 'opacity-50',
        exhausted && 'border-destructive/40',
        cooling && 'border-amber-500/40'
      )}
    >
      <div className="flex shrink-0 items-start justify-between gap-2">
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

      <div className="flex min-h-0 flex-1 flex-col">
        {u.windows.length > 0 ? (
          <div className="space-y-3">
            {u.windows.map((w, i) => (
              <UsageBar key={i} {...w} />
            ))}
          </div>
        ) : hasMeasured ? (
          <div className="space-y-1.5 text-sm font-normal text-muted-foreground">
            <p>
              5-hour · {fmtTokens(u.measured!.tokens5h)} tokens · {u.measured!.requests5h} requests
            </p>
            <p>
              Weekly · {fmtTokens(u.measured!.tokens7d)} tokens · {u.measured!.requests7d} requests
            </p>
            <p className="text-xs">From session logs</p>
          </div>
        ) : (
          <p className="text-sm font-normal text-muted-foreground">{status ?? '-'}</p>
        )}
      </div>

      {(u.windows.length > 0 || hasMeasured) && status && (
        <p className="shrink-0 text-sm font-normal text-muted-foreground">{status}</p>
      )}
    </div>
  );
}
