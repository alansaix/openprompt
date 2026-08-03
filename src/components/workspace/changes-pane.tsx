// Working-tree changes: the file list, what's selected for the commit, and
// the commit form itself.

import * as React from 'react';
import {
  ArchiveIcon,
  ArchiveRestoreIcon,
  GitCommitVerticalIcon,
  SparklesIcon,
  Trash2Icon,
  Undo2Icon,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import { type GitFile } from '@/store';
import { STATUS_MARK } from '@/components/workspace/shared';

function ScrollableTextarea({
  value,
  onChange,
  placeholder,
  minClassName,
  maxClassName,
  rows = 2,
}: {
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  minClassName: string;
  maxClassName: string;
  rows?: number;
}) {
  const scrollRef = React.useRef<HTMLDivElement>(null);
  const textareaRef = React.useRef<HTMLTextAreaElement>(null);

  React.useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = '0';
    el.style.height = `${el.scrollHeight}px`;
  }, [value]);

  React.useEffect(() => {
    const wrapper = scrollRef.current;
    const textarea = textareaRef.current;
    if (!wrapper || !textarea) return;
    const onWheel = (e: WheelEvent) => {
      if (wrapper.scrollHeight <= wrapper.clientHeight) return;
      e.preventDefault();
      e.stopPropagation();
      wrapper.scrollTop += e.deltaY;
    };
    wrapper.addEventListener('wheel', onWheel, { passive: false });
    textarea.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      wrapper.removeEventListener('wheel', onWheel);
      textarea.removeEventListener('wheel', onWheel);
    };
  }, []);

  return (
    <div
      ref={scrollRef}
      data-commit-scroll=""
      className={`overflow-y-auto overscroll-y-contain rounded-lg border border-input bg-transparent focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50 dark:bg-input/30 ${maxClassName}`}
    >
      <textarea
        ref={textareaRef}
        className={`block w-full resize-none border-0 bg-transparent px-3 py-2.5 text-sm leading-relaxed whitespace-pre-wrap outline-none focus-visible:outline-none ${minClassName}`}
        placeholder={placeholder}
        rows={rows}
        value={value}
        onChange={e => onChange(e.target.value)}
      />
    </div>
  );
}

export function FileRow({
  file,
  checked,
  active,
  onToggle,
  onOpen,
}: {
  file: GitFile;
  checked: boolean;
  active: boolean;
  onToggle: (v: boolean) => void;
  onOpen: () => void;
}) {
  const s = STATUS_MARK[file.status];
  return (
    <div
      className={
        'flex items-center gap-3 px-4 py-2.5 text-sm ' + (active ? 'bg-muted' : 'hover:bg-muted/50')
      }
    >
      <Checkbox
        checked={checked}
        aria-label={`Include ${file.path}`}
        onCheckedChange={v => onToggle(v === true)}
      />
      <button
        type="button"
        className="min-w-0 flex-1 truncate text-left"
        title={file.from ? `${file.from} → ${file.path}` : file.path}
        onClick={onOpen}
      >
        <span className="truncate font-mono text-sm">{file.path}</span>
      </button>
      {file.conflicted && (
        <span className="shrink-0 text-sm text-destructive" title="Conflicted">
          !
        </span>
      )}
      <span
        className={`shrink-0 rounded px-1.5 py-0.5 font-mono text-xs font-semibold ${s.className} bg-current/10`}
        title={file.untracked ? 'Untracked' : s.label}
      >
        {s.mark}
      </span>
    </div>
  );
}

export function ChangesPane({
  files,
  staged,
  unstaged,
  selected,
  unticked,
  setUnticked,
  openPath,
  onOpenPath,
  summary,
  onSummary,
  description,
  onDescription,
  branch,
  busy,
  onCommit,
  onGenerate,
  onDiscard,
  stashes,
  onStash,
  onStashPop,
  lastCommit,
  onUndoCommit,
  isRepo,
  hasFolder,
}: {
  files: GitFile[];
  staged: GitFile[];
  unstaged: GitFile[];
  selected: string[];
  unticked: ReadonlySet<string>;
  setUnticked: React.Dispatch<React.SetStateAction<ReadonlySet<string>>>;
  openPath: string;
  onOpenPath: (p: string) => void;
  summary: string;
  onSummary: (s: string) => void;
  description: string;
  onDescription: (d: string) => void;
  branch: string | null;
  busy: string;
  onCommit: () => void;
  onGenerate: () => void;
  onDiscard: () => void;
  stashes: number;
  onStash: () => void;
  onStashPop: () => void;
  /** `hash subject` of HEAD, shown next to the Undo button. */
  lastCommit: string | null;
  onUndoCommit: () => void;
  isRepo: boolean;
  hasFolder: boolean;
}) {
  const togglePath = (path: string, include: boolean) =>
    setUnticked(prev => {
      const next = new Set(prev);
      if (include) next.delete(path);
      else next.add(path);
      return next;
    });

  const commitFormRef = React.useRef<HTMLDivElement>(null);
  React.useEffect(() => {
    const form = commitFormRef.current;
    if (!form) return;
    // Without a scroll target under the cursor, Tauri/WebKit scrolls the file
    // list above — consume any wheel that bubbles out of the textareas.
    const consumeWheel = (e: WheelEvent) => {
      e.preventDefault();
      e.stopPropagation();
    };
    form.addEventListener('wheel', consumeWheel, { passive: false });
    return () => form.removeEventListener('wheel', consumeWheel);
  }, []);

  if (!hasFolder) {
    return (
      <p className="p-6 text-sm leading-relaxed text-muted-foreground">
        This project has no folders. Add one in project settings.
      </p>
    );
  }
  if (!isRepo) {
    return (
      <p className="p-6 text-sm leading-relaxed text-muted-foreground">
        This folder is not a git repository, so there are no uncommitted changes to show.
      </p>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-3 border-b px-4 py-3 text-sm text-muted-foreground">
        <Checkbox
          id="select-all-files"
          checked={files.length > 0 && selected.length === files.length}
          disabled={files.length === 0}
          onCheckedChange={v =>
            setUnticked(v === true ? new Set() : new Set(files.map(f => f.path)))
          }
        />
        <Label htmlFor="select-all-files" className="text-sm font-normal">
          {files.length === 0
            ? '0 changed files'
            : `${selected.length} of ${files.length} selected`}
        </Label>
        <div className="ml-auto flex items-center gap-3">
          {stashes > 0 && (
            <button
              type="button"
              className="flex items-center gap-1.5 text-sm hover:underline disabled:opacity-50"
              disabled={!!busy}
              title="git stash pop — bring the stashed changes back"
              onClick={onStashPop}
            >
              <ArchiveRestoreIcon className="size-4" />
              Restore stash{stashes > 1 ? ` (${stashes})` : ''}
            </button>
          )}
          {files.length > 0 && (
            <button
              type="button"
              className="flex items-center gap-1.5 text-sm hover:underline disabled:opacity-50"
              disabled={!!busy}
              title="git stash — park all changes (untracked files too) and clean the working tree"
              onClick={onStash}
            >
              <ArchiveIcon className="size-4" />
              Stash
            </button>
          )}
          {selected.length > 0 && (
            <button
              type="button"
              className="flex items-center gap-1.5 text-sm text-destructive hover:underline"
              title="Discard the selected files' changes"
              onClick={onDiscard}
            >
              <Trash2Icon className="size-4" />
              Discard
            </button>
          )}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {files.length === 0 ? (
          <div className="flex flex-col items-center gap-3 px-6 py-16 text-center">
            <p className="text-base font-medium">No local changes</p>
            <p className="max-w-xs text-sm text-muted-foreground">
              There are no uncommitted changes in this repository.
            </p>
          </div>
        ) : (
          <>
            {staged.length > 0 && (
              <div>
                <div className="sticky top-0 z-10 border-b bg-background/95 px-4 py-2 text-xs font-medium tracking-wide text-muted-foreground uppercase backdrop-blur">
                  Staged · {staged.length}
                </div>
                {staged.map(f => (
                  <FileRow
                    key={`s-${f.path}`}
                    file={f}
                    checked={!unticked.has(f.path)}
                    active={openPath === f.path}
                    onToggle={v => togglePath(f.path, v)}
                    onOpen={() => onOpenPath(f.path)}
                  />
                ))}
              </div>
            )}
            {unstaged.length > 0 && (
              <div>
                <div className="sticky top-0 z-10 border-b bg-background/95 px-4 py-2 text-xs font-medium tracking-wide text-muted-foreground uppercase backdrop-blur">
                  {staged.length > 0 ? 'Changes' : 'Changed files'} · {unstaged.length}
                </div>
                {unstaged.map(f => (
                  <FileRow
                    key={`u-${f.path}`}
                    file={f}
                    checked={!unticked.has(f.path)}
                    active={openPath === f.path}
                    onToggle={v => togglePath(f.path, v)}
                    onOpen={() => onOpenPath(f.path)}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </div>

      <div
        ref={commitFormRef}
        className="relative z-10 shrink-0 space-y-3 border-t bg-background p-4"
      >
        <div className="flex min-w-0 items-start gap-2">
          <ScrollableTextarea
            value={summary}
            onChange={onSummary}
            placeholder={selected.length === 1 ? `Update ${selected[0]}` : 'Summary (required)'}
            minClassName="min-h-10"
            maxClassName="max-h-24 min-w-0 flex-1"
            rows={1}
          />
          <Button
            variant="outline"
            size="icon"
            className="size-10 shrink-0"
            disabled={selected.length === 0 || !!busy}
            title="Write the message with Claude, from the diff of the selected files"
            onClick={onGenerate}
          >
            <SparklesIcon className={busy === 'generate' ? 'animate-pulse' : undefined} />
          </Button>
        </div>
        <ScrollableTextarea
          value={description}
          onChange={onDescription}
          placeholder="Description"
          minClassName="min-h-24"
          maxClassName="max-h-48"
          rows={4}
        />
        <Button
          className="h-10 w-full"
          disabled={!summary.trim() || selected.length === 0 || !!busy}
          onClick={onCommit}
        >
          <GitCommitVerticalIcon />
          {busy === 'commit'
            ? 'Committing…'
            : `Commit ${selected.length} file${selected.length === 1 ? '' : 's'} to ${branch ?? 'HEAD'}`}
        </Button>
        {lastCommit && (
          <button
            type="button"
            className="flex w-full min-w-0 items-center justify-center gap-1.5 text-xs text-muted-foreground hover:text-foreground disabled:opacity-50"
            disabled={!!busy}
            title="Undo the last commit — its changes return to the working tree (refused once pushed)"
            onClick={onUndoCommit}
          >
            <Undo2Icon className="size-3.5 shrink-0" />
            <span className="truncate">Undo last commit · {lastCommit}</span>
          </button>
        )}
      </div>
    </div>
  );
}

/* Commit graph geometry. Rows are a fixed height because the rail is drawn per
 * row: a line leaving the bottom of one SVG has to meet the top of the next. */
