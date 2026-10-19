// Working-tree changes: file list, commit selection, and the commit form.

import * as React from 'react';
import {
  ArchiveIcon,
  ArchiveRestoreIcon,
  FolderIcon,
  GitCommitVerticalIcon,
  MoreHorizontalIcon,
  PencilIcon,
  SparklesIcon,
  Trash2Icon,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Label } from '@/components/ui/label';
import { type GitFile } from '@/store';
import { PaneEmpty, STATUS_MARK, paneToolbarClass } from '@/components/workspace/shared';

function ScrollableTextarea({
  value,
  onChange,
  placeholder,
  minClassName,
  maxClassName,
  rows = 2,
  footer,
  scrollBoth = false,
}: {
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  minClassName: string;
  maxClassName: string;
  rows?: number;
  /** Tools pinned under the text, inside the field's border (not scrolled). */
  footer?: React.ReactNode;
  /** Description: vertical and horizontal bars on the field itself. */
  scrollBoth?: boolean;
}) {
  const scrollRef = React.useRef<HTMLDivElement>(null);
  const textareaRef = React.useRef<HTMLTextAreaElement>(null);

  React.useLayoutEffect(() => {
    if (scrollBoth) return;
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = '0';
    el.style.height = `${el.scrollHeight}px`;
  }, [value, scrollBoth]);

  React.useEffect(() => {
    const wrapper = scrollRef.current;
    const textarea = textareaRef.current;
    if (!wrapper || !textarea) return;
    const scroller = scrollBoth ? textarea : wrapper;
    const onWheel = (e: WheelEvent) => {
      const maxY = scroller.scrollHeight - scroller.clientHeight;
      const maxX = scroller.scrollWidth - scroller.clientWidth;
      if (maxY <= 0 && maxX <= 0) return;
      e.preventDefault();
      e.stopPropagation();
      if (maxY > 0) scroller.scrollTop += e.deltaY;
      if (maxX > 0) scroller.scrollLeft += e.shiftKey && e.deltaX === 0 ? e.deltaY : e.deltaX;
    };
    wrapper.addEventListener('wheel', onWheel, { passive: false });
    textarea.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      wrapper.removeEventListener('wheel', onWheel);
      textarea.removeEventListener('wheel', onWheel);
    };
  }, [scrollBoth]);

  return (
    <div className="rounded-md border border-border bg-input focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/40">
      <div
        ref={scrollRef}
        data-commit-scroll={scrollBoth ? undefined : ''}
        className={scrollBoth ? undefined : `overflow-y-auto overscroll-y-contain ${maxClassName}`}
      >
        <textarea
          ref={textareaRef}
          wrap={scrollBoth ? 'off' : 'soft'}
          data-commit-scroll={scrollBoth ? '' : undefined}
          className={
            scrollBoth
              ? `block w-full resize-none border-0 bg-transparent px-2.5 py-2 text-sm font-normal leading-relaxed whitespace-pre outline-none focus-visible:outline-none ${value ? 'overflow-auto' : 'overflow-hidden'} ${minClassName} ${maxClassName}`
              : `block w-full resize-none border-0 bg-transparent px-2.5 py-2 text-sm font-normal leading-relaxed whitespace-pre-wrap outline-none focus-visible:outline-none ${minClassName}`
          }
          placeholder={placeholder}
          rows={rows}
          value={value}
          onChange={e => onChange(e.target.value)}
        />
      </div>
      {footer && <div className="flex items-center gap-1 px-1.5 pb-1.5">{footer}</div>}
    </div>
  );
}

function ChangesSectionHeader({
  label,
  count,
  showActions,
  busy,
  filesCount,
  selectedCount,
  stashes,
  onStash,
  onStashPop,
  onDiscard,
}: {
  label: string;
  count: number;
  showActions: boolean;
  busy: string;
  filesCount: number;
  selectedCount: number;
  stashes: number;
  onStash: () => void;
  onStashPop: () => void;
  onDiscard: () => void;
}) {
  const hasMenu = showActions && (stashes > 0 || filesCount > 0 || selectedCount > 0);

  return (
    <div className="sticky top-0 z-10 flex items-center gap-2 border-b bg-card px-3 py-2">
      <span className="min-w-0 flex-1 truncate text-xs font-medium text-muted-foreground sm:text-sm">
        {label} · {count}
      </span>
      {hasMenu ? (
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                variant="ghost"
                size="icon"
                className="size-7 shrink-0 text-muted-foreground"
                title="File actions"
                disabled={!!busy}
              />
            }
          >
            <MoreHorizontalIcon className="size-4" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-52">
            {stashes > 0 && (
              <DropdownMenuItem disabled={!!busy} onClick={onStashPop}>
                <ArchiveRestoreIcon />
                Restore stash{stashes > 1 ? ` (${stashes})` : ''}
              </DropdownMenuItem>
            )}
            {filesCount > 0 && (
              <DropdownMenuItem disabled={!!busy} onClick={onStash}>
                <ArchiveIcon />
                Stash all changes
              </DropdownMenuItem>
            )}
            {selectedCount > 0 && (
              <DropdownMenuItem variant="destructive" onClick={onDiscard}>
                <Trash2Icon />
                Discard selected ({selectedCount})
              </DropdownMenuItem>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      ) : null}
    </div>
  );
}

export function FileRow({
  file,
  checked,
  active,
  onToggle,
  onOpen,
  onHover,
  onMenu,
}: {
  file: GitFile;
  checked: boolean;
  active: boolean;
  onToggle: (v: boolean) => void;
  onOpen: () => void;
  /** Pointer arrived on the row - a chance to fetch its diff before the click. */
  onHover?: () => void;
  /** Right-click or the row's "…" - the file's actions, at that point. */
  onMenu?: (at: { x: number; y: number }) => void;
}) {
  const s = STATUS_MARK[file.status];
  return (
    <div
      className={
        'group/file flex items-center gap-2 py-2 pr-3 pl-3 text-sm ' +
        (active ? 'bg-row-selected' : 'hover:bg-muted/80')
      }
      onContextMenu={e => {
        if (!onMenu) return;
        e.preventDefault();
        onMenu({ x: e.clientX, y: e.clientY });
      }}
    >
      <Checkbox
        checked={checked}
        aria-label={`Include ${file.path}`}
        onCheckedChange={v => onToggle(v === true)}
      />
      <button
        type="button"
        className="min-w-0 flex-1 truncate text-left font-normal"
        title={file.from ? `${file.from} → ${file.path}` : file.path}
        onClick={onOpen}
        onPointerEnter={onHover}
        onFocus={onHover}
      >
        <span className="truncate text-sm leading-relaxed">{file.path}</span>
      </button>
      {file.conflicted && (
        <span className="shrink-0 text-sm text-destructive" title="Conflicted">
          !
        </span>
      )}
      {onMenu && (
        <button
          type="button"
          aria-label={`Actions for ${file.path}`}
          className="hidden size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-muted hover:text-foreground group-hover/file:flex"
          onClick={e => {
            e.stopPropagation();
            const r = e.currentTarget.getBoundingClientRect();
            onMenu({ x: r.left, y: r.bottom + 2 });
          }}
        >
          <MoreHorizontalIcon className="size-3.5" />
        </button>
      )}
      <span
        className={`shrink-0 font-mono text-[10px] font-semibold ${s.className}`}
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
  isRepo,
  hasFolder,
  onInitRepo,
  missing,
  folder,
  onManageFolders,
  onFileMenu,
  onHoverPath,
  amend,
  onCancelAmend,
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
  isRepo: boolean;
  hasFolder: boolean;
  /** Turn the folder into a repository, when it isn't one yet. */
  onInitRepo: () => void;
  /** The folder is no longer on disk. */
  missing: boolean;
  /** The folder this pane is showing, for the "it's gone" message. */
  folder: string;
  /** Open project settings, where a folder can be removed or replaced. */
  onManageFolders: () => void;
  /** A file's GitHub Desktop-style actions, opened at a point on screen. */
  onFileMenu?: (file: GitFile, at: { x: number; y: number }) => void;
  onHoverPath?: (path: string) => void;
  /** The commit form is rewriting the last commit instead of adding one. */
  amend?: boolean;
  onCancelAmend?: () => void;
}) {
  const togglePath = (path: string, include: boolean) =>
    setUnticked(prev => {
      const next = new Set(prev);
      if (include) next.delete(path);
      else next.add(path);
      return next;
    });

  const commitLabel =
    busy === 'commit'
      ? amend
        ? 'Amending…'
        : 'Committing…'
      : amend
        ? `Amend last commit${selected.length ? ` with ${selected.length} file${selected.length === 1 ? '' : 's'}` : ''}`
        : `Commit ${selected.length} file${selected.length === 1 ? '' : 's'} to ${branch ?? 'HEAD'}`;

  const commitFormRef = React.useRef<HTMLDivElement>(null);
  React.useEffect(() => {
    const form = commitFormRef.current;
    if (!form) return;
    // Without a scroll target under the cursor, Tauri/WebKit scrolls the file
    // list above - consume any wheel that bubbles out of the textareas.
    const consumeWheel = (e: WheelEvent) => {
      e.preventDefault();
      e.stopPropagation();
    };
    form.addEventListener('wheel', consumeWheel, { passive: false });
    return () => form.removeEventListener('wheel', consumeWheel);
  }, []);

  if (!hasFolder) {
    return (
      <div className="flex min-h-0 flex-1 flex-col">
        <p className="p-6 text-sm leading-relaxed text-muted-foreground">
          This project has no folders. Add one in project settings.
        </p>
      </div>
    );
  }
  // Checked before `isRepo`: a folder that is gone also reports "not a
  // repository", and offering to `git init` into it would only fail.
  if (missing) {
    return (
      <div className="flex min-h-0 flex-1 flex-col">
        <div className="space-y-3 p-6">
          <p className="text-sm leading-relaxed text-muted-foreground">
            This folder is no longer on disk:
          </p>
          <p className="rounded-md bg-muted/60 px-2 py-1 font-mono text-xs break-all">{folder}</p>
          <p className="text-sm leading-relaxed text-muted-foreground">
            It was deleted, moved, or is on a drive that isn&apos;t mounted. Nothing is captured
            from it until it comes back.
          </p>
          <Button size="sm" variant="outline" onClick={onManageFolders}>
            <FolderIcon className="size-4" />
            Manage project folders
          </Button>
          <p className="text-xs text-muted-foreground">
            The folder is kept on the project until you remove it, so an unmounted drive
            doesn&apos;t cost you the setup.
          </p>
        </div>
      </div>
    );
  }
  if (!isRepo) {
    return (
      <div className="flex min-h-0 flex-1 flex-col">
        <div className="space-y-3 p-6">
          <p className="text-sm leading-relaxed text-muted-foreground">
            This folder is not a git repository, so there are no changes to track yet. Start one
            here and its files show up as changes for you to commit.
          </p>
          <Button size="sm" disabled={!!busy} onClick={onInitRepo}>
            <GitCommitVerticalIcon className="size-4" />
            {busy === 'init' ? 'Initializing…' : 'Initialize repository'}
          </Button>
          <p className="text-xs text-muted-foreground">
            Runs <span className="font-mono">git init -b main</span> in this folder. Nothing is
            committed until you choose what goes in.
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className={`${paneToolbarClass} h-9 text-xs text-muted-foreground sm:text-sm`}>
        <Checkbox
          id="select-all-files"
          className="shrink-0"
          checked={files.length > 0 && selected.length === files.length}
          disabled={files.length === 0}
          onCheckedChange={v =>
            setUnticked(v === true ? new Set() : new Set(files.map(f => f.path)))
          }
        />
        <Label
          htmlFor="select-all-files"
          className="shrink-0 whitespace-nowrap text-xs font-normal sm:text-sm"
        >
          {files.length === 0
            ? '0 changed files'
            : `${selected.length} of ${files.length} selected`}
        </Label>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {files.length === 0 ? (
          <PaneEmpty
            title="No local changes"
            description="There are no uncommitted changes in this repository."
          />
        ) : (
          <>
            {staged.length > 0 && (
              <div>
                <ChangesSectionHeader
                  label="Staged"
                  count={staged.length}
                  showActions={unstaged.length === 0}
                  busy={busy}
                  filesCount={files.length}
                  selectedCount={selected.length}
                  stashes={stashes}
                  onStash={onStash}
                  onStashPop={onStashPop}
                  onDiscard={onDiscard}
                />
                {staged.map(f => (
                  <FileRow
                    key={`s-${f.path}`}
                    file={f}
                    checked={!unticked.has(f.path)}
                    active={openPath === f.path}
                    onToggle={v => togglePath(f.path, v)}
                    onOpen={() => onOpenPath(f.path)}
                    onHover={onHoverPath ? () => onHoverPath(f.path) : undefined}
                    onMenu={onFileMenu ? at => onFileMenu(f, at) : undefined}
                  />
                ))}
              </div>
            )}
            {unstaged.length > 0 && (
              <div>
                <ChangesSectionHeader
                  label={staged.length > 0 ? 'Changes' : 'Changed files'}
                  count={unstaged.length}
                  showActions
                  busy={busy}
                  filesCount={files.length}
                  selectedCount={selected.length}
                  stashes={stashes}
                  onStash={onStash}
                  onStashPop={onStashPop}
                  onDiscard={onDiscard}
                />
                {unstaged.map(f => (
                  <FileRow
                    key={`u-${f.path}`}
                    file={f}
                    checked={!unticked.has(f.path)}
                    active={openPath === f.path}
                    onToggle={v => togglePath(f.path, v)}
                    onOpen={() => onOpenPath(f.path)}
                    onHover={onHoverPath ? () => onHoverPath(f.path) : undefined}
                    onMenu={onFileMenu ? at => onFileMenu(f, at) : undefined}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </div>

      <div ref={commitFormRef} className="relative z-10 shrink-0 space-y-2 border-t bg-card p-3">
        {amend && (
          <div className="flex items-center gap-2 rounded-md bg-muted/60 px-2.5 py-1.5 text-xs text-muted-foreground">
            <PencilIcon className="size-3.5 shrink-0" />
            <span className="min-w-0 flex-1 truncate">
              Amending the last commit - selected files are added to it.
            </span>
            <button
              type="button"
              className="shrink-0 font-medium text-foreground hover:underline"
              onClick={onCancelAmend}
            >
              Cancel
            </button>
          </div>
        )}
        <ScrollableTextarea
          value={summary}
          onChange={onSummary}
          placeholder={selected.length === 1 ? `Update ${selected[0]}` : 'Summary (required)'}
          minClassName="min-h-9"
          maxClassName="max-h-20"
          rows={1}
        />
        <ScrollableTextarea
          value={description}
          onChange={onDescription}
          placeholder="Description"
          minClassName="min-h-16"
          maxClassName="max-h-32"
          rows={3}
          scrollBoth
          footer={
            <Button
              variant="ghost"
              size="icon"
              className="size-7 text-muted-foreground hover:text-foreground"
              disabled={selected.length === 0 || !!busy}
              title="Generate commit message with AI, from the diff of the selected files"
              aria-label="Generate commit message with AI"
              onClick={onGenerate}
            >
              <SparklesIcon className={busy === 'generate' ? 'animate-pulse' : undefined} />
            </Button>
          }
        />
        <Button
          className="h-9 w-full min-w-0 overflow-hidden text-sm font-normal"
          disabled={!summary.trim() || (!amend && selected.length === 0) || !!busy}
          onClick={onCommit}
          title={commitLabel}
        >
          {amend ? <PencilIcon /> : <GitCommitVerticalIcon />}
          <span className="min-w-0 truncate">{commitLabel}</span>
        </Button>
      </div>
    </div>
  );
}
