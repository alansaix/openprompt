// Agent Mode sidebar: saved viking context as a chat list.

import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import { PlusIcon, Trash2Icon } from 'lucide-react';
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
import { Button } from '@/components/ui/button';
import { PaneEmpty } from '@/components/workspace/shared';
import { cn } from '@/lib/utils';
import {
  agentModeStatus,
  clearAgentContext,
  deleteAgentContextTask,
  newAgentChat,
  type AgentContextItem,
  type AgentTask,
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
  /** Pane switches (Agent, Git, Notes) - they scroll if the sidebar is narrow. */
  actions?: React.ReactNode;
  /** Rendered between the pane switches and the chat history. */
  beforeList?: React.ReactNode;
  /** IDE capture sessions, listed as ordinary chats alongside saved runs. */
  captures?: CaptureRow[];
  captureSelectedId?: string | null;
  onSelectCapture?: (id: string) => void;
  onDeleteCapture?: (row: CaptureRow) => void;
};

/** A capture session shown in the chat list. Not a saved run - nothing to delete. */
export type CaptureRow = { id: string; at: number; label: string; count: number };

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
}: Props) {
  const [items, setItems] = React.useState<AgentContextItem[]>([]);
  /** In-flight task, shown as a live row until a transcript is saved. */
  const [live, setLive] = React.useState<AgentTask | null>(null);
  const [loading, setLoading] = React.useState(true);
  const [clearAllOpen, setClearAllOpen] = React.useState(false);
  const [deleteTarget, setDeleteTarget] = React.useState<AgentContextItem | null>(null);
  const [busy, setBusy] = React.useState(false);

  const load = React.useCallback(() => {
    setLoading(true);
    return agentModeStatus(projectId, false)
      .then(s => {
        setItems(s.contextItems ?? []);
        setLive(s.running && s.task?.projectId === projectId ? s.task : null);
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
    const un = listen<AgentTask>('agent-pipeline', e => {
      if (!alive || e.payload.projectId !== projectId) return;
      const phase = e.payload.phase;
      const saved = phase === 'done' || phase === 'error';
      // Stopped runs stay on the live row until they are in the list (and in
      // the window until New chat). Finished ones move to the saved list.
      setLive(saved ? null : e.payload);
      if (saved || phase === 'cancelled') void load();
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
      // Keep the transcript in the chat window until New chat.
      setDeleteTarget(null);
      await load();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  // A follow-up keeps its thread's id, so the running chat may already have a
  // saved row. Listing both shows one chat twice.
  const liveId = live ? String(live.id) : null;
  const liveIsSaved = liveId !== null && items.some(i => i.id === liveId);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Same height as the agent CLI roster strip (h-11) in Agent Mode */}
      <div className="flex h-11 shrink-0 items-center gap-2 border-b bg-card px-3">
        {/* Pane switches scroll rather than clip when the sidebar is narrow. */}
        <div className="flex min-w-0 flex-1 items-center gap-2 overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
          {actions}
        </div>
      </div>

      {beforeList}

      {/* Chats own their New and Clear all, the way Agents owns its New. */}
      <div className="flex h-9 shrink-0 items-center gap-2 border-b bg-card pr-1.5 pl-3">
        <span className="shrink-0 text-xs font-medium text-muted-foreground">
          Chats{items.length ? ` (${items.length})` : ''}
        </span>
        {items.length > 0 && (
          <Button
            variant="ghost"
            size="sm"
            className="ml-auto h-7 shrink-0 px-2 text-sm font-normal text-muted-foreground hover:text-destructive"
            disabled={busy}
            onClick={() => setClearAllOpen(true)}
          >
            Clear all
          </Button>
        )}
        <Button
          variant="ghost"
          size="sm"
          className={
            'h-7 shrink-0 gap-1.5 rounded-sm px-2 text-sm font-normal' +
            (items.length > 0 ? '' : ' ml-auto')
          }
          title="Start a fresh conversation"
          onClick={() => {
            void (async () => {
              try {
                await newAgentChat();
                onSelect(null);
                onLiveCleared?.();
              } catch (e) {
                toast.error(String(e));
              }
            })();
          }}
        >
          <PlusIcon className="size-3.5" />
          New
        </Button>
      </div>

      <div className="min-h-20 flex-1 overflow-y-auto">
        {live && !liveIsSaved && (
          <div className={cn('border-b px-2 py-2', selectedId === null && 'bg-secondary/70')}>
            <button
              type="button"
              className="w-full min-w-0 rounded-md px-1.5 py-1 text-left hover:bg-secondary/50"
              onClick={() => onSelect(null)}
            >
              <p className="line-clamp-2 text-sm font-normal leading-relaxed">{live.goal}</p>
              <p className="mt-0.5 flex items-center gap-1.5 text-xs text-primary">
                <span
                  className={
                    'size-1.5 rounded-full ' +
                    (live.phase === 'cancelled'
                      ? 'bg-muted-foreground'
                      : 'animate-pulse bg-primary')
                  }
                />
                {live.phase === 'planning'
                  ? 'Planning…'
                  : live.phase === 'cancelled'
                    ? 'Stopped'
                    : live.mode === 'chat'
                      ? 'Replying…'
                      : 'Running…'}
              </p>
            </button>
          </div>
        )}
        {loading && items.length === 0 && captures.length === 0 && !live ? (
          <p className="px-3 py-4 text-sm text-muted-foreground">Loading saved chats…</p>
        ) : items.length === 0 && captures.length === 0 && !live ? (
          <PaneEmpty
            title="No saved chats yet"
            description="Finished Agent Mode runs show up here so you can reopen what happened."
          />
        ) : (
          <ul className="divide-y">
            {captures.map(c => (
              <li key={`capture-${c.id}`}>
                <div
                  className={cn(
                    'group flex w-full items-start gap-1 px-2 py-2',
                    captureSelectedId === c.id && 'bg-secondary/70'
                  )}
                >
                  <button
                    type="button"
                    className="min-w-0 flex-1 rounded-md px-1.5 py-1 text-left hover:bg-secondary/50"
                    onClick={() => onSelectCapture?.(c.id)}
                  >
                    {/* Where the chat comes from is the first thing to read, so
                        it sits on the title line rather than in front of the date. */}
                    <div className="flex items-start gap-2">
                      <p className="line-clamp-2 min-w-0 flex-1 text-sm leading-relaxed font-normal">
                        {c.label || 'Untitled'}
                      </p>
                      {/* mt-1 centres the 14px badge on the title's 22.75px first line. */}
                      <span className="mt-1 shrink-0 rounded-sm border border-primary/30 bg-primary/10 px-1 py-px text-[10px] leading-none font-medium tracking-wide text-primary uppercase">
                        IDE
                      </span>
                    </div>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      {new Date(c.at).toLocaleString()} · {c.count} prompt
                      {c.count === 1 ? '' : 's'}
                    </p>
                  </button>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="size-7 shrink-0 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-destructive focus-visible:opacity-100"
                    title="Delete this capture session"
                    onClick={e => {
                      e.stopPropagation();
                      onDeleteCapture?.(c);
                    }}
                  >
                    <Trash2Icon className="size-3.5" />
                  </Button>
                </div>
              </li>
            ))}
            {items.map(item => {
              // The live run is this chat's next turn: its row is the way back
              // to it, not to the transcript it had before this turn started.
              const isLive = item.id === liveId;
              const active = isLive ? selectedId === null : selectedId === item.id;
              return (
                <li key={item.id}>
                  <div
                    className={cn(
                      'group flex w-full items-start gap-1 px-2 py-2',
                      active && 'bg-secondary/70'
                    )}
                  >
                    <button
                      type="button"
                      className="min-w-0 flex-1 rounded-md px-1.5 py-1 text-left hover:bg-secondary/50"
                      onClick={() => onSelect(isLive ? null : item.id)}
                    >
                      <p className="line-clamp-2 text-sm font-normal leading-relaxed">
                        {item.goal}
                      </p>
                      {isLive && live && (live.phase === 'planning' || live.phase === 'running') ? (
                        <p className="mt-0.5 flex items-center gap-1.5 text-xs text-primary">
                          <span className="size-1.5 animate-pulse rounded-full bg-primary" />
                          {live.phase === 'planning'
                            ? 'Planning…'
                            : live.mode === 'chat'
                              ? 'Replying…'
                              : 'Running…'}
                        </p>
                      ) : isLive && live?.phase === 'cancelled' ? (
                        <p className="mt-0.5 text-xs text-muted-foreground">Stopped</p>
                      ) : (
                        <p className="mt-0.5 text-xs text-muted-foreground">
                          {new Date(item.at).toLocaleString()}
                        </p>
                      )}
                    </button>
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-7 shrink-0 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-destructive focus-visible:opacity-100"
                      title={isLive ? 'This chat is running' : 'Delete this saved chat'}
                      disabled={busy || isLive}
                      onClick={e => {
                        e.stopPropagation();
                        setDeleteTarget(item);
                      }}
                    >
                      <Trash2Icon className="size-3.5" />
                    </Button>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>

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
