import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  BrainIcon,
  ChevronDownIcon,
  ChevronsDownUpIcon,
  ChevronsUpDownIcon,
  CodeIcon,
  CoinsIcon,
  DatabaseIcon,
  EyeIcon,
  FileDiffIcon,
  FileTextIcon,
  FlaskConicalIcon,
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
import { CheckIcon } from 'lucide-react';
import {
  Conversation,
  ConversationContent,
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
import { useDraft } from '@/lib/use-draft';
import { AgentSettingsView } from '@/components/agent-settings-view';
import { FileDiff } from '@/components/diff-sheet';
import { PaneEmpty } from '@/components/workspace/shared';
import { PERMISSION_COPY, permissionKey } from '@/lib/legal';
import { PermissionDialog } from '@/components/permission-dialog';
import {
  agentModeStatus,
  grantPermission,
  permissionStatus,
  ACCOUNT_EVENT,
  cancelAgentTask,
  enhanceAgentDraft,
  getAgentContextTask,
  getChanges,
  resumeAgentChat,
  rtkDisable,
  rtkEnable,
  rtkStatus,
  listTeamAgents,
  TEAM_AGENTS_CHANGED,
  runAgentTask,
  type AgentModeStatus,
  type AgentSubTask,
  type AgentTask,
  type AgentUsage,
  type FileChange,
  type RtkStatus,
  type TeamAgent,
} from '@/store';

/** True when this project has a real grant — leftover grantedAt 0 is not one. */
function projectIsGranted(
  granted: Record<string, { grantedAt?: number } | undefined> | undefined,
  projectId: string
) {
  const at = granted?.[permissionKey('project', projectId)]?.grantedAt;
  return typeof at === 'number' && at > 0;
}

/** Backend `require` encodes the key so the Agent page can ask in-place. */
function permissionDeniedKey(err: unknown): string | null {
  const s = String(err);
  const prefix = 'permission-required:';
  const i = s.indexOf(prefix);
  if (i < 0) return null;
  const rest = s.slice(i + prefix.length);
  const cut = rest.indexOf(': OpenPrompt');
  return (cut >= 0 ? rest.slice(0, cut) : (rest.split(': ').at(0) ?? '')).trim() || null;
}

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
const label = (id: string | null | undefined) => (id ? (AGENT_LABELS[id] ?? id) : '-');

/** Top-bar roster: connected agents, usage, settings, refresh. */
export function AgentModeToolbar({
  projectId,
  showUsage,
  showSettings,
  onToggleUsage,
  onToggleSettings,
  onRefresh,
}: {
  projectId: string;
  showUsage: boolean;
  showSettings: boolean;
  onToggleUsage: () => void;
  onToggleSettings: () => void;
  onRefresh: () => void;
}) {
  const [refreshing, setRefreshing] = React.useState(false);

  const load = React.useCallback(
    (force = false) => {
      setRefreshing(true);
      return agentModeStatus(projectId, force)
        .then(() => {})
        .catch(() => {})
        .finally(() => setRefreshing(false));
    },
    [projectId]
  );

  const refresh = () => {
    void load(true);
    onRefresh();
  };

  return (
    <div className="flex min-w-0 flex-1 items-center gap-2 overflow-x-auto overscroll-x-contain px-2 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
      <Button
        variant={showUsage ? 'default' : 'outline'}
        data-agent-panel-toggle
        className="h-7 shrink-0 gap-1.5 rounded-sm px-2 text-sm font-normal"
        title={showUsage ? 'Hide usage panel' : 'Show usage: plan, limits and rtk'}
        aria-expanded={showUsage}
        aria-pressed={showUsage}
        onClick={onToggleUsage}
      >
        Usage
        <ChevronDownIcon
          className={cn(
            'size-3.5 shrink-0 transition-transform',
            showUsage ? 'rotate-180 opacity-90' : 'opacity-50'
          )}
        />
      </Button>
      <Button
        variant={showSettings ? 'default' : 'outline'}
        size="icon"
        data-agent-panel-toggle
        className="size-7 shrink-0 rounded-sm"
        title={showSettings ? 'Hide agent settings' : 'Agent settings'}
        aria-expanded={showSettings}
        aria-pressed={showSettings}
        onClick={onToggleSettings}
      >
        <Settings2Icon />
      </Button>
      <Button
        variant="outline"
        size="icon"
        data-agent-panel-toggle
        className="size-7 shrink-0 rounded-sm"
        title="Refresh agents, usage quotas and rtk"
        disabled={refreshing}
        onClick={refresh}
      >
        <RefreshCwIcon className={cn(refreshing && 'animate-spin')} />
      </Button>
    </div>
  );
}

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
  showUsage?: boolean;
  showSettings?: boolean;
  /** Bumped when the top-bar refresh button runs. */
  toolbarRefreshKey?: number;
  /** Prompts captured from the IDEs, rendered as the turns of the capture chat. */
  idePrompts?: React.ReactNode;
  /** The IDE capture chat is the open one: show its turns and nothing else. */
  captureOnly?: boolean;
  /** Opens Settings where agent CLIs are connected. */
  onOpenAgentSettings?: () => void;
};

/** Agent Mode: one task through the collaborative pipeline, rendered as a chat. */
export function AgentModeView({
  projectId,
  projectName,
  folder,
  selectedChatId,
  onSelectChat,
  onContextChanged,
  liveClearKey = 0,
  showUsage: showUsageProp,
  showSettings: showSettingsProp,
  toolbarRefreshKey = 0,
  idePrompts,
  captureOnly = false,
  onOpenAgentSettings,
}: AgentModeViewProps) {
  /** The task waiting on that permission, replayed once it is granted. */
  const [pendingGoal, setPendingGoal] = React.useState<string | null>(null);
  /** A CLI the run needs that is not granted yet — asked here, not Settings. */
  const [pendingCli, setPendingCli] = React.useState<{ id: string; goal: string } | null>(null);
  /** Goal shown until the backend reports the task, so the prompt stays visible. */
  const [optimisticGoal, setOptimisticGoal] = React.useState<string | null>(null);
  /**
   * Whether the pending permission ask came from Enhance. Allowing a rewrite
   * must rewrite the draft, not start the run.
   */
  const pendingEnhance = React.useRef(false);

  React.useEffect(() => {
    setPendingGoal(null);
    setPendingCli(null);
  }, [projectId]);

  const [status, setStatus] = React.useState<AgentModeStatus | null>(null);
  const [liveTask, setLiveTask] = React.useState<AgentTask | null>(null);
  const [savedTask, setSavedTask] = React.useState<AgentTask | null>(null);
  const [loadingSaved, setLoadingSaved] = React.useState(false);
  /** Which saved chat `savedTask` holds, so a re-run doesn't refetch it. */
  const loadedChat = React.useRef<string | null>(null);
  const [starting, setStarting] = React.useState(false);
  const showUsage = showUsageProp ?? false;
  const showSettings = showSettingsProp ?? false;
  const [rtk, setRtk] = React.useState<RtkStatus | null>(null);
  const [rtkBusy, setRtkBusy] = React.useState(false);
  // controlled composer draft, so Smart Enhance can rewrite it in place
  // Kept across tab switches: leaving the pane must not eat what you typed.
  const [draft, setDraft] = useDraft(`agent:${projectId}`);
  const [enhancing, setEnhancing] = React.useState(false);
  // named team agents for this project, and the open @ autocomplete
  const [team, setTeam] = React.useState<TeamAgent[]>([]);
  const [mention, setMention] = React.useState<{ start: number; query: string } | null>(null);
  const [mentionIndex, setMentionIndex] = React.useState(0);
  const textareaRef = React.useRef<HTMLTextAreaElement>(null);
  const viewingSaved = selectedChatId !== null;
  const task = viewingSaved ? savedTask : liveTask;
  // Optimistic send, dropped once a live task exists so the bubble isn't duplicated.
  const pendingSend = !viewingSaved && !liveTask ? optimisticGoal : null;

  React.useEffect(() => {
    if (liveTask) setOptimisticGoal(null);
  }, [liveTask]);

  const loadTeam = React.useCallback(() => {
    return listTeamAgents(projectId)
      .then(setTeam)
      .catch(() => setTeam([]));
  }, [projectId]);

  // Reload on open and whenever the settings panel (team edits) closes.
  React.useEffect(() => {
    if (!showSettings) void loadTeam();
  }, [showSettings, loadTeam]);

  // …and whenever an agent is saved or deleted anywhere - the sidebar included,
  // which never opens this panel and so would leave `@` offering a stale list.
  React.useEffect(() => {
    const on = () => void loadTeam();
    window.addEventListener(TEAM_AGENTS_CHANGED, on);
    return () => window.removeEventListener(TEAM_AGENTS_CHANGED, on);
  }, [loadTeam]);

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
      return Promise.all([agentModeStatus(projectId, force), rtkStatus()])
        .then(([s, rtkNext]) => {
          setStatus(s);
          setRtk(rtkNext);
          // adopt the backend's live task unless it belongs to another project
          setLiveTask(t => {
            const next = s.task && s.task.projectId === projectId ? s.task : null;
            if (next) return next;
            // Keep the local task while a run is in flight; else honor New chat.
            if (s.running && t && t.projectId === projectId) return t;
            return null;
          });
        })
        .catch(e => toast.error(String(e)));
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
    if (!toolbarRefreshKey) return;
    void loadStatus(true);
  }, [toolbarRefreshKey, loadStatus]);

  React.useEffect(() => {
    if (!liveClearKey) return;
    setLiveTask(null);
    setDraft('');
  }, [liveClearKey]);

  React.useEffect(() => {
    if (!selectedChatId) {
      loadedChat.current = null;
      setSavedTask(null);
      setLoadingSaved(false);
      return;
    }
    // Already on screen: re-running this must not blank the chat behind a
    // spinner, whatever made the effect fire again.
    if (loadedChat.current === `${projectId}:${selectedChatId}`) return;
    let alive = true;
    setLoadingSaved(true);
    getAgentContextTask(projectId, selectedChatId)
      .then(t => {
        if (alive) {
          loadedChat.current = `${projectId}:${selectedChatId}`;
          setSavedTask(t);
        }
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
    if (!liveTask || pendingGoal || pendingCli) return;
    pendingEnhance.current = false; // a failed run, not a rewrite
    const texts = [
      liveTask.error,
      ...liveTask.subtasks.flatMap(st => st.attempts.map(a => a.error)),
      ...liveTask.messages.filter(m => m.kind === 'error').map(m => m.text),
    ];
    for (const text of texts) {
      if (!text) continue;
      const key = permissionDeniedKey(text);
      if (!key) continue;
      if (key === permissionKey('project', projectId)) {
        setPendingGoal(liveTask.goal);
        return;
      }
      if (key.startsWith('cli:')) {
        setPendingCli({ id: key.slice(4), goal: liveTask.goal });
        return;
      }
    }
  }, [liveTask, pendingGoal, pendingCli, projectId]);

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
  // Same vertical slot as the sidebar's "No saved chats yet" (h-11 New chat bar + py-16).
  const showIdleEmpty =
    available.length > 0 && !task && !pendingSend && !(viewingSaved && loadingSaved);

  /** Start after the project grant; ask if missing rather than let the backend refuse. */
  const start = async (goal: string, justGranted = false) => {
    pendingEnhance.current = false;
    if (!projectId || !folder) {
      toast.error('Choose a project first - Agent Mode works inside one project’s folders.');
      setDraft(goal);
      return;
    }
    // Re-read so a leftover grant from the last project cannot skip the ask.
    if (!justGranted) {
      const ok = await permissionStatus()
        .then(p => projectIsGranted(p.granted, projectId))
        .catch(() => false);
      if (!ok) {
        setPendingGoal(goal);
        return;
      }
    }
    setStarting(true);
    // Show the prompt immediately so planning delay does not look like a drop.
    setOptimisticGoal(goal);
    try {
      await runAgentTask(projectId, folder, goal);
    } catch (e) {
      setOptimisticGoal(null);
      const key = permissionDeniedKey(e);
      if (key === permissionKey('project', projectId)) {
        setPendingGoal(goal);
        return;
      }
      if (key?.startsWith('cli:')) {
        setPendingCli({ id: key.slice(4), goal });
        return;
      }
      toast.error(String(e));
      // The run never started, so give the text back rather than losing it.
      setDraft(goal);
    } finally {
      setStarting(false);
    }
  };

  /** Grant this project, then do the thing that was waiting on it. */
  const allowProject = async () => {
    const goal = pendingGoal;
    const rewrite = pendingEnhance.current;
    try {
      await grantPermission(permissionKey('project', projectId));
      setPendingGoal(null);
      pendingEnhance.current = false;
      if (!goal) return;
      if (rewrite) await enhanceDraft(goal);
      else await start(goal, true);
    } catch (e) {
      toast.error(String(e));
    }
  };

  /** Decline: the task is dropped and the text goes back to the composer. */
  const declineProject = () => {
    if (pendingGoal) setDraft(pendingGoal);
    setPendingGoal(null);
    pendingEnhance.current = false;
  };

  const allowPendingCli = async () => {
    const pending = pendingCli;
    if (!pending) return;
    const rewrite = pendingEnhance.current;
    setPendingCli(null);
    pendingEnhance.current = false;
    if (rewrite) {
      await enhanceDraft(pending.goal);
      return;
    }
    if (liveRunning) return;
    await start(pending.goal);
  };

  /** Reopen a saved transcript as the live chat so a follow-up appends to it. */
  const resumeChat = React.useCallback(
    async (taskId: string) => {
      if (liveRunning) {
        toast.error('Stop the running task before continuing another chat.');
        return false;
      }
      try {
        setLiveTask(await resumeAgentChat(projectId, folder, taskId));
        onSelectChat(null);
        return true;
      } catch (e) {
        toast.error(String(e));
        return false;
      }
    },
    [liveRunning, projectId, folder, onSelectChat]
  );

  const submit = (message: PromptInputMessage) => {
    const goal = message.text.trim();
    if (!goal || !canRun) return;
    // Empty the composer now; `start` restores the text if the run never begins.
    setDraft('');
    void (async () => {
      // Sending from a saved chat continues that thread, rather than opening a
      // new one behind the user's back.
      if (viewingSaved && selectedChatId) {
        const ok = await resumeChat(selectedChatId);
        if (!ok) return;
      }
      // The IDE capture thread has no composer of its own; a message here is an
      // agent run, so leave that thread to show it.
      if (captureOnly) onSelectChat(null);
      await start(goal);
    })();
  };

  // Same Smart Enhance the tray offers for outside apps, on the in-app draft.
  // `retry` is the text a just-granted permission was asked for.
  const enhanceDraft = async (retry?: string) => {
    const text = (retry ?? draft).trim();
    if (!text || enhancing) return;
    if (retry) setDraft(text);
    const granted = await permissionStatus()
      .then(p => projectIsGranted(p.granted, projectId))
      .catch(() => false);
    if (!granted) {
      pendingEnhance.current = true;
      setPendingGoal(text);
      return;
    }
    setEnhancing(true);
    try {
      const r = await enhanceAgentDraft(projectId, folder, text);
      setDraft(r.text);
    } catch (e) {
      const key = permissionDeniedKey(e);
      if (key === permissionKey('project', projectId)) {
        pendingEnhance.current = true;
        setPendingGoal(text);
        return;
      }
      if (key?.startsWith('cli:')) {
        pendingEnhance.current = true;
        setPendingCli({ id: key.slice(4), goal: text });
        return;
      }
      toast.error(String(e));
    } finally {
      setEnhancing(false);
    }
  };

  // Which team agents still match the half-typed @name.
  const mentionMatches = React.useMemo(() => {
    if (!mention) return [];
    const q = mention.query.toLowerCase();
    return team.filter(a => a.name.toLowerCase().startsWith(q)).slice(0, 8);
  }, [mention, team]);

  React.useEffect(() => setMentionIndex(0), [mention?.query, mention?.start]);

  const insertMention = (a: TeamAgent) => {
    const el = textareaRef.current;
    if (!mention || !el) return;
    const caret = el.selectionStart ?? draft.length;
    const next = `${draft.slice(0, mention.start)}@${a.name} ${draft.slice(caret)}`;
    const pos = mention.start + a.name.length + 2;
    setDraft(next);
    setMention(null);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(pos, pos);
    });
  };

  const onComposerKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (mentionMatches.length === 0) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const d = e.key === 'ArrowDown' ? 1 : -1;
      setMentionIndex(i => (i + d + mentionMatches.length) % mentionMatches.length);
    } else if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault();
      insertMention(mentionMatches[mentionIndex] ?? mentionMatches[0]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setMention(null);
    }
  };

  // ponytail: @ token is read at the caret on input only.
  const onDraftChange = (value: string, caret: number) => {
    setDraft(value);
    setMention(mentionAt(value, caret));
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
      {/* Usage overlays the chat so opening the panel does not shift it. */}
      <div className="relative flex min-h-0 flex-1 flex-col">
        {showUsage && (
          <div
            data-agent-panel
            className="absolute inset-x-0 top-0 z-20 max-h-full overflow-y-auto border-b bg-card/95 p-4 shadow-md backdrop-blur-sm"
          >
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
          <div
            data-agent-panel
            className="absolute inset-0 z-20 overflow-y-auto border-b bg-card/95 shadow-md backdrop-blur-sm"
          >
            <AgentSettingsView
              className="py-4"
              projectId={projectId}
              folder={folder}
              onSaved={() => {
                void refresh();
              }}
            />
          </div>
        )}

        {/* A run continues while you read history; this is the way back to it. */}
        {(viewingSaved || captureOnly) && liveRunning && (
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
          <ConversationContent
            className={cn('mx-auto w-full max-w-3xl', showIdleEmpty && !captureOnly && 'p-0')}
          >
            {/* The capture chat is its own thread: IDE turns only, no agent run. */}
            {captureOnly ? (
              idePrompts
            ) : viewingSaved && loadingSaved ? (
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
              // A chat is its turns: earlier ones first, this run last.
              [...(task.history ?? []), task].map((turn, i) => (
                <React.Fragment key={turn.startedAt ?? i}>
                  <Message from="user">
                    <MessageContent>{turn.goal}</MessageContent>
                  </Message>
                  <Message from="assistant">
                    <div className="w-full min-w-0 space-y-3">
                      <PipelineTurn task={turn} saved={viewingSaved} />
                    </div>
                  </Message>
                </React.Fragment>
              ))
            ) : available.length === 0 ? (
              <div className="mt-11">
                <PaneEmpty
                  title="Connect an agent to start"
                  description="Agent Mode runs on a coding-agent CLI you connect, or the hosted OpenPrompt agent."
                >
                  <Button className="mt-3" onClick={onOpenAgentSettings}>
                    <WaypointsIcon className="size-4" />
                    Connect an agent
                  </Button>
                </PaneEmpty>
              </div>
            ) : (
              // mt-11 matches the sidebar New chat bar so the titles share a row.
              <div className="mt-11">
                <PaneEmpty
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
                </PaneEmpty>
              </div>
            )}
          </ConversationContent>
          <ConversationScrollButton />
        </Conversation>
      </div>

      {pendingCli && (
        <PermissionDialog
          open
          kind="cli"
          id={pendingCli.id}
          subject={`${AGENT_LABELS[pendingCli.id] ?? pendingCli.id} · runs on this machine`}
          onOpenChange={open => {
            if (open) return;
            if (pendingCli) setDraft(pendingCli.goal);
            setPendingCli(null);
          }}
          onGranted={() => void allowPendingCli()}
        />
      )}

      {pendingGoal !== null && (
        <div className="shrink-0 border-t bg-primary/5 px-3 py-3">
          <div className="mx-auto w-full max-w-3xl space-y-2.5">
            <div>
              <p className="text-sm font-medium">
                {PERMISSION_COPY.project.title}
                {projectName ? (
                  <span className="text-muted-foreground"> · {projectName}</span>
                ) : null}
              </p>
              <p className="mt-0.5 text-sm text-muted-foreground">
                {PERMISSION_COPY.project.summary}
              </p>
            </div>
            <ul className="space-y-1">
              {PERMISSION_COPY.project.allows.map(item => (
                <li key={item} className="flex gap-2 text-xs text-muted-foreground">
                  <CheckIcon className="mt-0.5 size-3 shrink-0" />
                  <span>{item}</span>
                </li>
              ))}
            </ul>
            <p className="text-xs text-muted-foreground">
              {PERMISSION_COPY.project.caveats.join(' ')} You can revoke this in Settings ›
              Permissions.
            </p>
            <div className="flex flex-wrap items-center gap-2">
              <Button size="sm" onClick={() => void allowProject()}>
                {PERMISSION_COPY.project.action}
              </Button>
              <Button size="sm" variant="ghost" onClick={declineProject}>
                Not now
              </Button>
            </div>
          </div>
        </div>
      )}

      {/* Composer stays on saved chats too - sending continues that chat */}
      <div className="shrink-0 border-t bg-card p-3">
        <div className="relative mx-auto w-full max-w-3xl">
          <MentionMenu
            matches={mentionMatches}
            index={mentionIndex}
            onPick={insertMention}
            onHover={setMentionIndex}
          />
          <PromptInput onSubmit={submit}>
            <PromptInputBody>
              <PromptInputTextarea
                ref={textareaRef}
                value={draft}
                onChange={e => onDraftChange(e.target.value, e.target.selectionStart ?? 0)}
                onKeyDown={onComposerKeyDown}
                onBlur={() => setMention(null)}
                placeholder={
                  available.length === 0
                    ? 'No agent connected - connect one above to use Agent Mode.'
                    : !folder
                      ? 'Link a folder to this project - the agents run inside it.'
                      : viewingSaved
                        ? 'Reply to continue this chat…'
                        : captureOnly
                          ? 'Describe a task - it runs as an agent chat of its own.'
                          : team.length > 0
                            ? 'Describe a task, or @mention agents to run them in parallel.'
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
                  onClick={() => void enhanceDraft()}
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

/** `@name` at the caret, or null. Names may contain spaces. */
function mentionAt(value: string, caret: number): { start: number; query: string } | null {
  const head = value.slice(0, caret);
  const at = head.lastIndexOf('@');
  if (at < 0) return null;
  const before = at === 0 ? '' : head[at - 1];
  if (before && /[A-Za-z0-9]/.test(before)) return null; // an email, not a mention
  const query = head.slice(at + 1);
  if (query.includes('\n') || query.includes('@')) return null;
  return { start: at, query };
}

/** @ autocomplete over the composer: the project's named agents. */
function MentionMenu({
  matches,
  index,
  onPick,
  onHover,
}: {
  matches: TeamAgent[];
  index: number;
  onPick: (a: TeamAgent) => void;
  onHover: (i: number) => void;
}) {
  if (matches.length === 0) return null;
  return (
    <div className="absolute bottom-full left-0 z-30 mb-2 w-full max-w-md overflow-hidden rounded-md border bg-popover shadow-md">
      <ul className="max-h-64 overflow-y-auto py-1">
        {matches.map((a, i) => (
          <li key={a.id}>
            <button
              type="button"
              className={cn(
                'flex w-full flex-col items-start gap-0.5 px-3 py-1.5 text-left',
                i === index && 'bg-accent'
              )}
              onMouseEnter={() => onHover(i)}
              // mousedown, not click - the textarea's onBlur closes the menu first
              onMouseDown={e => {
                e.preventDefault();
                onPick(a);
              }}
            >
              <span className="text-sm">{a.name}</span>
              {a.description && (
                <span className="line-clamp-1 text-xs text-muted-foreground">{a.description}</span>
              )}
            </button>
          </li>
        ))}
      </ul>
      <p className="border-t px-3 py-1.5 text-xs text-muted-foreground">
        Mentioned agents run in parallel on the same goal.
      </p>
    </div>
  );
}

/** Assistant turn: routed sub-tasks, markdown results, then the A2A channel. */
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
            : task.team?.length
              ? `Team - ${task.team.join(', ')} working in parallel${totalTok ? ` · ${fmtTokens(totalTok)} tokens` : ''}`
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
          {task.phase !== 'planning' && !task.team?.length && plannerTok && (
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
              <MessageResponse className="min-w-0 overflow-x-auto break-words [&_[data-streamdown=code-block]]:my-3">
                {st.output}
              </MessageResponse>
            </TaskContent>
          </Task>
        ))}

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

      <TaskChanges promptId={task.promptId} running={running} />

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

/**
 * Files this run wrote - the same per-prompt diff the workspace shows for an
 * IDE-captured prompt, since an Agent Mode goal is stored as a prompt too.
 */
// ponytail: loaded once the run stops; `get_changes` rescans the folder itself.
function TaskChanges({ promptId, running }: { promptId?: string | null; running: boolean }) {
  const [changes, setChanges] = React.useState<FileChange[] | null>(null);
  const [open, setOpen] = React.useState(false);
  const [openId, setOpenId] = React.useState<string | null>(null);

  React.useEffect(() => {
    if (!promptId || running) return;
    let live = true;
    getChanges(promptId)
      .then(cs => live && setChanges(cs))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [promptId, running]);

  if (!changes) return null;
  const reverted = changes.filter(c => c.reverted).length;
  const shown = changes.find(c => c.id === openId) ?? null;
  return (
    <Task open={open} onOpenChange={setOpen}>
      {/* Stated even at zero, so "no changes" is a fact and not a missing control. */}
      <TaskTrigger
        title={`${changes.length} file${changes.length === 1 ? '' : 's'} changed${
          reverted ? ` · ${reverted} reverted` : ''
        }`}
      />
      <TaskContent>
        <div className="overflow-hidden rounded-lg border bg-card">
          {changes.length === 0 && (
            <p className="px-3 py-2 text-sm text-muted-foreground">
              No file changes recorded for this run.
            </p>
          )}
          {changes.map(c => (
            <button
              key={c.id}
              type="button"
              className={cn(
                'flex w-full items-center gap-2 border-b px-3 py-2 text-left text-sm last:border-b-0 hover:bg-muted/80',
                openId === c.id && 'bg-row-selected'
              )}
              onClick={() => setOpenId(id => (id === c.id ? null : c.id))}
            >
              <FileDiffIcon className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1 truncate font-normal">{c.path}</span>
              {c.reverted ? (
                <span className="shrink-0 text-xs text-muted-foreground">reverted</span>
              ) : null}
            </button>
          ))}
        </div>
        {shown ? (
          <div className="mt-2 overflow-x-auto rounded-lg border">
            <FileDiff change={shown} />
          </div>
        ) : changes.length > 0 ? (
          <p className="mt-2 text-sm text-muted-foreground">
            Select a file to see the lines this run changed.
          </p>
        ) : null}
      </TaskContent>
    </Task>
  );
}

/** One routed sub-task as a chain-of-thought step. */
function SubTaskStep({ subtask: st }: { subtask: AgentSubTask }) {
  const failed = st.status === 'failed';
  const Icon = failed ? XCircleIcon : (KIND_ICONS[st.kind] ?? ListTodoIcon);
  const status =
    st.status === 'done' || failed ? 'complete' : st.status === 'running' ? 'active' : 'pending';
  const limitSwitches = st.attempts.filter(a => a.limit).length;
  const tokens = tokenDetailFor(st);
  const recovered = st.status === 'done' && st.attempts.length > 0;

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
          : `${st.kind} · ${label(st.agent)}${tokens ? ` · ${tokens}` : ''}${
              recovered
                ? ` · finished here after ${st.attempts.length} ${
                    limitSwitches === st.attempts.length ? 'usage-limit switch' : 'failover'
                  }${st.attempts.length === 1 ? '' : 'es'}`
                : ''
            }`
      }
      status={status}
    >
      {st.attempts.length > 0 && (
        <ChainOfThoughtSearchResults>
          {st.attempts.map((a, i) => (
            <ChainOfThoughtSearchResult
              key={i}
              className={cn(
                recovered
                  ? 'text-muted-foreground'
                  : a.limit
                    ? 'text-amber-600'
                    : 'text-destructive'
              )}
              title={a.error}
            >
              {/* the reason, not just "error" — tooltips fail when every agent fails */}
              {recovered ? 'skipped ' : ''}
              {label(a.agent)}: {a.limit ? 'usage limit' : firstSentence(a.error)}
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
  // A team run has no planner, so there is nothing to estimate for one.
  const planner = task.team?.length
    ? 0
    : (task.plannerInputTokens ?? 0) + (task.plannerOutputTokens ?? 0) ||
      estimateTokens(task.goal ?? '');
  return planner + task.subtasks.reduce((n, st) => n + stepTokens(st), 0);
}

/** Enough of an error to act on, without wrapping the whole badge row. */
function firstSentence(err: string) {
  const one = err.trim().split(/(?<=[.!?])\s/)[0] ?? err;
  return one.length > 120 ? `${one.slice(0, 117)}…` : one;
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

/** Compact per-agent usage: name, plan, window bars, one status chip. */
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
