// GitHub Desktop-style item actions: one menu component, one entry builder per
// kind of thing (file, folder, branch, commit). The workspace owns the state
// and the dialogs; this file only decides which actions apply to an item.

import * as React from 'react';
import { createPortal } from 'react-dom';
import { toast } from 'sonner';
import type { LucideIcon } from 'lucide-react';
import {
  ArrowUpFromLineIcon,
  ArrowDownToLineIcon,
  ClipboardCopyIcon,
  CopyIcon,
  EyeOffIcon,
  ExternalLinkIcon,
  FileDiffIcon,
  FolderOpenIcon,
  GitBranchIcon,
  GitCommitHorizontalIcon,
  GitCompareIcon,
  GitMergeIcon,
  GitPullRequestIcon,
  HistoryIcon,
  MinusCircleIcon,
  PencilIcon,
  PlusCircleIcon,
  PlusIcon,
  RotateCcwIcon,
  TagIcon,
  Trash2Icon,
  UndoIcon,
  UploadIcon,
} from 'lucide-react';
import { cn } from '@/lib/utils';
import { editors, openPath, openUrl, revealPath, type EditorRow, type GitFile } from '@/store';

export type MenuAt = { x: number; y: number };

export type MenuEntry =
  | {
      type?: 'item';
      label: string;
      icon?: LucideIcon;
      onSelect: () => void;
      destructive?: boolean;
      disabled?: boolean;
      /** Right-aligned hint, e.g. a shortcut or the branch it acts on. */
      hint?: string;
    }
  | { type: 'sep' }
  | { type: 'label'; label: string };

export const sep: MenuEntry = { type: 'sep' };

/** Where to put a menu opened from a click on `el` rather than a right-click. */
export function menuAtElement(el: HTMLElement): MenuAt {
  const r = el.getBoundingClientRect();
  return { x: r.left, y: r.bottom + 2 };
}

/**
 * A menu at a point on screen. Escape / outside press close it; arrows and
 * Enter drive it from the keyboard. Rendered in a body portal so it can open
 * from inside another menu (the branch list) without being clipped by it.
 */
export function ActionMenu({
  at,
  entries,
  onClose,
}: {
  at: MenuAt;
  entries: MenuEntry[];
  onClose: () => void;
}) {
  const ref = React.useRef<HTMLDivElement>(null);
  const [pos, setPos] = React.useState(at);
  const items = entries.filter(e => !e.type || e.type === 'item') as Extract<
    MenuEntry,
    { onSelect: () => void }
  >[];
  const [focus, setFocus] = React.useState(-1);

  React.useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    setPos({
      x: Math.max(4, Math.min(at.x, window.innerWidth - r.width - 4)),
      y: Math.max(4, Math.min(at.y, window.innerHeight - r.height - 4)),
    });
  }, [at]);

  React.useEffect(() => {
    const onDown = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onClose();
      } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const enabled = items.map((it, i) => (it.disabled ? -1 : i)).filter(i => i >= 0);
        if (enabled.length === 0) return;
        setFocus(f => {
          const cur = enabled.indexOf(f);
          const next =
            e.key === 'ArrowDown'
              ? enabled[(cur + 1) % enabled.length]
              : enabled[(cur - 1 + enabled.length) % enabled.length];
          return next;
        });
      } else if (e.key === 'Enter' && focus >= 0) {
        e.preventDefault();
        const it = items[focus];
        if (it && !it.disabled) {
          onClose();
          it.onSelect();
        }
      }
    };
    // capture: a Base UI menu underneath swallows bubbling pointer events
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('keydown', onKey, true);
    return () => {
      document.removeEventListener('pointerdown', onDown, true);
      document.removeEventListener('keydown', onKey, true);
    };
  }, [onClose, items, focus]);

  let itemIndex = -1;
  return createPortal(
    <div
      ref={ref}
      role="menu"
      className="fixed z-[100] min-w-52 max-w-80 rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-foreground/10"
      style={{ left: pos.x, top: pos.y }}
      onPointerDown={e => e.stopPropagation()}
      onContextMenu={e => e.preventDefault()}
    >
      {entries.map((e, i) => {
        if (e.type === 'sep') return <div key={i} className="-mx-1 my-1 h-px bg-border" />;
        if (e.type === 'label') {
          return (
            <div key={i} className="truncate px-1.5 py-1 text-xs font-medium text-muted-foreground">
              {e.label}
            </div>
          );
        }
        itemIndex += 1;
        const idx = itemIndex;
        const Icon = e.icon;
        return (
          <button
            key={i}
            type="button"
            role="menuitem"
            disabled={e.disabled}
            className={cn(
              'flex w-full cursor-default items-center gap-1.5 rounded-md px-1.5 py-1 text-left text-sm outline-hidden',
              e.destructive
                ? 'text-destructive hover:bg-destructive/10 hover:text-destructive'
                : 'hover:bg-accent hover:text-accent-foreground',
              idx === focus &&
                (e.destructive ? 'bg-destructive/10' : 'bg-accent text-accent-foreground'),
              e.disabled && 'pointer-events-none opacity-50'
            )}
            onMouseEnter={() => setFocus(idx)}
            onClick={ev => {
              ev.stopPropagation();
              onClose();
              e.onSelect();
            }}
          >
            {Icon ? <Icon className="size-4 shrink-0" /> : <span className="size-4 shrink-0" />}
            <span className="min-w-0 flex-1 truncate">{e.label}</span>
            {e.hint ? (
              <span className="ml-2 shrink-0 text-xs text-muted-foreground">{e.hint}</span>
            ) : null}
          </button>
        );
      })}
    </div>,
    document.body
  );
}

// -- helpers the builders share --

export function copyText(text: string, what = 'Copied') {
  navigator.clipboard
    .writeText(text)
    .then(() => toast(what))
    .catch(() => toast.error('Could not copy'));
}

/** `https://github.com/owner/repo` from any GitHub remote, or null. */
export function githubRepoUrl(remote?: string | null) {
  const m = /github\.com[/:]([^/]+)\/(.+?)(?:\.git)?\/?$/i.exec(remote ?? '');
  return m ? `https://github.com/${m[1]}/${m[2]}` : null;
}

/** Editors on this machine, fetched once per mount. */
export function useEditors() {
  const [rows, setRows] = React.useState<EditorRow[]>([]);
  React.useEffect(() => {
    editors()
      .then(setRows)
      .catch(() => setRows([]));
  }, []);
  return rows;
}

const joinPath = (root: string, rel: string) =>
  root.includes('\\') ? `${root}\\${rel.replace(/\//g, '\\')}` : `${root}/${rel}`;

/** "Reveal", "Open in default editor", "Open in <each editor>" for one path. */
function openEntries(abs: string, isDir: boolean, editorRows: EditorRow[]): MenuEntry[] {
  const fail = (e: unknown) => toast.error(String(e));
  return [
    {
      label: navigator.platform.startsWith('Mac')
        ? 'Reveal in Finder'
        : navigator.platform.startsWith('Win')
          ? 'Show in Explorer'
          : 'Show in file manager',
      icon: FolderOpenIcon,
      onSelect: () => revealPath(abs).catch(fail),
    },
    {
      label: isDir ? 'Open folder' : 'Open in default editor',
      icon: ExternalLinkIcon,
      onSelect: () => openPath(abs).catch(fail),
    },
    ...editorRows.map<MenuEntry>(ed => ({
      label: `Open in ${ed.label}`,
      icon: ExternalLinkIcon,
      onSelect: () => openPath(abs, ed.id).catch(fail),
    })),
  ];
}

// -- builders --

export type FileMenuCtx = {
  /** The repository root the paths are relative to. */
  root: string;
  editors: EditorRow[];
  busy: boolean;
  onDiscard: (paths: string[]) => void;
  onStage: (paths: string[]) => void;
  onUnstage: (paths: string[]) => void;
  onIgnore: (patterns: string[], what: string) => void;
  onOpenDiff: (path: string) => void;
};

/** Actions for a changed file, then for the folder it sits in. */
export function fileEntries(f: GitFile, ctx: FileMenuCtx): MenuEntry[] {
  const abs = joinPath(ctx.root, f.path);
  const ext = f.path.includes('.') ? f.path.slice(f.path.lastIndexOf('.')) : '';
  const dir = f.path.includes('/') ? f.path.slice(0, f.path.lastIndexOf('/')) : '';
  const name = f.path.slice(f.path.lastIndexOf('/') + 1);
  const gone = f.status === 'deleted';
  const entries: MenuEntry[] = [
    { label: 'View changes', icon: FileDiffIcon, onSelect: () => ctx.onOpenDiff(f.path) },
    f.staged && !f.untracked
      ? {
          label: 'Unstage',
          icon: MinusCircleIcon,
          disabled: ctx.busy,
          onSelect: () => ctx.onUnstage([f.path]),
        }
      : {
          label: 'Stage',
          icon: PlusCircleIcon,
          disabled: ctx.busy,
          onSelect: () => ctx.onStage([f.path]),
        },
    {
      label: 'Discard changes…',
      icon: UndoIcon,
      destructive: true,
      disabled: ctx.busy,
      onSelect: () => ctx.onDiscard([f.path]),
    },
    sep,
    {
      label: 'Ignore file (add to .gitignore)',
      icon: EyeOffIcon,
      disabled: ctx.busy,
      onSelect: () => ctx.onIgnore([f.path], name),
    },
    ...(ext && ext !== f.path
      ? [
          {
            label: `Ignore all ${ext} files`,
            icon: EyeOffIcon,
            disabled: ctx.busy,
            onSelect: () => ctx.onIgnore([`*${ext}`], `*${ext}`),
          } satisfies MenuEntry,
        ]
      : []),
    sep,
    { label: 'Copy relative path', icon: CopyIcon, onSelect: () => copyText(f.path) },
    { label: 'Copy absolute path', icon: ClipboardCopyIcon, onSelect: () => copyText(abs) },
    ...(gone ? [] : [sep, ...openEntries(abs, false, ctx.editors)]),
  ];
  if (dir) {
    entries.push(sep, { type: 'label', label: `Folder ${dir}/` });
    entries.push(...folderEntries(dir, ctx));
  }
  return entries;
}

/** Actions for a directory inside the repo (from a file's menu). */
export function folderEntries(dir: string, ctx: FileMenuCtx): MenuEntry[] {
  const abs = joinPath(ctx.root, dir);
  return [
    {
      label: 'Stage all in folder',
      icon: PlusCircleIcon,
      disabled: ctx.busy,
      onSelect: () => ctx.onStage([dir]),
    },
    {
      label: 'Discard all in folder…',
      icon: UndoIcon,
      destructive: true,
      disabled: ctx.busy,
      onSelect: () => ctx.onDiscard([dir]),
    },
    {
      label: 'Ignore folder',
      icon: EyeOffIcon,
      disabled: ctx.busy,
      onSelect: () => ctx.onIgnore([`${dir}/`], `${dir}/`),
    },
    { label: 'Copy folder path', icon: CopyIcon, onSelect: () => copyText(abs) },
    ...openEntries(abs, true, ctx.editors),
  ];
}

/** Actions for one of the project's folders (the folder picker). */
export function projectFolderEntries(
  folder: string,
  editorRows: EditorRow[],
  extra: { isRepo: boolean; onInitRepo: () => void; onManage: () => void }
): MenuEntry[] {
  return [
    ...openEntries(folder, true, editorRows),
    { label: 'Copy path', icon: CopyIcon, onSelect: () => copyText(folder) },
    sep,
    ...(extra.isRepo
      ? []
      : [
          {
            label: 'Initialize repository',
            icon: GitCommitHorizontalIcon,
            onSelect: extra.onInitRepo,
          } satisfies MenuEntry,
        ]),
    { label: 'Manage project folders…', icon: FolderOpenIcon, onSelect: extra.onManage },
  ];
}

export type BranchMenuCtx = {
  current: string | null;
  defaultBranch: string | null;
  remote: boolean;
  busy: boolean;
  /** Where the branch lives on GitHub, when the remote is GitHub. */
  githubUrl: string | null;
  upstream: boolean;
  behind: number;
  ahead: number;
  prUrl: string | null;
  onCheckout: (name: string) => void;
  onNewBranchFrom: (from: string) => void;
  onMerge: (name: string) => void;
  onRebase: (name: string) => void;
  onCompare: (name: string) => void;
  onRename: (name: string) => void;
  onDelete: (name: string) => void;
  onPush: () => void;
  onPull: () => void;
  onFetch: () => void;
  onPullRequest: () => void;
};

/** Actions for a local or remote branch row. */
export function branchEntries(name: string, ctx: BranchMenuCtx): MenuEntry[] {
  const isCurrent = !ctx.remote && name === ctx.current;
  const local = ctx.remote ? name.replace(/^[^/]+\//, '') : name;
  const entries: MenuEntry[] = [];
  if (!isCurrent) {
    entries.push({
      label: ctx.remote ? `Check out ${local}` : 'Checkout',
      icon: GitBranchIcon,
      disabled: ctx.busy,
      onSelect: () => ctx.onCheckout(local),
    });
  }
  entries.push({
    label: 'New branch from here…',
    icon: PlusIcon,
    onSelect: () => ctx.onNewBranchFrom(name),
  });
  if (ctx.current && !isCurrent) {
    entries.push(
      {
        label: `Merge into ${ctx.current}…`,
        icon: GitMergeIcon,
        disabled: ctx.busy,
        onSelect: () => ctx.onMerge(name),
      },
      {
        label: `Rebase ${ctx.current} onto this…`,
        icon: HistoryIcon,
        disabled: ctx.busy,
        onSelect: () => ctx.onRebase(name),
      },
      {
        label: `Compare with ${ctx.current}`,
        icon: GitCompareIcon,
        onSelect: () => ctx.onCompare(name),
      }
    );
  }
  if (isCurrent) {
    if (ctx.defaultBranch && ctx.defaultBranch !== name) {
      entries.push({
        label: `Update from ${ctx.defaultBranch}`,
        icon: GitMergeIcon,
        disabled: ctx.busy,
        onSelect: () => ctx.onMerge(ctx.defaultBranch!),
      });
    }
    entries.push(sep, {
      label: ctx.upstream ? `Push${ctx.ahead ? ` · ${ctx.ahead}` : ''}` : 'Publish branch',
      icon: UploadIcon,
      disabled: ctx.busy,
      onSelect: ctx.onPush,
    });
    if (ctx.upstream) {
      entries.push({
        label: `Pull${ctx.behind ? ` · ${ctx.behind}` : ''}`,
        icon: ArrowDownToLineIcon,
        disabled: ctx.busy,
        onSelect: ctx.onPull,
      });
    }
    entries.push({
      label: 'Fetch origin',
      icon: ArrowUpFromLineIcon,
      disabled: ctx.busy,
      onSelect: ctx.onFetch,
    });
    if (ctx.prUrl) {
      entries.push({
        label: 'Create pull request',
        icon: GitPullRequestIcon,
        onSelect: ctx.onPullRequest,
      });
    }
  }
  entries.push(sep, { label: 'Copy branch name', icon: CopyIcon, onSelect: () => copyText(name) });
  if (ctx.githubUrl) {
    const url = `${ctx.githubUrl}/tree/${encodeURIComponent(local)}`;
    entries.push({
      label: 'View on GitHub',
      icon: ExternalLinkIcon,
      onSelect: () => void openUrl(url).catch(e => toast.error(String(e))),
    });
  }
  if (!ctx.remote) {
    entries.push(
      sep,
      { label: 'Rename…', icon: PencilIcon, onSelect: () => ctx.onRename(name) },
      {
        label: 'Delete…',
        icon: Trash2Icon,
        destructive: true,
        disabled: ctx.busy || (isCurrent && !ctx.defaultBranch),
        onSelect: () => ctx.onDelete(name),
      }
    );
  }
  return entries;
}

export type CommitMenuCtx = {
  /** The newest commit - the only one that can be amended. */
  isHead: boolean;
  onBranch: boolean;
  hasOtherBranches: boolean;
  busy: boolean;
  githubUrl: string | null;
  onRevert: (sha: string) => void;
  onReset: (sha: string) => void;
  onCheckout: (sha: string) => void;
  onCherryPick: (sha: string) => void;
  onBranchFrom: (sha: string) => void;
  onTag: (sha: string) => void;
  onAmend: () => void;
};

/** Actions for a commit in History. */
export function commitEntries(
  c: { hash: string; short: string; subject: string },
  ctx: CommitMenuCtx
): MenuEntry[] {
  const entries: MenuEntry[] = [
    {
      label: 'Revert changes in commit',
      icon: RotateCcwIcon,
      disabled: ctx.busy,
      onSelect: () => ctx.onRevert(c.hash),
    },
    {
      label: 'Reset to this commit…',
      icon: UndoIcon,
      disabled: ctx.busy || !ctx.onBranch,
      onSelect: () => ctx.onReset(c.hash),
    },
    {
      label: 'Checkout commit',
      icon: GitCommitHorizontalIcon,
      disabled: ctx.busy,
      hint: 'detached',
      onSelect: () => ctx.onCheckout(c.hash),
    },
    {
      label: 'Cherry-pick to branch…',
      icon: GitBranchIcon,
      disabled: ctx.busy || !ctx.hasOtherBranches,
      onSelect: () => ctx.onCherryPick(c.hash),
    },
    sep,
    {
      label: 'Create branch from commit…',
      icon: PlusIcon,
      onSelect: () => ctx.onBranchFrom(c.hash),
    },
    { label: 'Create tag…', icon: TagIcon, onSelect: () => ctx.onTag(c.hash) },
  ];
  if (ctx.isHead && ctx.onBranch) {
    entries.push({
      label: 'Amend last commit…',
      icon: PencilIcon,
      disabled: ctx.busy,
      onSelect: ctx.onAmend,
    });
  }
  entries.push(sep, { label: 'Copy SHA', icon: CopyIcon, onSelect: () => copyText(c.hash) });
  if (ctx.githubUrl) {
    const url = `${ctx.githubUrl}/commit/${c.hash}`;
    entries.push({
      label: 'View on GitHub',
      icon: ExternalLinkIcon,
      onSelect: () => void openUrl(url).catch(e => toast.error(String(e))),
    });
  }
  return entries;
}
