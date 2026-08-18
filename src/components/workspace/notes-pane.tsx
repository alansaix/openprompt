// Project notes list: create, select, delete.

import * as React from 'react';
import { PlusIcon, StickyNoteIcon, Trash2Icon } from 'lucide-react';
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
import { Input } from '@/components/ui/input';
import { deleteNote, listNotes, renameNote, type NoteListItem } from '@/store';

type Props = {
  projectId: string;
  selectedId: string | null;
  onSelect: (id: string | null) => void;
  onCreate: () => void;
  onRenamed?: (id: string, title: string) => void;
  refreshKey?: number;
};

export function NotesPane({
  projectId,
  selectedId,
  onSelect,
  onCreate,
  onRenamed,
  refreshKey = 0,
}: Props) {
  const [items, setItems] = React.useState<NoteListItem[]>([]);
  const [loading, setLoading] = React.useState(true);
  const [deleteTarget, setDeleteTarget] = React.useState<NoteListItem | null>(null);
  const [busy, setBusy] = React.useState(false);
  const [renaming, setRenaming] = React.useState<{
    id: string;
    title: string;
    original: string;
  } | null>(null);
  const renameInputRef = React.useRef<HTMLInputElement>(null);

  React.useEffect(() => {
    if (!renaming) return;
    const el = renameInputRef.current;
    if (!el) return;
    el.focus();
    el.select();
  }, [renaming?.id]);

  const load = React.useCallback(() => {
    setLoading(true);
    return listNotes(projectId)
      .then(setItems)
      .catch(e => toast.error(String(e)))
      .finally(() => setLoading(false));
  }, [projectId]);

  React.useEffect(() => {
    void load();
  }, [load, refreshKey]);

  const deleteOne = async (item: NoteListItem) => {
    setBusy(true);
    try {
      await deleteNote(item.id);
      if (selectedId === item.id) onSelect(null);
      setDeleteTarget(null);
      await load();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const commitRename = async () => {
    if (!renaming) return;
    const next = renaming.title.trim();
    const { id, original } = renaming;
    setRenaming(null);
    if (next === original) return;
    try {
      await renameNote(id, next);
      onRenamed?.(id, next);
      await load();
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex h-11 shrink-0 flex-nowrap items-center gap-2 border-b bg-card px-3">
        <Button
          variant="outline"
          size="sm"
          className="h-7 gap-1.5 rounded-sm px-2 text-sm font-normal"
          onClick={onCreate}
        >
          <PlusIcon className="size-3.5" />
          New note
        </Button>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {loading && items.length === 0 ? (
          <p className="px-3 py-4 text-sm text-muted-foreground">Loading notes…</p>
        ) : items.length === 0 ? (
          <Empty className="border-0 py-10">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <StickyNoteIcon />
              </EmptyMedia>
              <EmptyTitle>No notes yet</EmptyTitle>
              <EmptyDescription>Todos and project notes live here, per project.</EmptyDescription>
            </EmptyHeader>
            <Button variant="outline" size="sm" className="mt-2" onClick={onCreate}>
              <PlusIcon className="size-3.5" />
              New note
            </Button>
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
                      active && 'bg-row-selected'
                    )}
                  >
                    {renaming?.id === item.id ? (
                      <div className="min-w-0 flex-1 px-1.5 py-1">
                        <Input
                          ref={renameInputRef}
                          autoFocus
                          className="h-8"
                          value={renaming.title}
                          placeholder="Untitled"
                          aria-label="Note title"
                          onChange={e => setRenaming({ ...renaming, title: e.target.value })}
                          onClick={e => e.stopPropagation()}
                          onBlur={() => void commitRename()}
                          onKeyDown={e => {
                            if (e.key === 'Enter') {
                              e.preventDefault();
                              void commitRename();
                            }
                            if (e.key === 'Escape') setRenaming(null);
                          }}
                        />
                      </div>
                    ) : (
                      <button
                        type="button"
                        className="min-w-0 flex-1 rounded-md px-1.5 py-1 text-left hover:bg-muted/80"
                        onClick={() => onSelect(item.id)}
                        onDoubleClick={e => {
                          e.preventDefault();
                          e.stopPropagation();
                          onSelect(item.id);
                          setRenaming({
                            id: item.id,
                            title: item.title,
                            original: item.title,
                          });
                        }}
                      >
                        <p className="line-clamp-2 text-sm font-normal leading-relaxed">
                          {item.title.trim() || 'Untitled'}
                        </p>
                        <p className="mt-0.5 text-xs text-muted-foreground">
                          {new Date(item.updatedAt).toLocaleString()}
                        </p>
                      </button>
                    )}
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-7 shrink-0 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-destructive focus-visible:opacity-100"
                      title="Delete this note"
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

      <AlertDialog
        open={deleteTarget !== null}
        onOpenChange={open => !busy && !open && setDeleteTarget(null)}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete this note?</AlertDialogTitle>
            <AlertDialogDescription>
              {deleteTarget
                ? `Remove "${deleteTarget.title.trim() || 'Untitled'}". This cannot be undone.`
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
