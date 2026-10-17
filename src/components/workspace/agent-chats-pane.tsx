// Agent Mode sidebar: saved viking context as a chat list.

import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  PencilIcon,
  PlusIcon,
  Trash2Icon,
  WaypointsIcon,
} from 'lucide-react';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { toast } from 'sonner';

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
import {
  sidebarItemClass,
  sidebarNestedItemClass,
  sidebarSectionLabelClass,
} from '@/components/workspace/shared';
import { TeamAgentsPane } from '@/components/workspace/team-agents-pane';

import { draftMentions } from '@/lib/agent-mentions';
import { cn } from '@/lib/utils';
import {
  agentModeStatus,
  clearAgentContext,
  deleteAgentContextTask,
  newAgentChat,
  renameAgentContextTask,
  AGENT_SESSION_EVENT,
  type AgentContextItem,
  type AgentSession,
} from '@/store';

type Props = {
  projectId: string;
  /** null = live / new chat (not a saved transcript). */
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  /** Bump when a run finishes so the list picks up the new transcript. */
  refreshKey?: number;
  /** After a successful New chat, so the live pane can drop the last run. */
  onLiveCleared?: () => void;
  /** After a saved chat is removed, so the open pane can drop that transcript. */
  onDeleted?: (id: string) => void;
  /** Pane switches (Captures, Git, Notes) listed above Agent CLIs. */
  actions?: React.ReactNode;
  /** Rendered above the chat history. Used in the Agent CLIs window. */
  beforeList?: React.ReactNode;
  /** Captures is selected in the sidebar — don't highlight the live chat. */
  captureSelected?: boolean;
  /**
   * Sidebar keeps the section switch only. Agents and recent chats render in
   * the Agent CLIs window, where the conversation is.
   */
  showHistory?: boolean;
  /** History column inside the Agent CLIs window: no section switch of its own. */
  embedded?: boolean;
  /** Opens the Agent CLIs window without starting a chat. */
  onOpen?: () => void;
  /** The Agent CLIs window is the one on screen. */
  entrySelected?: boolean;
  /** The rail draws "Recent chats". This pane is only the list. */
  headerless?: boolean;
  /** The rail's + and clear call these. */
  bindActions?: React.MutableRefObject<{ start: () => void; clear: () => void } | null>;
  onMeta?: (meta: { count: number; canCreate: boolean; canDelete: boolean }) => void;
};

function chatWhen(at: number) {
  const d = new Date(at);
  if (d.toDateString() === new Date().toDateString()) {
    return d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  }
  return d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

function SectionToggle({
  open,
  onToggle,
  children,
}: {
  open: boolean;
  onToggle: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      aria-expanded={open}
      className={sidebarSectionLabelClass}
      onClick={onToggle}
    >
      <ChevronDownIcon
        className={'size-3.5 shrink-0 transition-transform' + (open ? '' : ' -rotate-90')}
      />
      {children}
    </button>
  );
}

function chatTitle(goal: string) {
  const stripped = goal
    .replace(/@[A-Za-z0-9][A-Za-z0-9._-]*/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (!stripped) return 'Untitled';
  const words = stripped.split(' ');
  if (words.length <= 5) return stripped;
  return words.slice(0, 5).join(' ');
}

function ChatRow({
  title,
  at,
  goal,
  team,
  active,
  subtitle,
  onClick,
  onDelete,
  deleteDisabled,
  deleteTitle,
  onRename,
  renameDisabled,
}: {
  title: string;
  at: number;
  goal?: string;
  team?: string[];
  active: boolean;
  subtitle?: string;
  onClick: () => void;
  onDelete?: () => void;
  deleteDisabled?: boolean;
  deleteTitle?: string;
  /** Save a new name; an empty one reverts to the goal-based title. */
  onRename?: (title: string) => void;
  renameDisabled?: boolean;
}) {
  const mentions = team?.length ? team : draftMentions(goal ?? '', []);
  const extra = subtitle;
  const [editing, setEditing] = React.useState(false);
  const [draft, setDraft] = React.useState(title);
  const canRename = !!onRename && !renameDisabled;
  const hasActions = !!onDelete || !!onRename;

  const startRename = () => {
    if (!canRename) return;
    setDraft(title);
    setEditing(true);
  };
  const commitRename = () => {
    if (!editing) return;
    setEditing(false);
    const next = draft.trim();
    if (next !== title) onRename?.(next);
  };

  if (editing) {
    return (
      <div className={cn(sidebarNestedItemClass, 'border-border')}>
        <input
          autoFocus
          aria-label="Chat name"
          value={draft}
          maxLength={120}
          placeholder="Name this chat (empty resets)"
          className="min-w-0 flex-1 bg-transparent outline-none placeholder:text-muted-foreground"
          onFocus={e => e.currentTarget.select()}
          onChange={e => setDraft(e.target.value)}
          onBlur={commitRename}
          onKeyDown={e => {
            if (e.key === 'Enter') {
              e.preventDefault();
              commitRename();
            } else if (e.key === 'Escape') {
              e.preventDefault();
              setEditing(false);
            }
          }}
        />
      </div>
    );
  }

  return (
    <div
      className={cn(
        sidebarNestedItemClass,
        'group relative',
        active && 'border-border hover:bg-sidebar-accent/40'
      )}
    >
      <button
        type="button"
        className="min-w-0 flex-1 text-left outline-none"
        onClick={onClick}
        onDoubleClick={startRename}
        onKeyDown={e => {
          if (e.key === 'F2') {
            e.preventDefault();
            startRename();
          }
        }}
      >
        <div className="flex items-center gap-2">
          <p className="min-w-0 flex-1 truncate font-normal">{title}</p>
          <span
            className={cn(
              'shrink-0 text-xs font-normal text-muted-foreground tabular-nums',
              hasActions && 'group-hover:invisible'
            )}
          >
            {chatWhen(at)}
          </span>
        </div>
        {(mentions.length > 0 || extra) && (
          <p className="mt-0.5 truncate text-xs font-normal text-muted-foreground">
            {mentions.length > 0 && (
              <span>
                {mentions.map(n => `@${n}`).join(' ')}
                {extra ? ' ' : ''}
              </span>
            )}
            {extra ? <span>{extra}</span> : null}
          </p>
        )}
      </button>
      {onRename && (
        <button
          type="button"
          title="Rename this chat"
          aria-label="Rename this chat"
          disabled={!canRename}
          className={cn(
            'absolute top-1.5 flex size-6 items-center justify-center rounded-md text-muted-foreground opacity-0 hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100 disabled:pointer-events-none disabled:opacity-0',
            onDelete ? 'right-7.5' : 'right-1.5'
          )}
          onClick={e => {
            e.stopPropagation();
            startRename();
          }}
        >
          <PencilIcon className="size-3.5" />
        </button>
      )}
      {onDelete && (
        <button
          type="button"
          title={deleteTitle}
          disabled={deleteDisabled}
          className="absolute top-1.5 right-1.5 flex size-6 items-center justify-center rounded-md text-muted-foreground opacity-0 hover:text-destructive group-hover:opacity-100 focus-visible:opacity-100 disabled:pointer-events-none group-hover:disabled:opacity-40 focus-visible:disabled:opacity-40"
          onClick={e => {
            e.stopPropagation();
            onDelete();
          }}
        >
          <Trash2Icon className="size-3.5" />
        </button>
      )}
    </div>
  );
}

export function AgentChatsPane({
  projectId,
  selectedId,
  onSelect,
  refreshKey = 0,
  actions,
  beforeList,
  captureSelected = false,
  showHistory = true,
  embedded = false,
  onOpen,
  entrySelected = false,
  headerless = false,
  bindActions,
  onMeta,
  onLiveCleared,
  onDeleted,
}: Props) {
  const [items, setItems] = React.useState<AgentContextItem[]>([]);
  /** In-flight session, shown as a live row until it is in the saved list. */
  const [live, setLive] = React.useState<AgentSession | null>(null);
  const [loading, setLoading] = React.useState(true);
  const [clearAllOpen, setClearAllOpen] = React.useState(false);
  const [deleteTarget, setDeleteTarget] = React.useState<AgentContextItem | null>(null);
  const [busy, setBusy] = React.useState(false);
  const [chatsOpen, setChatsOpen] = React.useState(true);
  const rules = useTeamRules();
  const canCreate = rules.can('createChats');
  const canDelete = rules.can('deleteChats');

  React.useEffect(() => {
    onMeta?.({ count: items.length, canCreate, canDelete });
  }, [items.length, canCreate, canDelete, onMeta]);

  const load = React.useCallback(() => {
    setLoading(true);
    return agentModeStatus(projectId, false)
      .then(s => {
        setItems(s.contextItems ?? []);
        setLive(
          s.session && s.session.projectId === projectId && s.session.status === 'running'
            ? s.session
            : null
        );
      })
      .catch(e => toast.error(String(e)))
      .finally(() => setLoading(false));
  }, [projectId]);

  React.useEffect(() => {
    void load();
  }, [load, refreshKey]);

  // Same pipeline stream as the conversation — live row appears as the run starts.
  React.useEffect(() => {
    let alive = true;
    const un = listen<AgentSession>(AGENT_SESSION_EVENT, e => {
      if (!alive || e.payload.projectId !== projectId) return;
      const saved = e.payload.status !== 'running';
      setLive(saved ? null : e.payload);
      if (saved) void load();
    });
    return () => {
      alive = false;
      void un.then(f => f());
    };
  }, [projectId, load]);

  const clearAll = async () => {
    setBusy(true);
    try {
      const r = await clearAgentContext(projectId);
      toast(`Cleared ${r.cleared} context file(s)`);
      setClearAllOpen(false);
      onSelect(null);
      onLiveCleared?.();
      await load();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const deleteOne = async (item: AgentContextItem) => {
    setBusy(true);
    try {
      await deleteAgentContextTask(projectId, item.id);
      toast('Removed saved chat');
      setDeleteTarget(null);
      if (selectedId === item.id) onSelect(null);
      onDeleted?.(item.id);
      await load();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const renameOne = async (item: AgentContextItem, title: string) => {
    const previous = item.title ?? null;
    const setTitle = (t: string | null) =>
      setItems(list => list.map(i => (i.id === item.id ? { ...i, title: t } : i)));
    setTitle(title || null);
    try {
      const r = await renameAgentContextTask(projectId, item.id, title);
      setTitle(r.title);
    } catch (e) {
      setTitle(previous);
      toast.error(String(e));
    }
  };

  // A follow-up keeps its thread's id, so the running chat may already have a
  // saved row. Listing both shows one chat twice.
  const liveId = live ? String(live.id) : null;
  const liveIsSaved = liveId !== null && items.some(i => i.id === liveId);

  const startNewChat = () => {
    void (async () => {
      try {
        await newAgentChat();
        onSelect(null);
        onLiveCleared?.();
      } catch (e) {
        toast.error(String(e));
      }
    })();
  };

  React.useEffect(() => {
    if (!bindActions) return;
    bindActions.current = {
      start: startNewChat,
      clear: () => {
        if (canDelete && items.length > 0) setClearAllOpen(true);
      },
    };
    return () => {
      bindActions.current = null;
    };
  });

  const liveLabel = (session: AgentSession) =>
    session.status === 'cancelled' ? 'Stopped' : session.mode === 'plan' ? 'Planning…' : 'Running…';

  return (
    <div
      className={cn(
        'flex min-h-0 flex-1 flex-col text-sidebar-foreground',
        embedded ? 'px-2' : 'bg-sidebar px-2 pt-2'
      )}
    >
      {!embedded && (
        <div className="flex shrink-0 flex-col gap-1">
          {actions}
          <button
            type="button"
            aria-pressed={entrySelected}
            title="Connected CLI agents, your agents, and recent chats"
            className={cn(
              sidebarItemClass,
              entrySelected && 'bg-sidebar-accent hover:bg-sidebar-accent'
            )}
            onClick={onOpen ?? startNewChat}
          >
            <WaypointsIcon className="size-4 shrink-0 opacity-80" />
            <span className="min-w-0 flex-1 truncate">Agent CLIs</span>
          </button>
        </div>
      )}

      {showHistory && beforeList}

      {showHistory && (
        <>
          {!headerless && (
            <div className="mt-1 flex h-7 shrink-0 items-center gap-1 px-2">
              <SectionToggle open={chatsOpen} onToggle={() => setChatsOpen(v => !v)}>
                Recent chats
              </SectionToggle>
              {items.length > 0 && canDelete && (
                <button
                  type="button"
                  disabled={busy}
                  className={
                    'shrink-0 px-1 text-sm text-muted-foreground hover:text-destructive disabled:opacity-50' +
                    (embedded ? ' ml-auto' : '')
                  }
                  onClick={() => setClearAllOpen(true)}
                >
                  clear
                </button>
              )}
              {!embedded && (
                <button
                  type="button"
                  title={canCreate ? 'Start a fresh conversation' : LOCKED_BY_TEAM}
                  disabled={!canCreate}
                  className={
                    'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground disabled:pointer-events-none disabled:opacity-50' +
                    (items.length > 0 && canDelete ? '' : ' ml-auto')
                  }
                  onClick={startNewChat}
                >
                  <PlusIcon className="size-3.5" />
                </button>
              )}
            </div>
          )}

          {(headerless || chatsOpen) && (
            <div className="min-h-20 flex-1 overflow-y-auto pb-2">
              <div className="flex flex-col gap-1">
                {live && !liveIsSaved && (
                  <ChatRow
                    title={live.title || 'Untitled'}
                    at={live.updatedAt || Date.now()}
                    goal={live.title}
                    active={selectedId === null && !captureSelected}
                    subtitle={liveLabel(live)}
                    onClick={() => onSelect(null)}
                    onDelete={
                      canDelete
                        ? () =>
                            setDeleteTarget({
                              id: live.id,
                              at: live.updatedAt,
                              goal: live.title,
                              title: live.title,
                            })
                        : undefined
                    }
                    deleteDisabled={busy || live.status === 'running'}
                    deleteTitle={
                      live.status === 'running' ? 'This chat is running' : 'Delete this saved chat'
                    }
                  />
                )}
                {loading && items.length === 0 && !live ? (
                  <p className="py-1.5 pr-2 pl-5 text-xs text-muted-foreground">
                    Loading saved chats…
                  </p>
                ) : items.length === 0 && !live ? (
                  <p className="py-1.5 pr-2 pl-5 text-xs text-muted-foreground">
                    No saved chats yet
                  </p>
                ) : (
                  items.map(item => {
                    // The live run is this chat's next turn: its row is the way back
                    // to it, not to the transcript it had before this turn started.
                    const isLive = item.id === liveId;
                    const active =
                      !captureSelected && (isLive ? selectedId === null : selectedId === item.id);
                    const running = Boolean(isLive && live && live.status === 'running');
                    return (
                      <ChatRow
                        key={item.id}
                        title={item.title || chatTitle(item.goal)}
                        at={item.at}
                        goal={item.goal}
                        active={active}
                        subtitle={
                          running && live
                            ? liveLabel(live)
                            : isLive && live?.status === 'cancelled'
                              ? 'Stopped'
                              : undefined
                        }
                        onClick={() => onSelect(isLive ? null : item.id)}
                        onDelete={canDelete ? () => setDeleteTarget(item) : undefined}
                        deleteDisabled={busy || running}
                        deleteTitle={running ? 'This chat is running' : 'Delete this saved chat'}
                        onRename={title => void renameOne(item, title)}
                        renameDisabled={busy}
                      />
                    );
                  })
                )}
              </div>
            </div>
          )}
        </>
      )}

      <AlertDialog open={clearAllOpen} onOpenChange={open => !busy && setClearAllOpen(open)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Clear all saved chats?</AlertDialogTitle>
            <AlertDialogDescription>
              This removes all {items.length} saved chat{items.length === 1 ? '' : 's'} for this
              project. New runs will start without that memory.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={busy}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              className="h-9 bg-destructive text-white hover:bg-destructive/90"
              disabled={busy}
              onClick={e => {
                e.preventDefault();
                void clearAll();
              }}
            >
              {busy ? 'Clearing…' : 'Clear all'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog
        open={deleteTarget !== null}
        onOpenChange={open => !busy && !open && setDeleteTarget(null)}
      >
        <AlertDialogContent className="data-[size=default]:sm:max-w-md">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete this saved chat?</AlertDialogTitle>
            <AlertDialogDescription>
              This removes it from remembered context. Other chats stay.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={busy}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              className="h-9 bg-destructive text-white hover:bg-destructive/90"
              disabled={!deleteTarget || busy}
              onClick={e => {
                e.preventDefault();
                if (deleteTarget) void deleteOne(deleteTarget);
              }}
            >
              {busy ? 'Deleting…' : 'Delete'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

const RAIL_OPEN_KEY = 'openprompt.agentRailOpen';

function readRailOpen() {
  try {
    return localStorage.getItem(RAIL_OPEN_KEY) !== '0';
  } catch {
    return true;
  }
}

/** Agents and recent chats, both listed in the Agent CLIs sidebar. The sidebar can hide. */
export function AgentCliRail({
  projectId,
  folder,
  selectedId,
  onSelect,
  refreshKey,
  onLiveCleared,
  onDeleted,
}: {
  projectId: string;
  folder: string;
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  refreshKey?: number;
  onLiveCleared?: () => void;
  onDeleted?: (id: string) => void;
}) {
  const [open, setOpen] = React.useState(readRailOpen);
  const [agentsOpen, setAgentsOpen] = React.useState(true);
  const [chatsOpen, setChatsOpen] = React.useState(true);
  const createAgent = React.useRef<(() => void) | null>(null);
  const [agentMeta, setAgentMeta] = React.useState({
    count: 0,
    limit: null as number | null,
    atLimit: false,
    locked: false,
  });
  const onAgentMeta = React.useCallback(
    (meta: { count: number; limit: number | null; atLimit: boolean; locked: boolean }) => {
      setAgentMeta(prev =>
        prev.count === meta.count &&
        prev.limit === meta.limit &&
        prev.atLimit === meta.atLimit &&
        prev.locked === meta.locked
          ? prev
          : meta
      );
    },
    []
  );

  React.useEffect(() => {
    try {
      localStorage.setItem(RAIL_OPEN_KEY, open ? '1' : '0');
    } catch {
      /* ignore */
    }
  }, [open]);

  if (!open) {
    return (
      <div className="flex w-9 shrink-0 flex-col border-r bg-sidebar">
        <button
          type="button"
          title="Show agents and chats"
          aria-label="Show agents and chats"
          className="mx-auto mt-1.5 flex size-7 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground"
          onClick={() => setOpen(true)}
        >
          <ChevronRightIcon className="size-4" />
        </button>
      </div>
    );
  }

  const sectionBtn =
    'flex h-8 w-full items-center gap-1.5 rounded-md px-1.5 text-left text-sm text-foreground hover:bg-sidebar-accent/60';

  return (
    <aside className="flex w-64 min-h-0 shrink-0 flex-col overflow-hidden border-r bg-sidebar">
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden px-1.5 pt-1.5">
        <div className="flex shrink-0 items-center gap-1">
          <button
            type="button"
            aria-expanded={agentsOpen}
            title="Agents"
            className={sectionBtn}
            onClick={() => setAgentsOpen(v => !v)}
          >
            <ChevronDownIcon
              className={
                'size-3.5 shrink-0 self-center transition-transform' +
                (agentsOpen ? '' : ' -rotate-90')
              }
            />
            <span className="whitespace-nowrap">
              Agents
              {agentMeta.limit !== null && (
                <span className="ml-2 text-muted-foreground tabular-nums">
                  {agentMeta.count}/{agentMeta.limit}
                </span>
              )}
            </span>
          </button>
          <button
            type="button"
            disabled={agentMeta.atLimit || agentMeta.locked}
            title="Create an agent for this project"
            aria-label="Create an agent"
            className="flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground disabled:opacity-40"
            onClick={() => createAgent.current?.()}
          >
            <PlusIcon className="size-3.5" />
          </button>
          <button
            type="button"
            title="Hide agents and chats"
            aria-label="Hide agents and chats"
            className="ml-auto flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground"
            onClick={() => setOpen(false)}
          >
            <ChevronLeftIcon className="size-4" />
          </button>
        </div>
        <div className={cn('min-h-0 shrink-0 overflow-hidden', agentsOpen ? 'max-h-40' : 'hidden')}>
          <TeamAgentsPane
            projectId={projectId}
            folder={folder}
            headerless
            bindCreate={createAgent}
            onMeta={onAgentMeta}
          />
        </div>
        <button
          type="button"
          aria-expanded={chatsOpen}
          title="Recent chats"
          className={cn(sectionBtn, 'mt-1 shrink-0')}
          onClick={() => setChatsOpen(v => !v)}
        >
          <ChevronDownIcon
            className={
              'size-3.5 shrink-0 self-center transition-transform' +
              (chatsOpen ? '' : ' -rotate-90')
            }
          />
          Recent chats
        </button>
        <div className={cn('min-h-0 flex-1 flex-col', chatsOpen ? 'flex' : 'hidden')}>
          <AgentChatsPane
            embedded
            headerless
            projectId={projectId}
            selectedId={selectedId}
            onSelect={onSelect}
            refreshKey={refreshKey}
            onLiveCleared={onLiveCleared}
            onDeleted={onDeleted}
          />
        </div>
      </div>
    </aside>
  );
}
