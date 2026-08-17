// Agent Mode sidebar: saved viking context as a chat list.

import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import { PlusIcon, Trash2Icon, WaypointsIcon } from 'lucide-react';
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
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from '@/components/ui/empty';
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
};

export function AgentChatsPane({
  projectId,
  selectedId,
  onSelect,
  refreshKey = 0,
  onLiveCleared,
}: Props) {
  const [items, setItems] = React.useState<AgentContextItem[]>([]);
  /**
   * The task running right now, which has no saved transcript yet.
   *
   * Runs are written to the context store when they finish, so a task in
   * flight was invisible here - the list said "No saved chats yet" while the
   * agent was plainly working, and there was no row to click back to.
   */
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

  // The same stream the conversation follows, so the live row appears as the
  // run starts rather than at the next reload.
  React.useEffect(() => {
    let alive = true;
    const un = listen<AgentTask>('agent-pipeline', e => {
      if (!alive || e.payload.projectId !== projectId) return;
      const done = ['done', 'error', 'cancelled'].includes(e.payload.phase);
      setLive(done ? null : e.payload);
      // A finished run has a transcript now - pick it up.
      if (done) void load();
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
      if (selectedId === item.id) onSelect(null);
      setDeleteTarget(null);
      await load();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Same height as the agent CLI roster strip (h-11) in Agent Mode */}
      <div className="flex h-11 shrink-0 flex-nowrap items-center gap-2 border-b bg-card px-3">
        <Button
          variant="outline"
          size="sm"
          className="h-7 gap-1.5 rounded-sm px-2 text-sm font-normal"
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
          New chat
        </Button>
        {items.length > 0 && (
          <Button
            variant="ghost"
            size="sm"
            className="ml-auto h-7 px-2 text-sm font-normal text-muted-foreground hover:text-destructive"
            disabled={busy}
            onClick={() => setClearAllOpen(true)}
          >
            Clear all
          </Button>
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {live && (
          <div className={cn('border-b px-2 py-2', selectedId === null && 'bg-secondary/70')}>
            <button
              type="button"
              className="w-full min-w-0 rounded-md px-1.5 py-1 text-left hover:bg-secondary/50"
              onClick={() => onSelect(null)}
            >
              <p className="line-clamp-2 text-sm font-normal leading-relaxed">{live.goal}</p>
              <p className="mt-0.5 flex items-center gap-1.5 text-xs text-primary">
                <span className="size-1.5 animate-pulse rounded-full bg-primary" />
                {live.phase === 'planning' ? 'Planning…' : 'Running…'}
              </p>
            </button>
          </div>
        )}
        {loading && items.length === 0 && !live ? (
          <p className="px-3 py-4 text-sm text-muted-foreground">Loading saved chats…</p>
        ) : items.length === 0 && !live ? (
          <Empty className="border-0 py-10">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <WaypointsIcon />
              </EmptyMedia>
              <EmptyTitle>No saved chats yet</EmptyTitle>
              <EmptyDescription>
                Finished Agent Mode runs show up here so you can reopen what happened.
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <ul className="divide-y">
            {items.map(item => {
              const active = selectedId === item.id;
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
                      onClick={() => onSelect(item.id)}
                    >
                      <p className="line-clamp-2 text-sm font-normal leading-relaxed">
                        {item.goal}
                      </p>
                      <p className="mt-0.5 text-xs text-muted-foreground">
                        {new Date(item.at).toLocaleString()}
                      </p>
                    </button>
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-7 shrink-0 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-destructive focus-visible:opacity-100"
                      title="Delete this saved chat"
                      disabled={busy}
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
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete this saved chat?</AlertDialogTitle>
            <AlertDialogDescription>
              {deleteTarget
                ? `Remove "${deleteTarget.goal}" from remembered context. Other chats stay.`
                : ''}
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
