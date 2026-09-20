// Agent Mode sidebar: saved viking context as a chat list.

import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import { ChevronDownIcon, PencilIcon, PlusIcon, Trash2Icon } from 'lucide-react';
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
  /** Pane switches (Git, Notes) listed under New chat. */
  actions?: React.ReactNode;
  /** Rendered between the pane switches and the chat history. */
  beforeList?: React.ReactNode;
  /** IDE capture sessions — their own section, not mixed into Recent chats. */
  captures?: CaptureRow[];
  captureSelectedId?: string | null;
  onSelectCapture?: (id: string) => void;
  onDeleteCapture?: (row: CaptureRow) => void;
};

/** A capture session shown in the chat list. Not a saved run - nothing to delete. */
export type CaptureRow = { id: string; at: number; label: string; count: number };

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
  captures = [],
  captureSelectedId = null,
  onSelectCapture,
  onDeleteCapture,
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
  const [capturesOpen, setCapturesOpen] = React.useState(true);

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

  const liveLabel = (session: AgentSession) =>
    session.status === 'cancelled' ? 'Stopped' : session.mode === 'plan' ? 'Planning…' : 'Running…';

  const viewingCapture = !!captureSelectedId;

  return (
    <div className="flex min-h-0 flex-1 flex-col bg-sidebar px-2 pt-2 text-sidebar-foreground">
      <div className="flex shrink-0 flex-col gap-1">
        <button
          type="button"
          title="Start a fresh conversation"
          className={cn(sidebarItemClass, 'bg-sidebar-accent/80 hover:bg-sidebar-accent')}
          onClick={startNewChat}
        >
          <PlusIcon className="size-4 shrink-0 opacity-80" />
          New chat
        </button>
        {actions}
      </div>

      {beforeList}

      {captures.length > 0 && (
        <div className="shrink-0 pt-1">
          <div className="flex h-7 items-center gap-1 px-2">
            <SectionToggle open={capturesOpen} onToggle={() => setCapturesOpen(v => !v)}>
              From IDEs
            </SectionToggle>
          </div>
          {capturesOpen && (
            <div className="max-h-40 overflow-y-auto">
              <div className="flex flex-col gap-1">
                {captures.map(c => (
                  <ChatRow
                    key={`capture-${c.id}`}
                    title={c.label}
                    at={c.at}
                    active={captureSelectedId === c.id}
                    subtitle={`${c.count} prompt${c.count === 1 ? '' : 's'}`}
                    onClick={() => onSelectCapture?.(c.id)}
                    onDelete={() => onDeleteCapture?.(c)}
                    deleteTitle="Delete this capture session"
                  />
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      <div className="mt-1 flex h-7 shrink-0 items-center gap-1 px-2">
        <SectionToggle open={chatsOpen} onToggle={() => setChatsOpen(v => !v)}>
          Recent chats
        </SectionToggle>
        {items.length > 0 && (
          <button
            type="button"
            disabled={busy}
            className="ml-auto shrink-0 px-1 text-sm text-muted-foreground hover:text-destructive disabled:opacity-50"
            onClick={() => setClearAllOpen(true)}
          >
            clear
          </button>
        )}
        <button
          type="button"
          title="Start a fresh conversation"
          className={
            'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground' +
            (items.length > 0 ? '' : ' ml-auto')
          }
          onClick={startNewChat}
        >
          <PlusIcon className="size-3.5" />
        </button>
      </div>

      {chatsOpen && (
        <div className="min-h-20 flex-1 overflow-y-auto pb-2">
          <div className="flex flex-col gap-1">
            {live && !liveIsSaved && (
              <ChatRow
                title={live.title || 'New chat'}
                at={live.updatedAt || Date.now()}
                goal={live.title}
                active={selectedId === null && !viewingCapture}
                subtitle={liveLabel(live)}
                onClick={() => onSelect(null)}
                onDelete={() =>
                  setDeleteTarget({
                    id: live.id,
                    at: live.updatedAt,
                    goal: live.title,
                    title: live.title,
                  })
                }
                deleteDisabled={busy || live.status === 'running'}
                deleteTitle={
                  live.status === 'running' ? 'This chat is running' : 'Delete this saved chat'
                }
              />
            )}
            {loading && items.length === 0 && !live ? (
              <p className="py-1.5 pr-2 pl-5 text-xs text-muted-foreground">Loading saved chats…</p>
            ) : items.length === 0 && !live ? (
              <p className="py-1.5 pr-2 pl-5 text-xs text-muted-foreground">No saved chats yet</p>
            ) : (
              items.map(item => {
                // The live run is this chat's next turn: its row is the way back
                // to it, not to the transcript it had before this turn started.
                const isLive = item.id === liveId;
                const active =
                  !viewingCapture && (isLive ? selectedId === null : selectedId === item.id);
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
                    onDelete={() => setDeleteTarget(item)}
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
