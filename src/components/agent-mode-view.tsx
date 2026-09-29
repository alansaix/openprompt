import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowRightLeftIcon,
  BrainIcon,
  ChevronDownIcon,
  CircleDotIcon,
  CodeIcon,
  CoinsIcon,
  CopyIcon,
  EyeIcon,
  FilePenIcon,
  FileTextIcon,
  FlaskConicalIcon,
  FolderSearchIcon,
  GlobeIcon,
  HammerIcon,
  ListTodoIcon,
  MapIcon,
  MessageSquareIcon,
  PenLineIcon,
  PlusIcon,
  RefreshCwIcon,
  RotateCcwIcon,
  SearchIcon,
  Settings2Icon,
  SquareIcon,
  TerminalIcon,
  TimerIcon,
  Trash2Icon,
  TriangleAlertIcon,
  SparklesIcon,
  WaypointsIcon,
  XCircleIcon,
  XIcon,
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
import {
  Message,
  MessageAction,
  MessageActions,
  MessageContent,
  MessageResponse,
} from '@/components/ai-elements/message';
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
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { cn } from '@/lib/utils';
import { useDraft } from '@/lib/use-draft';
import { fmtTokens, hasMeasured, measuredLines, measuredSource } from '@/lib/measured-usage';
import { foldName, mentionAt, unknownMentions, withMentions } from '@/lib/agent-mentions';
import {
  AgentSettingsView,
  TeamAgentForm,
  useAgentModelOptions,
  type TeamDraft,
} from '@/components/agent-settings-view';
import { FileDiff } from '@/components/diff-sheet';
import { ToolbarSegment, topBarCellClass } from '@/components/project-picker';
import { AgentLogo, groupFileChanges } from '@/components/workspace/shared';
import { PERMISSION_COPY, permissionKey } from '@/lib/legal';
import { PermissionDialog } from '@/components/permission-dialog';
import { useAgentStatus } from '@/lib/use-agent-status';
import {
  agentModeStatus,
  getStore,
  grantPermission,
  permissionStatus,
  ACCOUNT_EVENT,
  AGENT_HEALTH_EVENT,
  AGENT_STATUS_CHANGED,
  AGENT_STREAM_EVENT,
  cancelAgentTask,
  enhanceAgentDraft,
  cancelEnhanceAgentDraft,
  getAgentSession,
  getChanges,
  syncChanges,
  rtkDisable,
  rtkEnable,
  rtkStatus,
  listTeamAgents,
  saveTeamAgent,
  TEAM_AGENTS_CHANGED,
  notifyPendingTeamAgents,
  promptAgentSession,
  setAgentModel,
  setAgentSessionCli,
  setAgentSessionMode,
  AGENT_SESSION_EVENT,
  SETTINGS_CHANGED,
  AGENT_WORK_STAGES,
  DEFAULT_STAGES,
  type AgentBinding,
  type AgentLiveTool,
  type AgentModeStatus,
  type AgentSession,
  type AgentSessionMessage,
  type AgentSessionMode,
  type AgentStream,
  type AgentSubTask,
  type AgentTask,
  type AgentUsage,
  type AgentWorkMode,
  type AgentWorkStage,
  type FileChange,
  type RtkStatus,
  type Store,
  type TeamAgent,
  windowOnScreen,
} from '@/store';

/** Live snapshots of the steps in flight, keyed by `${taskId}:${step}`. */
type Streams = Record<string, AgentStream>;
const streamKey = (taskId: number, step: number) => `${taskId}:${step}`;

/** Whether a turn is a chat reply rather than a run of the pipeline. */
const isChatTurn = (task: AgentTask) => task.mode === 'chat';

/** The newest tool still going, if any. */
const runningTool = (tools: AgentLiveTool[]) => {
  for (let i = tools.length - 1; i >= 0; i--) {
    if (tools[i].status === 'running') return tools[i];
  }
  return null;
};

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
  copilot: 'Copilot',
  pipeline: 'Pipeline',
  openviking: 'OpenViking',
};
/** Roster order, matching the AGENTS table in acp.rs. */
const label = (id: string | null | undefined) => (id ? (AGENT_LABELS[id] ?? id) : '-');

/** Last status per project, so returning to Agent Mode renders at once and refreshes behind. */
const statusCache = new Map<string, AgentModeStatus>();
/**
 * The in-flight chat. Leaving the pane used to unmount this view and drop the
 * streamed reply until the next event, so a running task went blank and only
 * came back when the window was focused again.
 */
const liveViewCache = new Map<
  string,
  { session: AgentSession | null; stream: AgentStream | null }
>();

/** Top-bar roster: connected agents, usage, settings, refresh. */
export function AgentModeToolbar({
  projectId,
  showUsage,
  showSettings,
  onToggleUsage,
  onToggleSettings,
  onRefresh,
  showUsageToggle = true,
  showSettingsToggle = true,
  showRefresh = true,
}: {
  projectId: string;
  showUsage: boolean;
  showSettings: boolean;
  onToggleUsage: () => void;
  onToggleSettings: () => void;
  onRefresh: () => void;
  showUsageToggle?: boolean;
  showSettingsToggle?: boolean;
  showRefresh?: boolean;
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
    <div className="contents">
      {showUsageToggle && (
        <button
          type="button"
          data-agent-panel-toggle
          className={cn(topBarCellClass, showUsage && 'bg-row-selected hover:bg-row-selected')}
          title={showUsage ? 'Hide usage panel' : 'Show usage: plan, limits and rtk'}
          aria-expanded={showUsage}
          aria-pressed={showUsage}
          onClick={onToggleUsage}
        >
          <ToolbarSegment compact label="Usage" active={showUsage} className="pointer-events-none">
            Usage
            <ChevronDownIcon
              className={cn(
                'size-4 shrink-0 transition-transform',
                showUsage ? 'rotate-180 opacity-90' : 'opacity-50'
              )}
            />
          </ToolbarSegment>
        </button>
      )}
      {showSettingsToggle && (
        <button
          type="button"
          data-agent-panel-toggle
          className={cn(topBarCellClass, showSettings && 'bg-row-selected hover:bg-row-selected')}
          title={showSettings ? 'Hide agent settings' : 'Agent settings'}
          aria-expanded={showSettings}
          aria-pressed={showSettings}
          onClick={onToggleSettings}
        >
          <ToolbarSegment
            compact
            label="Agent settings"
            active={showSettings}
            className="pointer-events-none"
          >
            <Settings2Icon className="size-4 shrink-0 opacity-70" />
          </ToolbarSegment>
        </button>
      )}
      {showRefresh && (
        <button
          type="button"
          data-agent-panel-toggle
          className={topBarCellClass}
          title="Refresh agents, usage quotas and rtk"
          disabled={refreshing}
          onClick={refresh}
        >
          <ToolbarSegment compact label="Refresh" className="pointer-events-none">
            <RefreshCwIcon className={cn('size-4 opacity-70', refreshing && 'animate-spin')} />
          </ToolbarSegment>
        </button>
      )}
    </div>
  );
}

/** Icon per sub-task kind, for the chain-of-thought steps. */
const KIND_ICONS = {
  plan: MapIcon,
  reasoning: BrainIcon,
  code: CodeIcon,
  test: FlaskConicalIcon,
  review: EyeIcon,
  docs: FileTextIcon,
  research: SearchIcon,
} as Record<string, typeof BrainIcon>;

/** Icon per work mode - the same one in the composer and on the turn. */
const MODE_ICONS: Record<AgentWorkMode, typeof BrainIcon> = {
  plan: MapIcon,
  build: HammerIcon,
  test: FlaskConicalIcon,
};

/** Short model name for a step: `agent:model` → `model`, and never the id soup. */
function modelShort(model?: string | null) {
  if (!model) return null;
  const m = model.includes(':') ? model.slice(model.indexOf(':') + 1) : model;
  return m.trim() || null;
}

/** Drop stored task ids (`- 1778…: goal`) so Remembered is just the context. */
function rememberedPlain(text: string) {
  return text
    .split('\n')
    .map(line => line.replace(/^\s*-\s+(?:\d+:\s*)?/, '').trim())
    .filter(Boolean)
    .join('\n');
}

/** Session memory, same chrome as the capture-thread Filter. */
function RememberedDropdown({ text }: { text: string }) {
  const plain = rememberedPlain(text);
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            variant="outline"
            size="sm"
            className="h-7 shrink-0 gap-1.5 rounded-sm px-2 text-sm font-normal"
            aria-label="Remembered from earlier sessions"
            title="Remembered from earlier sessions"
          />
        }
      >
        <BrainIcon className="size-3.5 shrink-0" />
        Remembered
        <ChevronDownIcon className="size-3.5 shrink-0 opacity-60" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-80">
        <div className="px-2 py-1.5" onKeyDown={e => e.stopPropagation()}>
          <p className="text-xs font-medium text-muted-foreground">
            Remembered from earlier sessions
          </p>
          <p className="mt-1.5 max-h-[min(11rem,32vh)] overflow-x-auto overflow-y-auto whitespace-pre-wrap break-words text-sm font-normal leading-relaxed text-muted-foreground sm:max-h-44">
            {plain}
          </p>
        </div>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** "Cursor · sonnet" - who ran a step and on what. */
function ranOn(st: AgentSubTask) {
  const m = modelShort(st.model);
  return m ? `${label(st.agent)} · ${m}` : label(st.agent);
}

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
  /** When set with liveClearKey, only drop this session instead of the whole live pane. */
  forgetChatId?: string | null;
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
  forgetChatId = null,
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
  /** The mode that pending Enhance ask was for, so the retry keeps it. */
  const pendingQuick = React.useRef(false);

  React.useEffect(() => {
    setPendingGoal(null);
    setPendingCli(null);
  }, [projectId]);

  const [status, setStatus] = React.useState<AgentModeStatus | null>(
    () => statusCache.get(projectId) ?? null
  );
  const cachedLive = liveViewCache.get(projectId);
  const [liveSession, setLiveSession] = React.useState<AgentSession | null>(
    () => cachedLive?.session ?? statusCache.get(projectId)?.session ?? null
  );
  const [liveStream, setLiveStream] = React.useState<AgentStream | null>(
    () => cachedLive?.stream ?? null
  );
  const seenProject = React.useRef(projectId);
  if (seenProject.current !== projectId) {
    seenProject.current = projectId;
    const next = liveViewCache.get(projectId);
    setLiveSession(next?.session ?? statusCache.get(projectId)?.session ?? null);
    setLiveStream(next?.stream ?? null);
  }
  /**
   * Messages sent while a task runs. They are not lost and not interleaved
   * with the run: each starts as the next turn when the current one ends.
   */
  const [queue, setQueue] = React.useState<string[]>([]);
  const [mode, setMode] = React.useState<AgentSessionMode>('build');
  const [cli, setCli] = React.useState<string>('');
  const [savedSession, setSavedSession] = React.useState<AgentSession | null>(null);
  const [loadingSaved, setLoadingSaved] = React.useState(false);
  /** Which saved chat `savedSession` holds, so a re-run doesn't refetch it. */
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
  /** Bumped by each Enhance and by Stop; a reply for an older run is dropped. */
  const enhanceRun = React.useRef(0);
  // named team agents for this project, and the open @ autocomplete
  const [team, setTeam] = React.useState<TeamAgent[]>([]);
  const [mention, setMention] = React.useState<{ start: number; query: string } | null>(null);
  const [mentionIndex, setMentionIndex] = React.useState(0);
  const textareaRef = React.useRef<HTMLTextAreaElement>(null);
  // A new team agent defined from the composer (`@name` that matches nobody).
  const [newAgent, setNewAgent] = React.useState<TeamDraft | null>(null);
  const [savingAgent, setSavingAgent] = React.useState(false);
  const modelOptions = useAgentModelOptions();

  const viewingSaved = selectedChatId !== null;
  const session = viewingSaved ? savedSession : liveSession;
  const pendingSend = !viewingSaved && !liveSession ? optimisticGoal : null;

  React.useEffect(() => {
    if (liveSession) setOptimisticGoal(null);
  }, [liveSession]);

  React.useEffect(() => {
    if (liveSession && liveSession.projectId !== projectId) return;
    const cur = liveViewCache.get(projectId) ?? { session: null, stream: null };
    liveViewCache.set(projectId, { ...cur, session: liveSession });
  }, [projectId, liveSession]);

  React.useEffect(() => {
    if (liveStream && liveStream.projectId !== projectId) return;
    const cur = liveViewCache.get(projectId) ?? { session: null, stream: null };
    liveViewCache.set(projectId, { ...cur, stream: liveStream });
  }, [projectId, liveStream]);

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
      // rtk answers on its own: its status starts the rtk binary, and the
      // roster and composer must not wait for that.
      void rtkStatus()
        .then(setRtk)
        .catch(() => {});
      return agentModeStatus(projectId, force)
        .then(s => {
          statusCache.set(projectId, s);
          setStatus(s);
          if (s.session && s.session.projectId === projectId) {
            setLiveSession(s.session);
          } else {
            setLiveSession(cur =>
              cur && cur.projectId === projectId && cur.status === 'running' ? cur : null
            );
          }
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
    if (forgetChatId) {
      setLiveSession(cur => {
        if (cur?.id !== forgetChatId) return cur;
        setQueue([]);
        return null;
      });
      setSavedSession(cur => (cur?.id === forgetChatId ? null : cur));
      setLiveStream(s => (s?.sessionId === forgetChatId ? null : s));
      if (loadedChat.current === `${projectId}:${forgetChatId}`) loadedChat.current = null;
      return;
    }
    setLiveSession(null);
    setLiveStream(null);
    setQueue([]);
    setDraft('');
  }, [liveClearKey, forgetChatId, projectId]);

  // Plan / Build and CLI follow the open session, else the last pick / first connected.
  React.useEffect(() => {
    if (session?.mode) setMode(session.mode);
    if (session?.cli) setCli(session.cli);
  }, [session?.id, session?.mode, session?.cli]);

  React.useEffect(() => {
    const ids = status?.available ?? [];
    if (!ids.length) return;
    if (!cli || !ids.includes(cli)) setCli(ids[0]);
  }, [cli, status?.available]);

  React.useEffect(() => {
    if (!selectedChatId) {
      loadedChat.current = null;
      setSavedSession(null);
      setLoadingSaved(false);
      return;
    }
    if (loadedChat.current === `${projectId}:${selectedChatId}`) return;
    let alive = true;
    setLoadingSaved(true);
    getAgentSession(selectedChatId)
      .then(t => {
        if (alive) {
          loadedChat.current = `${projectId}:${selectedChatId}`;
          setSavedSession(t);
        }
      })
      .catch(e => {
        if (alive) {
          toast.error(String(e));
          if (loadedChat.current !== `${projectId}:${selectedChatId}`) onSelectChat(null);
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
    if (!liveSession || pendingGoal || pendingCli) return;
    pendingEnhance.current = false;
    const texts = [
      liveSession.error,
      ...liveSession.messages.flatMap(m =>
        m.parts
          .filter((p): p is { type: 'error'; text: string } => p.type === 'error')
          .map(p => p.text)
      ),
    ];
    for (const text of texts) {
      if (!text) continue;
      const key = permissionDeniedKey(text);
      if (!key) continue;
      if (key === permissionKey('project', projectId)) {
        const goal = liveSession.messages.filter(m => m.role === 'user').at(-1);
        const userText = goal?.parts.find(p => p.type === 'text');
        setPendingGoal(userText && userText.type === 'text' ? userText.text : '');
        return;
      }
      if (key.startsWith('cli:')) {
        const goal = liveSession.messages.filter(m => m.role === 'user').at(-1);
        const userText = goal?.parts.find(p => p.type === 'text');
        setPendingCli({
          id: key.slice(4),
          goal: userText && userText.type === 'text' ? userText.text : '',
        });
        return;
      }
    }
  }, [liveSession, pendingGoal, pendingCli, projectId]);

  React.useEffect(() => {
    let alive = true;
    const un = listen<AgentSession>(AGENT_SESSION_EVENT, e => {
      if (!alive || e.payload.projectId !== projectId) return;
      const next = e.payload;
      setLiveSession(next);
      if (selectedChatId && next.id === selectedChatId) setSavedSession(next);
      const finished = next.status !== 'running';
      if (finished) {
        setLiveStream(s => (s?.sessionId === next.id ? null : s));
        void loadStatus();
        onContextChanged?.();
      }
    });
    return () => {
      alive = false;
      un.then(f => f());
    };
  }, [projectId, selectedChatId, loadStatus, onContextChanged]);

  React.useEffect(() => {
    let alive = true;
    const un = listen<AgentStream>(AGENT_STREAM_EVENT, e => {
      if (!alive || e.payload.projectId !== projectId) return;
      const s = e.payload;
      if (!s.sessionId) return;
      setLiveStream(cur => {
        if (cur && cur.sessionId === s.sessionId && s.text.length < cur.text.length && !s.done) {
          return {
            ...s,
            text: cur.text,
            tools: s.tools.length >= cur.tools.length ? s.tools : cur.tools,
            files: s.files.length >= cur.files.length ? s.files : cur.files,
            todos: s.todos.length >= cur.todos.length ? s.todos : cur.todos,
          };
        }
        return s;
      });
    });
    return () => {
      alive = false;
      un.then(f => f());
    };
  }, [projectId]);

  React.useEffect(() => {
    let alive = true;
    const onStatus = () => {
      if (alive) void loadStatus(false);
    };
    window.addEventListener(AGENT_STATUS_CHANGED, onStatus);
    const un = listen(AGENT_HEALTH_EVENT, onStatus);
    return () => {
      alive = false;
      window.removeEventListener(AGENT_STATUS_CHANGED, onStatus);
      un.then(f => f());
    };
  }, [loadStatus]);

  React.useEffect(() => {
    let alive = true;
    // The plan refreshes every minute, tray included, and a status load starts
    // rtk and the connected agents' sign-in checks - only for a window on screen.
    const un = listen(ACCOUNT_EVENT, () => {
      void windowOnScreen().then(on => {
        if (on && alive) void loadStatus(false);
      });
    });
    return () => {
      alive = false;
      un.then(f => f());
    };
  }, [loadStatus]);

  const liveRunning = liveSession?.status === 'running';
  const running = liveRunning && (!viewingSaved || liveSession?.id === selectedChatId);
  const available = status?.available ?? [];
  const failover = useFailoverOn();
  const statusLoading = status === null;
  const canRun = (statusLoading || available.length > 0) && !!folder && !starting;
  const showIdleEmpty =
    available.length > 0 &&
    !session &&
    !pendingSend &&
    queue.length === 0 &&
    !(viewingSaved && loadingSaved);

  const start = async (goal: string, justGranted = false) => {
    pendingEnhance.current = false;
    if (!projectId || !folder) {
      toast.error('Choose a project first - Agent Mode works inside one project’s folders.');
      setDraft(goal);
      return;
    }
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
    setOptimisticGoal(goal);
    try {
      const sid = viewingSaved ? selectedChatId : liveSession?.id;
      const started = await promptAgentSession(projectId, folder, goal, sid, mode, cli || null);
      if (started.sessionId && viewingSaved) onSelectChat(started.sessionId);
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
      if (rewrite) await enhanceDraft(goal, pendingQuick.current);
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
      await enhanceDraft(pending.goal, pendingQuick.current);
      return;
    }
    if (liveRunning) return;
    await start(pending.goal);
  };

  const submit = (message: PromptInputMessage) => {
    const goal = message.text.trim();
    if (!goal || starting) return;
    if (!statusLoading && available.length === 0) {
      toast.error('No agent is connected - connect one to send this.');
      return;
    }
    if (!folder) {
      toast.error('Link a folder to this project first - the agents run inside it.');
      return;
    }
    setDraft('');
    if (liveRunning) {
      if (viewingSaved && liveSession && liveSession.id !== selectedChatId) {
        toast.error('A task is running - wait for it to finish before continuing another chat.');
        setDraft(goal);
        return;
      }
      if (captureOnly) onSelectChat(null);
      setQueue(q => [...q, goal]);
      return;
    }
    void (async () => {
      if (captureOnly) onSelectChat(null);
      await start(goal, false);
    })();
  };

  // The run ended: the first queued message is the next turn. `optimisticGoal`
  // covers the gap between a start and its first event, so one message goes.
  const draining = React.useRef(false);
  React.useEffect(() => {
    if (liveRunning || starting || optimisticGoal || queue.length === 0) return;
    if (draining.current || pendingGoal || pendingCli) return; // a permission ask comes first
    const [next, ...rest] = queue;
    draining.current = true;
    setQueue(rest);
    void start(next).finally(() => {
      draining.current = false;
    });
  }, [liveRunning, starting, optimisticGoal, queue, pendingGoal, pendingCli]);

  const unqueue = (i: number) => setQueue(q => q.filter((_, j) => j !== i));

  // Same Smart Enhance the tray offers for outside apps, on the in-app draft.
  // `retry` is the text a just-granted permission was asked for.
  // Quick Enhance needs no project files, so it skips the permission asks.
  const enhanceDraft = async (retry?: string, quick = false) => {
    const text = (retry ?? draft).trim();
    if (!text || enhancing) return;
    if (retry) setDraft(text);
    const granted =
      quick ||
      (await permissionStatus()
        .then(p => projectIsGranted(p.granted, projectId))
        .catch(() => false));
    if (!granted) {
      pendingEnhance.current = true;
      setPendingGoal(text);
      return;
    }
    pendingQuick.current = quick;
    const run = ++enhanceRun.current;
    setEnhancing(true);
    try {
      const r = await enhanceAgentDraft(projectId, folder, text, quick);
      if (run !== enhanceRun.current) return; // stopped
      setDraft(
        withMentions(
          text,
          r.text,
          team.map(a => a.name)
        )
      );
    } catch (e) {
      if (run !== enhanceRun.current) return; // stopped: its "Cancelled" is expected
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
      if (run === enhanceRun.current) setEnhancing(false);
    }
  };

  // The draft stays as it was typed.
  const stopEnhance = () => {
    enhanceRun.current++;
    setEnhancing(false);
    void cancelEnhanceAgentDraft().catch(() => {});
  };

  // Which team agents still match the half-typed @name.
  const mentionMatches = React.useMemo(() => {
    if (!mention) return [];
    const q = foldName(mention.query);
    return team
      .filter(a => {
        const n = foldName(a.name);
        return n === q || n.startsWith(q);
      })
      .slice(0, 8);
  }, [mention, team]);

  React.useEffect(() => setMentionIndex(0), [mention?.query, mention?.start]);

  const teamNames = React.useMemo(() => team.map(a => a.name), [team]);

  React.useEffect(() => {
    notifyPendingTeamAgents(projectId, unknownMentions(draft, teamNames));
    return () => {
      notifyPendingTeamAgents(projectId, []);
    };
  }, [projectId, draft, teamNames]);

  // A typed `@name` nobody has yet can be defined right here, mid-sentence.
  // A prefix of an existing name (`@Frontend` → "Frontend Developer") is not new.
  const canCreate =
    !!mention &&
    foldName(mention.query).length > 0 &&
    !team.some(a => {
      const n = foldName(a.name);
      const q = foldName(mention.query);
      return n === q || n.startsWith(q);
    });
  const menuRows = mentionMatches.length + (canCreate ? 1 : 0);

  /** Replace the `@query` at the caret with `@Name `. */
  const insertName = (name: string, at?: { start: number }) => {
    const el = textareaRef.current;
    const m = at ?? mention;
    if (!m || !el) return;
    const caret = el.selectionStart ?? draft.length;
    const next = `${draft.slice(0, m.start)}@${name} ${draft.slice(caret)}`;
    const pos = m.start + name.length + 2;
    setDraft(next);
    setMention(null);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(pos, pos);
    });
  };
  const insertMention = (a: TeamAgent) => insertName(a.name);

  /** Where the `@` was when the create dialog opened, so the name lands there. */
  const pendingMentionAt = React.useRef<{ start: number } | null>(null);
  const openCreateAgent = () => {
    if (!mention) return;
    pendingMentionAt.current = { start: mention.start };
    setNewAgent({ name: mention.query.trim(), description: '', url: '', model: '' });
    setMention(null);
  };
  const saveNewAgent = async () => {
    const name = newAgent?.name.trim();
    if (!newAgent || !name || savingAgent) return;
    setSavingAgent(true);
    try {
      await saveTeamAgent(
        projectId,
        name,
        newAgent.description,
        newAgent.url,
        undefined,
        newAgent.model
      );
      setNewAgent(null);
      await loadTeam();
      // The @ token is still in the draft; complete it with the saved name.
      const at = pendingMentionAt.current;
      pendingMentionAt.current = null;
      if (at) {
        const el = textareaRef.current;
        const caret = el?.selectionStart ?? draft.length;
        const end = Math.max(caret, at.start + 1);
        const next = `${draft.slice(0, at.start)}@${name} ${draft.slice(end)}`;
        setDraft(next);
        const pos = at.start + name.length + 2;
        requestAnimationFrame(() => {
          el?.focus();
          el?.setSelectionRange(pos, pos);
        });
      }
      toast(`@${name} is on the team`);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setSavingAgent(false);
    }
  };

  const onComposerKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (menuRows === 0) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const d = e.key === 'ArrowDown' ? 1 : -1;
      setMentionIndex(i => (i + d + menuRows) % menuRows);
    } else if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault();
      const pick = mentionMatches[mentionIndex];
      if (pick) insertMention(pick);
      else if (canCreate) openCreateAgent();
      else if (mentionMatches[0]) insertMention(mentionMatches[0]);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setMention(null);
    }
  };

  // ponytail: @ token is read at the caret on input only.
  const onDraftChange = (value: string, caret: number) => {
    setDraft(value);
    setMention(mentionAt(value, caret, teamNames));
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
          {showIdleEmpty && !captureOnly && status.contextAbstract.trim() ? (
            <div className="absolute right-3 top-3 z-10">
              <RememberedDropdown text={status.contextAbstract.trim()} />
            </div>
          ) : null}
          <ConversationContent
            className={cn(
              'mx-auto w-full max-w-3xl',
              captureOnly && 'justify-start gap-4 p-0 px-4 pt-2 pb-12',
              showIdleEmpty && !captureOnly && 'p-0'
            )}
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
                  <Shimmer className="text-sm">Starting…</Shimmer>
                </Message>
                <QueuedMessages queue={queue} onRemove={unqueue} />
              </>
            ) : session ? (
              <>
                {sessionTurns(session.messages).map((turn, i, all) => {
                  const last = i === all.length - 1;
                  const running =
                    last &&
                    session.status === 'running' &&
                    (!viewingSaved || liveSession?.id === session.id);
                  return (
                    <SessionTurn
                      key={turn.user.id}
                      session={session}
                      turn={turn}
                      last={last}
                      running={running}
                      saved={viewingSaved}
                      starting={starting}
                      live={running && liveStream?.sessionId === session.id ? liveStream : null}
                      onResubmit={text => submit({ text, files: [] })}
                    />
                  );
                })}
                {!viewingSaved && optimisticGoal && session.status !== 'running' && (
                  <>
                    <Message from="user">
                      <MessageContent>{optimisticGoal}</MessageContent>
                    </Message>
                    <Message from="assistant">
                      <Shimmer className="text-sm">Starting…</Shimmer>
                    </Message>
                  </>
                )}
                {!viewingSaved && <QueuedMessages queue={queue} onRemove={unqueue} />}
              </>
            ) : available.length === 0 ? (
              <div className="mt-11">
                <ConnectIntro onConnect={onOpenAgentSettings} />
              </div>
            ) : (
              <div className="mt-11">
                <ChatIntro
                  available={available}
                  failover={failover}
                  onConnect={onOpenAgentSettings}
                />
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

      {/* Hidden on Captures (read-only). Stays on saved chats so sending continues them. */}
      {!captureOnly && (
        <div className="shrink-0 bg-background p-3">
          <div className="relative mx-auto w-full max-w-3xl">
            <PreflightNotes usage={status.usage} available={available} onRefresh={refresh} />
            <MentionMenu
              matches={mentionMatches}
              index={mentionIndex}
              createName={canCreate ? mention?.query.trim() : undefined}
              onPick={insertMention}
              onCreate={openCreateAgent}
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
                    !statusLoading && available.length === 0
                      ? 'No agent connected yet - connect one above, then send.'
                      : !folder
                        ? 'Link a folder to this project - the agents run inside it.'
                        : liveRunning && !viewingSaved
                          ? 'Ask or add something - it is sent when this turn finishes.'
                          : viewingSaved
                            ? 'Reply to continue this chat…'
                            : mode === 'plan'
                              ? 'Ask anything - Plan mode answers without editing files.'
                              : 'Ask anything, or describe work to build in this project.'
                  }
                  readOnly={enhancing}
                />
              </PromptInputBody>
              <PromptInputFooter>
                <ModeCliChips
                  mode={mode}
                  cli={cli}
                  available={available}
                  disabled={liveRunning}
                  onMode={next => {
                    setMode(next);
                    const id = session?.id;
                    if (id) void setAgentSessionMode(id, next).catch(e => toast.error(String(e)));
                  }}
                  onCli={next => {
                    setCli(next);
                    const id = session?.id;
                    if (id) void setAgentSessionCli(id, next).catch(e => toast.error(String(e)));
                  }}
                />
                <div className="ml-auto flex shrink-0 items-center gap-1">
                  {enhancing ? (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="h-7 gap-1.5 px-2 text-sm font-normal text-muted-foreground"
                      title="Stop enhancing - the draft stays as you typed it"
                      onClick={stopEnhance}
                    >
                      <SparklesIcon className="size-3.5 animate-pulse" />
                      Enhancing…
                      <SquareIcon className="size-3 fill-current" />
                    </Button>
                  ) : (
                    <DropdownMenu>
                      <DropdownMenuTrigger
                        render={
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            className="h-7 gap-1.5 px-2 text-sm font-normal text-muted-foreground"
                            title="Rewrite the draft before running it"
                            disabled={!draft.trim() || liveRunning}
                          />
                        }
                      >
                        <SparklesIcon className="size-3.5" />
                        Enhance
                        <ChevronDownIcon className="size-3 opacity-60" />
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end" className="w-56">
                        <DropdownMenuItem
                          title="Rewrite with project context"
                          onClick={() => void enhanceDraft()}
                        >
                          <SparklesIcon className="size-3.5" />
                          Smart Enhance
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          title="Fix the wording of the draft alone - no project context"
                          onClick={() => void enhanceDraft(undefined, true)}
                        >
                          <PenLineIcon className="size-3.5" />
                          Quick Enhance
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  )}
                  {running && (
                    <Button
                      type="button"
                      variant="outline"
                      size="icon-sm"
                      className="size-8 rounded-full"
                      title="Stop the running task - finished steps are kept"
                      aria-label="Stop"
                      onClick={() => cancelAgentTask().catch(e => toast.error(String(e)))}
                    >
                      <SquareIcon className="size-3.5" />
                    </Button>
                  )}
                  <PromptInputSubmit
                    status={starting ? 'submitted' : undefined}
                    disabled={!canRun || !draft.trim()}
                    title={
                      liveRunning
                        ? 'Send - it waits for the running turn to finish'
                        : mode === 'plan'
                          ? 'Send - Plan (no file edits)'
                          : 'Send - Build'
                    }
                  />
                </div>
              </PromptInputFooter>
            </PromptInput>
          </div>
        </div>
      )}

      {/* Define a team agent without leaving the composer: `@Name` → this. */}
      <AlertDialog
        open={newAgent !== null}
        onOpenChange={o => !o && !savingAgent && setNewAgent(null)}
      >
        <AlertDialogContent className="data-[size=default]:sm:max-w-lg">
          <AlertDialogHeader>
            <AlertDialogTitle>New agent</AlertDialogTitle>
            <AlertDialogDescription>
              A named role for this project. Its description is the agent's brief; @mention it with
              others and they work as a team until the goal is reached.
            </AlertDialogDescription>
          </AlertDialogHeader>
          {newAgent && (
            <TeamAgentForm
              draft={newAgent}
              projectId={projectId}
              folder={folder}
              agents={modelOptions.agents}
              includeOpenPrompt={modelOptions.includeOpenPrompt}
              hostedModels={modelOptions.hostedModels}
              busy={savingAgent}
              onChange={setNewAgent}
              onSave={() => void saveNewAgent()}
              onCancel={() => setNewAgent(null)}
            />
          )}
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

/** "Plan · Build" - the stages a task would run through, as words. */
/** Agent settings → "Switch agents when usage runs out". Missing means on. */
function useFailoverOn() {
  const [on, setOn] = React.useState(true);
  React.useEffect(() => {
    getStore()
      .then(s => setOn(s.settings?.agentMode?.failover !== false))
      .catch(() => {});
    const onSaved = (e: Event) => {
      const settings = (e as CustomEvent<Store>).detail?.settings;
      if (settings) setOn(settings.agentMode?.failover !== false);
    };
    window.addEventListener(SETTINGS_CHANGED, onSaved);
    return () => window.removeEventListener(SETTINGS_CHANGED, onSaved);
  }, []);
  return on;
}

/**
 * The empty chat once something is connected: what to type, what it runs on,
 * and the reason to use the chat over any one CLI - it outlasts their limits.
 */
function ChatIntro({
  available,
  failover,
  onConnect,
}: {
  available: string[];
  failover: boolean;
  onConnect?: () => void;
}) {
  const several = available.length > 1;
  return (
    <div className="flex flex-col items-center gap-3 px-6 py-16 text-center">
      <p className="text-sm font-medium">Start a chat</p>
      <p className="max-w-sm text-sm text-muted-foreground">
        Ask a question or describe work. Plan answers without editing; Build can change files.
      </p>
      <div className="flex flex-wrap items-center justify-center gap-1.5">
        {available.map(id => (
          <span
            key={id}
            className="inline-flex items-center gap-1.5 rounded-full border bg-card px-2 py-0.5 text-xs text-muted-foreground"
          >
            <AgentLogo id={id} className="size-3.5" />
            {label(id)}
          </span>
        ))}
      </div>
      <div className="mt-2 flex max-w-sm items-start gap-2.5 rounded-lg border bg-muted/40 px-3 py-2.5 text-left">
        <ArrowRightLeftIcon className="mt-0.5 size-4 shrink-0 text-primary" />
        <div className="min-w-0 space-y-1 text-sm">
          <p className="font-medium">Never stuck on a usage limit</p>
          <p className="text-muted-foreground">
            {several && failover
              ? 'When one model runs out of usage, the chat switches to the next connected agent on its own and carries your conversation over.'
              : several
                ? 'Turn on "Switch agents when usage runs out" in Agent settings and the chat moves to the next model whenever one hits its limit.'
                : 'Connect another agent and the chat switches to it on its own when this one runs out of usage - conversation and all.'}
          </p>
          {!several && onConnect && (
            <button
              type="button"
              className="text-sm text-primary underline-offset-4 hover:underline"
              onClick={onConnect}
            >
              Connect another agent
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/**
 * Nothing connected yet. People who already installed Claude or Codex read
 * "Connect" as "download something": say what it does, and what it does not.
 */
function ConnectIntro({ onConnect }: { onConnect?: () => void }) {
  return (
    <div className="flex flex-col items-center gap-3 px-6 py-16 text-center">
      <p className="text-sm font-medium">Connect an agent to OpenPrompt</p>
      <p className="max-w-sm text-sm text-muted-foreground">
        The OpenPrompt chat runs on the coding agents you connect to it - Claude, Codex, Cursor and
        the rest - or on OpenPrompt&apos;s hosted agent, with nothing to install.
      </p>
      <ul className="max-w-sm space-y-1.5 rounded-lg border bg-muted/40 px-3 py-2.5 text-left text-sm text-muted-foreground">
        <li className="flex gap-2">
          <CheckIcon className="mt-0.5 size-3.5 shrink-0 text-primary" />
          <span>
            Already installed? Connecting downloads nothing - it lets OpenPrompt use the CLI you
            have, signed in to your own account.
          </span>
        </li>
        <li className="flex gap-2">
          <CheckIcon className="mt-0.5 size-3.5 shrink-0 text-primary" />
          <span>
            Connect two or more and the chat switches to the next one on its own when a model runs
            out of usage.
          </span>
        </li>
        <li className="flex gap-2">
          <CheckIcon className="mt-0.5 size-3.5 shrink-0 text-primary" />
          <span>Terminal tabs above run a CLI on its own; they work without connecting.</span>
        </li>
      </ul>
      {onConnect && (
        <Button className="mt-1" onClick={onConnect}>
          <WaypointsIcon className="size-4" />
          Connect an agent
        </Button>
      )}
    </div>
  );
}

export function stageLabel(stages: readonly AgentWorkStage[]): string {
  const list = stages.length ? stages : DEFAULT_STAGES;
  return list.map(s => AGENT_WORK_STAGES.find(m => m.id === s)?.label ?? s).join(' · ');
}

/** @ autocomplete over the composer: the project's named agents, plus "new agent". */
function MentionMenu({
  matches,
  index,
  createName,
  onPick,
  onCreate,
  onHover,
}: {
  matches: TeamAgent[];
  index: number;
  /** The typed name when it matches nobody - offered as a new agent. */
  createName?: string;
  onPick: (a: TeamAgent) => void;
  onCreate: () => void;
  onHover: (i: number) => void;
}) {
  if (matches.length === 0 && !createName) return null;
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
        {createName && (
          <li>
            <button
              type="button"
              className={cn(
                'flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm',
                index === matches.length && 'bg-accent'
              )}
              onMouseEnter={() => onHover(matches.length)}
              onMouseDown={e => {
                e.preventDefault();
                onCreate();
              }}
            >
              <PlusIcon className="size-3.5 text-muted-foreground" />
              New agent “{createName}”
            </button>
          </li>
        )}
      </ul>
      <p className="border-t px-3 py-1.5 text-xs text-muted-foreground">
        Mentioned agents work on the goal as a team, in rounds, until it is reached.
      </p>
    </div>
  );
}

/**
 * Assistant turn, easy to scan: one status line (mode, who, how long), the
 * result the user came for expanded, and everything else - steps, messages,
 * tokens, file changes - folded under it.
 */
export function PipelineTurn({
  task,
  saved = false,
  streams,
}: {
  task: AgentTask;
  saved?: boolean;
  /** Live views of the steps in flight - only for the turn that is running. */
  streams?: Streams;
}) {
  const running = task.phase === 'planning' || task.phase === 'running';
  if (isChatTurn(task)) {
    return <ChatTurn task={task} stream={streams?.[streamKey(task.id, 1)]} />;
  }
  return <TaskTurn task={task} saved={saved} running={running} streams={streams} />;
}

/**
 * A conversational reply: the agent's words, streamed as they come, and the
 * name of who answered. No stages, steps or file changes - none happened.
 */
function ChatTurn({ task, stream }: { task: AgentTask; stream?: AgentStream }) {
  const running = task.phase === 'planning' || task.phase === 'running';
  const st = task.subtasks[0];
  const text = running ? (stream?.text ?? '') : (st?.output ?? '');
  const who = st?.agent ? ranOn(st) : null;
  return (
    <>
      {running && !text.trim() ? (
        <Shimmer className="text-sm">
          {(stream && toolLine(runningTool(stream.tools), task.folder)) ||
            (who ? `${who} is replying…` : 'Replying…')}
        </Shimmer>
      ) : null}
      {text.trim() ? (
        <MessageResponse className="min-w-0 overflow-x-auto break-words [&_[data-streamdown=code-block]]:my-3">
          {text}
        </MessageResponse>
      ) : null}
      {running && stream && stream.tools.length > 0 && (
        <LiveTools tools={stream.tools} root={task.folder} compact />
      )}
      {!running && task.phase === 'error' && task.error && (
        <p className="text-sm text-destructive" title={task.error}>
          {firstSentence(task.error)}
        </p>
      )}
      {!running && task.phase === 'cancelled' && (
        <p className="text-sm text-muted-foreground">Stopped.</p>
      )}
      {!running && who && (
        <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <MessageSquareIcon className="size-3" />
          {who}
        </p>
      )}
    </>
  );
}

/** The assistant turn of a pipeline run - see [`PipelineTurn`]. */
function TaskTurn({
  task,
  saved,
  running,
  streams,
}: {
  task: AgentTask;
  saved: boolean;
  running: boolean;
  streams?: Streams;
}) {
  const mode: AgentWorkMode = task.mode === 'chat' ? 'build' : (task.mode ?? 'build');
  const team = !!task.team?.length;
  // The live view of whatever is running now - a step, or the coordinator.
  const liveNow = React.useMemo(() => {
    if (!streams || !running) return [];
    return Object.values(streams)
      .filter(s => s.taskId === task.id && !(s.step === 0 && s.done))
      .sort((a, b) => a.step - b.step);
  }, [streams, running, task.id]);
  const activity = currentActivity(liveNow, task.folder);
  const seconds =
    task.finishedAt && task.finishedAt > task.startedAt
      ? Math.max(1, Math.round((task.finishedAt - task.startedAt) / 1000))
      : null;
  const totalTok = taskTokens(task);
  const done = task.subtasks.filter(st => st.status === 'done');
  const failed = task.subtasks.filter(st => st.status === 'failed');
  // What the user came for: the plan, the coordinator's verdict, or the last report.
  const result = done.length ? done[done.length - 1] : null;
  const showResult = !running && !!result?.output;
  // Steps stay open while the work happens; afterwards the result leads.
  const [stepsOpen, setStepsOpen] = React.useState(running);
  React.useEffect(() => {
    if (running) setStepsOpen(true);
  }, [running]);
  const [openReports, setOpenReports] = React.useState<ReadonlySet<number>>(() => new Set());
  const [detailsOpen, setDetailsOpen] = React.useState(false);
  const [toolsOpen, setToolsOpen] = React.useState(false);
  // What the agent did, once it is done: real actions, not its notes to itself.
  const usedTools = running ? [] : (task.tools ?? []).filter(t => t.kind !== 'think');
  // A step list, unless it would be one finished step with nothing to add (no
  // model switch, no failure): that step is the turn itself.
  const soleStep =
    !team &&
    task.subtasks.length === 1 &&
    task.subtasks[0].status === 'done' &&
    task.subtasks[0].attempts.length === 0;
  const showSteps =
    task.subtasks.length > 0 && !(running && !team && task.subtasks.length <= 1) && !soleStep;
  const toggleReport = (id: number, open: boolean) =>
    setOpenReports(prev => {
      const next = new Set(prev);
      if (open) next.add(id);
      else next.delete(id);
      return next;
    });

  const channel = task.messages.filter(m => m.kind !== 'context' && m.kind !== 'plan');
  const ModeIcon = MODE_ICONS[mode];
  // "Plan · Build · Test" for a run with stages; the mode alone for older chats.
  const modeLabel = (task.stages?.length ? task.stages : [mode])
    .map(s => AGENT_WORK_STAGES.find(m => m.id === s)?.label ?? s)
    .join(' · ');
  const [planOpen, setPlanOpen] = React.useState(false);

  return (
    <>
      {/* one line: what kind of run, who did it, where it stands */}
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-muted-foreground">
        {running ? (
          <Shimmer className="text-sm">
            {`${modeLabel}${
              activity
                ? ` · ${activity}`
                : task.phase === 'planning'
                  ? mode === 'plan'
                    ? ' · reading…'
                    : ' · planning…'
                  : ''
            }`}
          </Shimmer>
        ) : (
          <>
            <Badge variant="outline" className="h-5 gap-1 rounded-sm px-1.5 text-sm font-normal">
              <ModeIcon className="size-3" />
              {team ? `${modeLabel} · team` : modeLabel}
            </Badge>
            <span className={cn(task.phase === 'error' && 'text-destructive')}>
              {statusLine(task, mode, team, done.length, failed.length, seconds, saved)}
            </span>
          </>
        )}
      </div>

      {/* the Plan stage's words, folded once the next stages ran */}
      {task.plan && !team && (
        <Collapsible open={planOpen} onOpenChange={setPlanOpen}>
          <CollapsibleTrigger className="flex items-center gap-1.5 text-xs text-muted-foreground hover:text-foreground">
            <MapIcon className="size-3.5" />
            Plan{task.planner && task.planner !== 'pipeline' ? ` · ${label(task.planner)}` : ''}
            <ChevronDownIcon
              className={cn('size-3.5 transition-transform', planOpen && 'rotate-180')}
            />
          </CollapsibleTrigger>
          <CollapsibleContent>
            <MessageResponse className="mt-1 min-w-0 overflow-x-auto break-words text-sm">
              {task.plan}
            </MessageResponse>
          </CollapsibleContent>
        </Collapsible>
      )}

      {/* the tools it used, folded: the answer is what the turn is for */}
      {usedTools.length > 0 && (
        <Task open={toolsOpen} onOpenChange={setToolsOpen}>
          <TaskTrigger
            title={`Used ${usedTools.length} tool${usedTools.length === 1 ? '' : 's'}`}
          />
          <TaskContent>
            <div className="max-h-72 overflow-y-auto pr-1">
              <LiveTools tools={usedTools} root={task.folder} settled />
            </div>
          </TaskContent>
        </Task>
      )}

      {/* the answer, in the agent's words */}
      {showResult && result && (
        <div className="min-w-0 space-y-1">
          {team && task.summary ? (
            <p className="text-sm leading-relaxed">{task.summary}</p>
          ) : (
            <MessageResponse className="min-w-0 overflow-x-auto break-words [&_[data-streamdown=code-block]]:my-3">
              {team ? lastRoundOf(result.output) : result.output}
            </MessageResponse>
          )}
          {!team && task.subtasks.length > 1 && (
            <p className="text-xs text-muted-foreground">
              From step {result.id} · {ranOn(result)}
            </p>
          )}
        </div>
      )}
      {!running && task.phase === 'error' && task.error && !showResult && (
        <p className="text-sm text-destructive" title={task.error}>
          {firstSentence(task.error)}
        </p>
      )}

      {/* the planner reading the repo, before there are steps */}
      {task.phase === 'planning' &&
        liveNow
          .filter(s => s.step === 0)
          .map(s => (
            <LiveStep key="planner" stream={s} root={task.folder} tools title="Planning" />
          ))}

      {/* the steps - who did what, on which model, and any switches */}
      {showSteps && (
        <ChainOfThought open={stepsOpen} onOpenChange={setStepsOpen}>
          <ChainOfThoughtHeader>
            {team
              ? `${task.subtasks.length} agent${task.subtasks.length === 1 ? '' : 's'}${
                  (task.rounds ?? 0) > 1 ? ` · ${task.rounds} rounds` : ''
                }`
              : `${task.subtasks.length} step${task.subtasks.length === 1 ? '' : 's'}${
                  task.planner && task.planner !== 'pipeline'
                    ? ` · planned by ${label(task.planner)}`
                    : ''
                }`}
          </ChainOfThoughtHeader>
          <ChainOfThoughtContent>
            {task.subtasks.map(st => (
              <SubTaskStep
                key={st.id}
                subtask={st}
                root={task.folder}
                stream={
                  running && st.status === 'running'
                    ? streams?.[streamKey(task.id, st.id)]
                    : undefined
                }
              />
            ))}
            {/* a team's coordinator, between rounds */}
            {liveNow
              .filter(s => s.step === 0)
              .map(s => (
                <ChainOfThoughtStep
                  key="coordinator"
                  icon={EyeIcon}
                  status="active"
                  label={
                    <Shimmer>{`Coordinator - ${label(s.agent)} is reviewing the round`}</Shimmer>
                  }
                >
                  <LiveStep stream={s} tools />
                </ChainOfThoughtStep>
              ))}
          </ChainOfThoughtContent>
        </ChainOfThought>
      )}

      {/* what the agent is saying right now, while its step has no result yet */}
      {running &&
        liveNow
          .filter(s => s.step !== 0 && !task.subtasks.find(st => st.id === s.step)?.output)
          .map(s => (
            <LiveStep
              key={s.step}
              stream={s}
              root={task.folder}
              tools={running && !team && task.subtasks.length <= 1}
              title={
                team || task.subtasks.length > 1
                  ? (task.subtasks.find(st => st.id === s.step)?.title ?? `Step ${s.step}`)
                  : undefined
              }
            />
          ))}

      {/* team: every member's own report; pipeline: earlier steps' reports */}
      {!running &&
        done
          .filter(st => team || st.id !== result?.id)
          .map(st => (
            <Task
              key={st.id}
              open={openReports.has(st.id)}
              onOpenChange={open => toggleReport(st.id, open)}
            >
              <TaskTrigger
                title={team ? `${st.title} · ${label(st.agent)}` : `Step ${st.id} · ${st.title}`}
              />
              <TaskContent>
                <MessageResponse className="min-w-0 overflow-x-auto break-words [&_[data-streamdown=code-block]]:my-3">
                  {st.output}
                </MessageResponse>
              </TaskContent>
            </Task>
          ))}

      {/* this turn's files, from its own snapshot - live while it runs */}
      <TaskChanges promptId={task.promptId} running={running} />

      {/* the rest: tokens and the agent-to-agent channel */}
      {!running && (channel.length > 0 || totalTok > 0) && (
        <Task open={detailsOpen} onOpenChange={setDetailsOpen}>
          <TaskTrigger
            title={`Details${totalTok ? ` · ${fmtTokens(totalTok)} tokens` : ''}${
              channel.length ? ` · ${channel.length} message${channel.length === 1 ? '' : 's'}` : ''
            }`}
          />
          <TaskContent>
            {totalTok > 0 && (
              <p className="mb-2 text-sm text-muted-foreground">
                {fmtTokens(totalTok)} tokens
                {task.subtasks.some(st => stepTokens(st) > 0)
                  ? ` · ${task.subtasks
                      .filter(st => stepTokens(st) > 0)
                      .map(st => `${team ? st.title : st.id}: ${fmtTokens(stepTokens(st))}`)
                      .join(' · ')}`
                  : ''}
              </p>
            )}
            {channel.length > 0 && (
              <div className="divide-y rounded-lg border bg-card">
                {channel.map((m, i) => (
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
            )}
          </TaskContent>
        </Task>
      )}
    </>
  );
}

/** The one-line outcome under the mode chip. */
function statusLine(
  task: AgentTask,
  mode: AgentWorkMode,
  team: boolean,
  doneCount: number,
  failedCount: number,
  seconds: number | null,
  saved: boolean
) {
  const time = seconds
    ? ` · ${seconds >= 90 ? `${Math.round(seconds / 60)}m` : `${seconds}s`}`
    : '';
  if (task.phase === 'cancelled') return `Stopped${time} - finished steps were kept.`;
  if (task.phase === 'error') {
    if (failedCount) {
      return `${failedCount} of ${task.subtasks.length} step${task.subtasks.length === 1 ? '' : 's'} failed${time}.`;
    }
    return task.error ? firstSentence(task.error) : 'The run failed.';
  }
  const who = team
    ? `${task.team?.join(', ')}${(task.rounds ?? 0) > 1 ? ` · ${task.rounds} rounds` : ''}`
    : Array.from(new Set(task.subtasks.map(st => label(st.agent)))).join(', ');
  const verb =
    mode === 'plan'
      ? 'Planned'
      : mode === 'test'
        ? 'Verified'
        : team
          ? 'Done'
          : task.stages?.includes('test')
            ? 'Built and verified'
            : 'Built';
  const steps = team || doneCount <= 1 ? '' : ` · ${doneCount} steps`;
  const tail = saved ? '' : mode === 'plan' ? ' · say "go ahead" to build it' : '';
  return `${verb} by ${who}${steps}${time}${tail}`;
}

/** A team member's report accumulates rounds; the newest is the one to show. */
function lastRoundOf(output: string) {
  const sep = '\n\n---\n\n';
  const i = output.lastIndexOf(sep);
  return i < 0 ? output : output.slice(i + sep.length).replace(/^####\s+Round\s+\d+\s*/, '');
}

/**
 * Files this turn changed, from the snapshot taken when it started. While it
 * runs the list is refreshed from that snapshot, so leaving the chat and coming
 * back shows the same files; once it stops the prompt is sealed and the list
 * is final. Every changed file counts - a shell command's writes too.
 */
function TaskChanges({ promptId, running }: { promptId?: string | null; running: boolean }) {
  const [changes, setChanges] = React.useState<FileChange[] | null>(null);
  const [open, setOpen] = React.useState(false);
  const [openId, setOpenId] = React.useState<string | null>(null);

  React.useEffect(() => {
    if (!promptId) return;
    let live = true;
    const load = () =>
      (running ? syncChanges(promptId) : getChanges(promptId))
        .then(cs => live && setChanges(cs))
        .catch(() => {});
    void load();
    const t = running ? window.setInterval(load, 3000) : undefined;
    return () => {
      live = false;
      window.clearInterval(t);
    };
  }, [promptId, running]);

  // Nothing changed is the common case for Plan and Test - say it in one line.
  if (!changes) return null;
  if (changes.length === 0) {
    return running ? null : <p className="text-sm text-muted-foreground">No files changed.</p>;
  }
  const reverted = changes.filter(c => c.reverted).length;
  const count = `${changes.length} file${changes.length === 1 ? '' : 's'} changed`;
  return (
    <Task open={open} onOpenChange={setOpen}>
      <TaskTrigger
        title={running ? `${count} so far` : `${count}${reverted ? ` · ${reverted} reverted` : ''}`}
      />
      <TaskContent>
        <div className="space-y-3">
          {groupFileChanges(changes).map(group => (
            <div
              key={group.folder ?? 'files'}
              className="overflow-hidden rounded-lg border bg-card"
            >
              {group.label ? (
                <p className="border-b px-3 py-1.5 text-xs text-muted-foreground">{group.label}</p>
              ) : null}
              {group.items.map(c => (
                <div key={c.id} className="border-b last:border-b-0">
                  <button
                    type="button"
                    className={cn(
                      'flex w-full items-center gap-2 px-3 py-2 text-left text-sm hover:bg-muted/80',
                      openId === c.id && 'bg-row-selected'
                    )}
                    title={c.path}
                    onClick={() => setOpenId(id => (id === c.id ? null : c.id))}
                  >
                    <ChangeMark change={c} />
                    <span className="min-w-0 flex-1 truncate font-normal">{c.path}</span>
                    {c.reverted ? (
                      <span className="shrink-0 text-xs text-muted-foreground">reverted</span>
                    ) : null}
                  </button>
                  {openId === c.id ? (
                    <div className="overflow-x-auto border-t bg-diff-canvas">
                      <FileDiff change={c} />
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          ))}
        </div>
        {!openId ? (
          <p className="text-sm text-muted-foreground">
            Select a file to see the lines this turn changed.
          </p>
        ) : null}
      </TaskContent>
    </Task>
  );
}

/** A / M / D, the way the Git tab marks a file. */
function ChangeMark({ change: c }: { change: FileChange }) {
  const [mark, tone] =
    c.before == null
      ? ['A', 'text-emerald-600']
      : c.after == null
        ? ['D', 'text-destructive']
        : ['M', 'text-amber-600'];
  return <span className={cn('w-3 shrink-0 text-center font-mono text-xs', tone)}>{mark}</span>;
}

/** One step: title, who ran it on what, any switch along the way, and - while
 * it runs - the tools it is using. */
function SubTaskStep({
  subtask: st,
  stream,
  root,
}: {
  subtask: AgentSubTask;
  stream?: AgentStream;
  root?: string;
}) {
  const failed = st.status === 'failed';
  const Icon = failed ? XCircleIcon : (KIND_ICONS[st.kind] ?? ListTodoIcon);
  const status =
    st.status === 'done' || failed ? 'complete' : st.status === 'running' ? 'active' : 'pending';
  const recovered = st.status === 'done' && st.attempts.length > 0;
  // A failed attempt while the step still runs is a model switch, not an error.
  const moving = recovered || st.status === 'running';
  const limitSwitches = st.attempts.filter(a => a.limit).length;

  return (
    <ChainOfThoughtStep
      className={cn(failed && 'text-destructive')}
      icon={Icon}
      label={st.status === 'running' ? <Shimmer>{`${st.title} - ${ranOn(st)}`}</Shimmer> : st.title}
      description={
        failed
          ? `Failed - ${firstSentence(st.attempts.at(-1)?.error ?? 'unknown error')}`
          : st.status === 'pending'
            ? st.kind
            : `${ranOn(st)}${
                recovered
                  ? ` · after ${st.attempts.length} ${
                      limitSwitches === st.attempts.length ? 'quota switch' : 'failover'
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
                moving ? 'text-muted-foreground' : a.limit ? 'text-amber-600' : 'text-destructive'
              )}
              title={a.error}
            >
              {/* the reason, not just "error" — tooltips fail when every agent fails */}
              {moving ? 'switched from ' : ''}
              {label(a.agent)}: {a.limit ? 'usage limit' : firstSentence(a.error)}
            </ChainOfThoughtSearchResult>
          ))}
        </ChainOfThoughtSearchResults>
      )}
      {stream && stream.tools.length > 0 && <LiveTools tools={stream.tools} root={root} compact />}
    </ChainOfThoughtStep>
  );
}

/** Icon per tool kind (ACP vocabulary), for the live activity rows. */
const TOOL_ICONS: Record<AgentLiveTool['kind'], typeof BrainIcon> = {
  read: FileTextIcon,
  edit: FilePenIcon,
  delete: Trash2Icon,
  move: FilePenIcon,
  search: FolderSearchIcon,
  execute: TerminalIcon,
  think: ListTodoIcon,
  fetch: GlobeIcon,
  other: CircleDotIcon,
};

/** "Editing src/store.ts" - the one thing to say about what runs right now. */
function currentActivity(streams: AgentStream[], root?: string): string | null {
  for (const s of [...streams].reverse()) {
    const t = runningTool(s.tools);
    if (t) return toolLine(t, root);
  }
  const talking = streams.find(s => s.text.trim());
  return talking ? 'Writing…' : null;
}

/**
 * `text` with `root` and its separator taken off every path in it. Agents
 * name files absolutely; inside one project the folder is noise, and on
 * Windows it is most of the line.
 */
function relativeTo(text: string, root?: string | null) {
  const segs = (root ?? '').split(/[\\/]+/).filter(Boolean);
  if (!text || segs.length === 0) return text;
  const sep = '[\\\\/]+';
  const esc = segs.map(x => x.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  const lead = /^[\\/]/.test(root ?? '') ? sep : '';
  return text.replace(new RegExp(`${lead}${esc.join(sep)}${sep}`, 'gi'), '');
}

/** One tool as one line of text: its title, else its file, else its kind. */
function toolLine(t: AgentLiveTool | null, root?: string | null) {
  if (!t) return null;
  const line = (t.title || t.path || t.kind).split('\n')[0].trim();
  return relativeTo(line, root);
}

/**
 * The agent's tool use, newest last: one line per call - its kind, the file or
 * command, a shimmer while it runs. Long titles are cut to the line; the whole
 * thing is in the tooltip. `compact` keeps the last few; `settled` is a
 * finished turn, where nothing is running any more.
 */
function LiveTools({
  tools,
  root,
  compact = false,
  settled = false,
}: {
  tools: AgentLiveTool[];
  root?: string | null;
  compact?: boolean;
  settled?: boolean;
}) {
  const shown = compact ? tools.slice(-4) : tools;
  const hidden = tools.length - shown.length;
  return (
    <div className="min-w-0 space-y-0.5 text-sm text-muted-foreground">
      {hidden > 0 && (
        <p className="text-muted-foreground/70">
          {hidden} earlier tool call{hidden === 1 ? '' : 's'}
        </p>
      )}
      {shown.map(t => {
        const Icon = TOOL_ICONS[t.kind] ?? CircleDotIcon;
        const text = toolLine(t, root) ?? t.kind;
        const failed = t.status === 'error';
        const full = [t.title, t.path && t.path !== t.title ? t.path : '']
          .filter(Boolean)
          .map(x => relativeTo(x, root))
          .join('\n');
        return (
          <div key={t.id} className="flex min-w-0 items-center gap-1.5" title={full || undefined}>
            <Icon className={cn('size-3 shrink-0', failed && 'text-destructive')} />
            {t.status === 'running' && !settled ? (
              <Shimmer as="span" className="min-w-0 truncate text-sm">
                {text}
              </Shimmer>
            ) : (
              <span className="min-w-0 truncate">{text}</span>
            )}
            {failed && <span className="shrink-0 text-xs text-destructive">failed</span>}
          </div>
        );
      })}
    </div>
  );
}

/**
 * A step in flight: what the agent has said so far, rendered as it streams,
 * with the files it has touched and its to-do list when it keeps one. Replaced
 * by the step's report the moment the result lands.
 */
function LiveStep({
  stream,
  title,
  root,
  tools = false,
}: {
  stream: AgentStream;
  /** Named when the turn has several steps, so the words are placed. */
  title?: string;
  /** The project folder, taken off the file paths shown. */
  root?: string;
  /** Show the tool rows here too (for a block with no step row of its own). */
  tools?: boolean;
}) {
  const text = stream.text.trim();
  const todos = stream.todos;
  if (!text && stream.files.length === 0 && todos.length === 0 && !(tools && stream.tools.length)) {
    return null;
  }
  return (
    <div className="min-w-0 space-y-2 rounded-lg border border-dashed bg-card/50 px-3 py-2">
      {title && (
        <p className="text-sm text-muted-foreground">
          {title} · {label(stream.agent)}
        </p>
      )}
      {todos.length > 0 && (
        <ul className="space-y-0.5 text-sm">
          {todos.map((t, i) => (
            <li
              key={i}
              className={cn(
                'flex items-start gap-1.5',
                t.status === 'done'
                  ? 'text-muted-foreground line-through'
                  : t.status === 'running'
                    ? 'text-foreground'
                    : 'text-muted-foreground'
              )}
            >
              {t.status === 'done' ? (
                <CheckIcon className="mt-0.5 size-3 shrink-0" />
              ) : (
                <CircleDotIcon
                  className={cn('mt-0.5 size-3 shrink-0', t.status === 'running' && 'text-primary')}
                />
              )}
              <span>{t.text}</span>
            </li>
          ))}
        </ul>
      )}
      {text ? (
        <MessageResponse className="min-w-0 overflow-x-auto break-words text-sm [&_[data-streamdown=code-block]]:my-2">
          {text}
        </MessageResponse>
      ) : (
        <Shimmer className="text-sm">Working…</Shimmer>
      )}
      {tools && stream.tools.length > 0 && <LiveTools tools={stream.tools} root={root} compact />}
      {stream.files.length > 0 && (
        <div className="flex min-w-0 flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
          <FilePenIcon className="size-3.5 shrink-0" />
          {stream.files.map(f => (
            <span
              key={f}
              className="max-w-full truncate rounded-sm border bg-background px-1.5 py-0.5"
              title={f}
            >
              {relativeTo(f, root)}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

/** Messages waiting for the running task to end, each with a way out. */
function QueuedMessages({ queue, onRemove }: { queue: string[]; onRemove: (i: number) => void }) {
  if (queue.length === 0) return null;
  return (
    <>
      {queue.map((text, i) => (
        <Message from="user" key={`${i}:${text}`} className="opacity-70">
          <MessageContent>
            <div className="min-w-0">
              <p className="whitespace-pre-wrap break-words">{text}</p>
              <p className="mt-1 flex items-center gap-2 text-xs text-muted-foreground">
                <TimerIcon className="size-3" />
                Queued · sent when the running task finishes
                <button
                  type="button"
                  className="ml-auto inline-flex items-center gap-1 hover:text-foreground"
                  onClick={() => onRemove(i)}
                  title="Remove from the queue"
                >
                  <XIcon className="size-3" />
                  Remove
                </button>
              </p>
            </div>
          </MessageContent>
        </Message>
      ))}
    </>
  );
}

function userText(message: AgentSessionMessage) {
  return message.parts
    .filter((p): p is { type: 'text'; text: string } => p.type === 'text')
    .map(p => p.text)
    .join('\n');
}

function sessionTurns(messages: AgentSessionMessage[]) {
  const turns: { user: AgentSessionMessage; assistant: AgentSessionMessage | null }[] = [];
  let pending: AgentSessionMessage | null = null;
  for (const m of messages) {
    if (m.role === 'user') {
      if (pending) turns.push({ user: pending, assistant: null });
      pending = m;
    } else if (m.role === 'assistant' && pending) {
      turns.push({ user: pending, assistant: m });
      pending = null;
    }
  }
  if (pending) turns.push({ user: pending, assistant: null });
  return turns;
}

function turnTaskId(sessionId: string, messageId: string) {
  let h = 0;
  const s = `${sessionId}:${messageId}`;
  for (let i = 0; i < s.length; i++) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0;
  return Math.abs(h) || 1;
}

function turnPromptId(
  session: AgentSession,
  turn: { assistant: AgentSessionMessage | null },
  last: boolean
) {
  const part = turn.assistant?.parts.find(
    (p): p is { type: 'prompt'; id: string } => p.type === 'prompt' && !!p.id
  );
  if (part?.id) return part.id;
  return last ? (session.promptId ?? null) : null;
}

/** The tools a turn's saved parts recorded, as the live rows show them. */
function turnTools(message: AgentSessionMessage | null): AgentLiveTool[] {
  if (!message) return [];
  return message.parts.flatMap(p =>
    p.type === 'tool'
      ? [
          {
            id: p.id,
            kind: p.kind,
            title: p.title,
            path: p.path,
            status: p.status === 'error' ? ('error' as const) : ('done' as const),
            at: 0,
          },
        ]
      : []
  );
}

function toAgentTask(
  session: AgentSession,
  turn: { user: AgentSessionMessage; assistant: AgentSessionMessage | null },
  running: boolean,
  last: boolean
): AgentTask {
  const goal = userText(turn.user);
  const output = turn.assistant ? userText(turn.assistant) : '';
  const errPart = turn.assistant?.parts.find(
    (p): p is { type: 'error'; text: string } => p.type === 'error'
  );
  const error =
    errPart?.text && errPart.text !== 'Stopped.'
      ? errPart.text
      : session.status === 'error' && running === false
        ? session.error
        : null;
  const cancelled = !running && (session.status === 'cancelled' || errPart?.text === 'Stopped.');
  const mode: AgentWorkMode = session.mode === 'plan' ? 'plan' : 'build';
  const phase: AgentTask['phase'] = running
    ? 'running'
    : cancelled
      ? 'cancelled'
      : error
        ? 'error'
        : 'done';
  const title = goal.trim().split(/\s+/).slice(0, 8).join(' ') || 'Reply';
  return {
    id: turnTaskId(session.id, turn.assistant?.id ?? turn.user.id),
    projectId: session.projectId,
    folder: session.folder,
    goal,
    mode,
    stages: [mode],
    plan: null,
    promptId: turnPromptId(session, turn, last),
    tools: turnTools(turn.assistant),
    phase,
    planner: session.cli,
    startedAt: turn.user.createdAt,
    finishedAt: running ? null : (turn.assistant?.createdAt ?? session.updatedAt),
    subtasks: [
      {
        id: 1,
        title,
        kind: mode === 'plan' ? 'plan' : 'code',
        instruction: goal,
        agent: session.cli,
        status: running ? 'running' : error ? 'failed' : cancelled ? 'failed' : 'done',
        // Keep empty while live so PipelineTurn streams through LiveStep.
        output: running ? '' : output,
        attempts:
          error && !cancelled
            ? [
                {
                  agent: session.cli,
                  error,
                  limit: false,
                  at: turn.assistant?.createdAt ?? session.updatedAt,
                },
              ]
            : [],
      },
    ],
    messages: [],
    contextUri: '',
    error,
  };
}

function liveAsStream(taskId: number, live: AgentStream): AgentStream {
  return { ...live, taskId, step: 1 };
}

function SessionTurn({
  session,
  turn,
  last,
  running,
  saved,
  starting,
  live,
  onResubmit,
}: {
  session: AgentSession;
  turn: { user: AgentSessionMessage; assistant: AgentSessionMessage | null };
  last: boolean;
  running: boolean;
  saved: boolean;
  starting: boolean;
  live: AgentStream | null;
  onResubmit: (text: string) => void;
}) {
  const text = userText(turn.user);
  const task = toAgentTask(session, turn, running, last);
  const streams: Streams | undefined =
    running && live ? { [streamKey(task.id, 1)]: liveAsStream(task.id, live) } : undefined;
  return (
    <>
      <Message from="user">
        <MessageContent>{text}</MessageContent>
        <MessageActions className="-mt-1.5 ml-auto gap-0 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
          <MessageAction
            tooltip="Copy prompt"
            onClick={() =>
              navigator.clipboard
                .writeText(text)
                .then(() => toast('Copied to clipboard'))
                .catch(() => {})
            }
          >
            <CopyIcon className="size-3.5" />
          </MessageAction>
          <MessageAction tooltip="Resubmit" disabled={starting} onClick={() => onResubmit(text)}>
            <RotateCcwIcon className="size-3.5" />
          </MessageAction>
        </MessageActions>
      </Message>
      <Message from="assistant">
        <div className="w-full min-w-0 space-y-3">
          {turn.assistant || running ? (
            <PipelineTurn task={task} saved={saved} streams={streams} />
          ) : (
            <Shimmer className="text-sm">Starting…</Shimmer>
          )}
        </div>
      </Message>
    </>
  );
}

const DEFAULT_MODEL = '__default';

/** When Claude's handshake lists no models, these aliases still work. */
const CLAUDE_MODELS = [
  { id: 'sonnet', label: 'Sonnet' },
  { id: 'opus', label: 'Opus' },
  { id: 'haiku', label: 'Haiku' },
  { id: 'fable', label: 'Fable' },
];

function isCliDefaultModel(id?: string | null, name?: string | null) {
  const a = (id ?? '').trim().toLowerCase();
  const b = (name ?? '').trim().toLowerCase();
  return (
    !a ||
    a === 'default' ||
    a === 'auto' ||
    b === 'default' ||
    b === 'default model' ||
    b === 'auto' ||
    b.startsWith('auto (')
  );
}

function bindingFor(
  roster: ReturnType<typeof useAgentStatus>,
  id: string
): Partial<AgentBinding> | null {
  return (
    roster?.bindings.find(b => b.agentId === id) ??
    roster?.agents.find(a => a.id === id)?.binding ??
    null
  );
}

function modelCatalog(cliId: string, binding: Partial<AgentBinding> | null) {
  const seen = new Set<string>();
  const out: { id: string; label: string }[] = [];
  for (const m of binding?.models ?? []) {
    if (!m.id || isCliDefaultModel(m.id, m.label) || seen.has(m.id)) continue;
    seen.add(m.id);
    out.push({ id: m.id, label: m.label || m.id });
  }
  if (out.length) return out;
  return cliId === 'claude' ? CLAUDE_MODELS : [];
}

function ModeCliChips({
  mode,
  cli,
  available,
  disabled,
  onMode,
  onCli,
}: {
  mode: AgentSessionMode;
  cli: string;
  available: string[];
  disabled: boolean;
  onMode: (mode: AgentSessionMode) => void;
  onCli: (cli: string) => void;
}) {
  const roster = useAgentStatus();
  const current = cli || available[0] || '';
  const binding = bindingFor(roster, current);
  const catalog = modelCatalog(current, binding);
  const pinned = binding?.model?.trim() ?? '';
  const modelValue = isCliDefaultModel(pinned, pinned) ? DEFAULT_MODEL : pinned;
  const modelLabel =
    modelValue === DEFAULT_MODEL
      ? 'Default'
      : (catalog.find(m => m.id === pinned)?.label ?? pinned);

  return (
    <div className="flex min-w-0 items-center gap-1">
      <button
        type="button"
        disabled={disabled}
        className={cn(
          'flex h-6 shrink-0 items-center gap-1 rounded-sm border px-2 text-xs transition-colors hover:text-foreground disabled:opacity-50',
          mode === 'plan'
            ? 'border-primary/30 bg-primary/5 text-primary hover:bg-primary/10'
            : 'text-muted-foreground'
        )}
        title={
          mode === 'plan'
            ? 'Plan mode: the agent answers without editing files. Click for Build.'
            : 'Build mode: the agent may edit files. Click for Plan.'
        }
        onClick={() => onMode(mode === 'plan' ? 'build' : 'plan')}
      >
        {mode === 'plan' ? <MapIcon className="size-3" /> : <HammerIcon className="size-3" />}
        {mode === 'plan' ? 'Plan' : 'Build'}
      </button>
      {available.length > 0 && (
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={disabled}
                className="h-6 gap-1 px-2 text-xs font-normal text-muted-foreground"
                title="Which connected CLI runs this chat"
              />
            }
          >
            {label(current)}
            <ChevronDownIcon className="size-3 opacity-60" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="w-44">
            {available.map(id => (
              <DropdownMenuItem key={id} onClick={() => onCli(id)}>
                {label(id)}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      {current && (
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={disabled}
                className="h-6 max-w-[9rem] gap-1 px-2 text-xs font-normal text-muted-foreground"
                title={`Which ${label(current)} model this chat uses`}
              />
            }
          >
            <span className="min-w-0 truncate">{modelLabel}</span>
            <ChevronDownIcon className="size-3 shrink-0 opacity-60" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="w-max min-w-44 max-w-72">
            <DropdownMenuRadioGroup
              value={modelValue}
              onValueChange={v => {
                void setAgentModel(current, v === DEFAULT_MODEL ? '' : v).catch(e =>
                  toast.error(String(e))
                );
              }}
            >
              <DropdownMenuRadioItem value={DEFAULT_MODEL}>Default</DropdownMenuRadioItem>
              {catalog.map(m => (
                <DropdownMenuRadioItem key={m.id} value={m.id}>
                  {m.label}
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </div>
  );
}

/** "in 2h 15m" - how long until an epoch-ms timestamp. */
function untilText(at: number) {
  const mins = Math.max(1, Math.round((at - Date.now()) / 60_000));
  if (mins >= 24 * 60) return `in ${Math.round(mins / (24 * 60))}d`;
  if (mins >= 60) return `in ${Math.floor(mins / 60)}h ${mins % 60}m`;
  return `in ${mins}m`;
}

/**
 * What would fail before the run starts, shown above the composer: an agent
 * whose sign-in is gone, or one over its quota. Same facts as the usage panel,
 * surfaced where the user is about to press Send. Fixing it and pressing
 * Refresh clears the note.
 */
function PreflightNotes({
  usage,
  available,
  onRefresh,
}: {
  usage: AgentUsage[];
  available: string[];
  onRefresh: () => void;
}) {
  const now = Date.now();
  const notes = usage
    .filter(u => available.includes(u.id))
    .flatMap(u => {
      if (u.problem) return [{ id: u.id, text: `${u.label}: ${u.problem}` }];
      if (u.exhaustedUntil != null && u.exhaustedUntil > now) {
        return [
          {
            id: u.id,
            text: `${u.label}: quota is over until ${untilText(u.exhaustedUntil)} - steps go to the other agents.`,
          },
        ];
      }
      return [];
    });
  if (notes.length === 0) return null;
  const allDown = notes.length >= available.length;
  return (
    <div
      role="status"
      className={cn(
        'mb-2 flex items-start gap-2 rounded-md border px-3 py-2 text-sm',
        allDown
          ? 'border-destructive/40 bg-destructive/5 text-destructive'
          : 'border-amber-500/40 bg-amber-500/5 text-amber-700 dark:text-amber-400'
      )}
    >
      <TriangleAlertIcon className="mt-0.5 size-4 shrink-0" />
      <div className="min-w-0 flex-1 space-y-0.5">
        {notes.map(n => (
          <p key={n.id} className="break-words">
            {n.text}
          </p>
        ))}
        {!allDown && (
          <p className="text-xs opacity-80">The run continues on the agents that work.</p>
        )}
      </div>
      <Button
        type="button"
        variant="ghost"
        size="sm"
        className="h-6 shrink-0 px-2 text-xs"
        onClick={onRefresh}
      >
        Refresh
      </Button>
    </div>
  );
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
/**
 * Transport noise (a proxy's HTML page, a dropped socket, a 5xx) in words a
 * user can read. The raw text stays in the row's tooltip for debugging.
 */
function plainError(err: string): string | null {
  const e = err.toLowerCase();
  if (e.includes('<!doctype') || e.includes('<html') || e.includes('non-json body'))
    return 'The model service turned the request away.';
  if (e.includes("couldn't reach") || e.includes('timed out') || e.includes('connection'))
    return "Couldn't reach the model.";
  if (/http 5\d\d/.test(e)) return 'The model service had a hiccup.';
  return null;
}

function firstSentence(err: string) {
  const plain = plainError(err);
  if (plain) return plain;
  const one = err.trim().split(/(?<=[.!?])\s/)[0] ?? err;
  return one.length > 120 ? `${one.slice(0, 117)}…` : one;
}

/** Compact per-agent usage: name, plan, window bars, one status chip. */
function UsageCard({ usage: u }: { usage: AgentUsage }) {
  const now = Date.now();
  const exhausted = u.exhaustedUntil != null && u.exhaustedUntil > now;
  const cooling = !exhausted && u.cooldownUntil != null && u.cooldownUntil > now;
  const measured = hasMeasured(u.measured) ? u.measured : null;
  const status = exhausted
    ? `Quota over · ${untilText(u.exhaustedUntil!)}`
    : cooling
      ? `Cooling · ${untilText(u.cooldownUntil!)}`
      : !u.installed
        ? 'Not installed'
        : u.problem
          ? u.problem
          : u.windows.length === 0 && !measured
            ? 'No live usage'
            : null;

  return (
    <div
      className={cn(
        'flex h-full w-full flex-col gap-3 rounded-xl border bg-card p-4',
        !u.installed && 'opacity-50',
        (exhausted || !!u.problem) && 'border-destructive/40',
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
        ) : measured ? (
          <div className="space-y-1.5 text-sm font-normal text-muted-foreground">
            {measuredLines(measured).map(line => (
              <p key={line}>{line}</p>
            ))}
            <p className="text-xs">{measuredSource(measured)}</p>
          </div>
        ) : (
          <p
            className={cn(
              'text-sm font-normal text-muted-foreground',
              u.problem && 'text-destructive'
            )}
          >
            {status ?? '-'}
          </p>
        )}
      </div>

      {(u.windows.length > 0 || measured) && status && (
        <p
          className={cn(
            'shrink-0 text-sm font-normal text-muted-foreground',
            u.problem && 'text-destructive'
          )}
        >
          {status}
        </p>
      )}
    </div>
  );
}
