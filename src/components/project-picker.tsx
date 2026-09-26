// GitHub Desktop–style project picker: toolbar trigger spans the sidebar
// column; opening it replaces the prompts/changes panel with the project list.

import * as React from 'react';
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
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { CreateProjectDialog, MAX_PROJECT_NAME_LEN } from '@/components/create-project-dialog';
import { exportProjectPrompts } from '@/lib/export-prompts';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import {
  BookOpenIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CirclePlusIcon,
  DownloadIcon,
  MoreHorizontalIcon,
  PauseIcon,
  PencilIcon,
  PlayIcon,
  SearchIcon,
  Settings2Icon,
  Trash2Icon,
} from 'lucide-react';
import { toast } from 'sonner';
import { PaneEmpty, paneToolbarClass } from '@/components/workspace/shared';
import { isActive, isLocked, type Project } from '@/store';

/** Resizable sidebar bounds (px). Current = min; default & max step up from there. */
export const SIDEBAR_WIDTH_MIN = 280;
export const SIDEBAR_WIDTH_DEFAULT = 320;
export const SIDEBAR_WIDTH_MAX = 380;
const SIDEBAR_WIDTH_STORAGE_KEY = 'openprompt.workspaceSidebarWidth';

/** Git tab's Changes / History column (px). Wider max: long paths live there. */
export const GIT_FILES_WIDTH_MIN = 220;
export const GIT_FILES_WIDTH_DEFAULT = SIDEBAR_WIDTH_DEFAULT;
export const GIT_FILES_WIDTH_MAX = 720;
const GIT_FILES_WIDTH_STORAGE_KEY = 'openprompt.gitFilesWidth';

/** Notes tab's note list (px). */
export const NOTES_LIST_WIDTH_MIN = 220;
export const NOTES_LIST_WIDTH_DEFAULT = SIDEBAR_WIDTH_DEFAULT;
export const NOTES_LIST_WIDTH_MAX = 560;
const NOTES_LIST_WIDTH_STORAGE_KEY = 'openprompt.notesListWidth';

/** What a list pane leaves for the detail beside it, however wide it is dragged. */
const PANE_DETAIL_MIN = 256;

type WidthBounds = { min: number; initial: number; max: number; storageKey: string };

const SIDEBAR_BOUNDS: WidthBounds = {
  min: SIDEBAR_WIDTH_MIN,
  initial: SIDEBAR_WIDTH_DEFAULT,
  max: SIDEBAR_WIDTH_MAX,
  storageKey: SIDEBAR_WIDTH_STORAGE_KEY,
};
const GIT_FILES_BOUNDS: WidthBounds = {
  min: GIT_FILES_WIDTH_MIN,
  initial: GIT_FILES_WIDTH_DEFAULT,
  max: GIT_FILES_WIDTH_MAX,
  storageKey: GIT_FILES_WIDTH_STORAGE_KEY,
};
const NOTES_LIST_BOUNDS: WidthBounds = {
  min: NOTES_LIST_WIDTH_MIN,
  initial: NOTES_LIST_WIDTH_DEFAULT,
  max: NOTES_LIST_WIDTH_MAX,
  storageKey: NOTES_LIST_WIDTH_STORAGE_KEY,
};

function clampWidth(px: number, b: WidthBounds) {
  return Math.min(b.max, Math.max(b.min, px));
}

function readWidth(b: WidthBounds): number {
  try {
    const raw = localStorage.getItem(b.storageKey);
    if (raw) {
      const n = parseInt(raw, 10);
      if (!Number.isNaN(n)) return clampWidth(n, b);
    }
  } catch {
    /* ignore */
  }
  return b.initial;
}

export function readSidebarWidth(): number {
  return readWidth(SIDEBAR_BOUNDS);
}

export function useWorkspaceSidebarWidth() {
  return useResizableWidth(SIDEBAR_BOUNDS);
}

/**
 * Width of the Git tab's file list, dragged from its right edge or from the
 * toolbar cell above it. `leftOf` is what sits to its left (the sidebar).
 */
export function useGitFilesWidth(leftOf: number) {
  return useResizableWidth(GIT_FILES_BOUNDS, usePaneRoom(leftOf));
}

/** Width of the Notes tab's note list, dragged from its right edge or the toolbar cell above it. */
export function useNotesListWidth(leftOf: number) {
  return useResizableWidth(NOTES_LIST_BOUNDS, usePaneRoom(leftOf));
}

/** Widest a list pane may be now, so the detail beside it keeps its minimum. */
function usePaneRoom(leftOf: number) {
  const [viewport, setViewport] = React.useState(() => window.innerWidth);
  React.useEffect(() => {
    const onResize = () => setViewport(window.innerWidth);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);
  return viewport - leftOf - PANE_DETAIL_MIN;
}

/**
 * A dragged width kept in localStorage. `room` caps it for the current window
 * without forgetting the stored width, which comes back when there is space.
 */
function useResizableWidth(bounds: WidthBounds, room = Infinity) {
  const [stored, setWidth] = React.useState(() => readWidth(bounds));
  const maxNow = Math.max(bounds.min, Math.min(bounds.max, room));
  const width = Math.min(stored, maxNow);

  React.useEffect(() => {
    try {
      localStorage.setItem(bounds.storageKey, String(stored));
    } catch {
      /* ignore */
    }
  }, [bounds.storageKey, stored]);

  const onResizePointerDown = React.useCallback(
    (e: React.PointerEvent) => {
      if (window.matchMedia('(max-width: 639px)').matches) return;
      e.preventDefault();
      const startX = e.clientX;
      const startW = width;
      const onMove = (ev: PointerEvent) => {
        setWidth(clampWidth(startW + ev.clientX - startX, { ...bounds, max: maxNow }));
      };
      const onUp = () => {
        document.removeEventListener('pointermove', onMove);
        document.removeEventListener('pointerup', onUp);
        document.body.style.cursor = '';
        document.body.style.userSelect = '';
      };
      document.body.style.cursor = 'col-resize';
      document.body.style.userSelect = 'none';
      document.addEventListener('pointermove', onMove);
      document.addEventListener('pointerup', onUp);
    },
    [width, maxNow, bounds]
  );

  return { width, onResizePointerDown };
}

/** Git toolbar segment bounds (px). */
export const TOOLBAR_GIT_SEGMENT_MIN = 88;
export const TOOLBAR_GIT_SEGMENT_DEFAULT = 128;
export const TOOLBAR_GIT_SEGMENT_MAX = 280;

/** Push / PR needs more room for “Create Pull Request”. */
export const TOOLBAR_ACTION_SEGMENT_MIN = 160;
export const TOOLBAR_ACTION_SEGMENT_DEFAULT = 240;
export const TOOLBAR_ACTION_SEGMENT_MAX = 360;

const TOOLBAR_BRANCH_KEY = 'openprompt.toolbarBranchWidth';
const TOOLBAR_FETCH_KEY = 'openprompt.toolbarFetchWidth';
const TOOLBAR_FOLDER_KEY = 'openprompt.toolbarFolderWidth';
const TOOLBAR_ACTION_KEY = 'openprompt.toolbarActionWidth';

function readStoredSegment(key: string, min: number, defaultPx: number, max: number): number {
  try {
    const raw = localStorage.getItem(key);
    if (raw) {
      const n = parseInt(raw, 10);
      if (!Number.isNaN(n)) return Math.min(max, Math.max(min, n));
    }
  } catch {
    /* ignore */
  }
  return defaultPx;
}

function makeSegmentResizeHandler(
  getWidth: () => number,
  setWidth: (n: number) => void,
  min: number,
  max: number
) {
  return (e: React.PointerEvent) => {
    if (window.matchMedia('(max-width: 639px)').matches) return;
    e.preventDefault();
    e.stopPropagation();
    const startX = e.clientX;
    const startW = getWidth();
    const onMove = (ev: PointerEvent) => {
      setWidth(Math.min(max, Math.max(min, startW + ev.clientX - startX)));
    };
    const onUp = () => {
      document.removeEventListener('pointermove', onMove);
      document.removeEventListener('pointerup', onUp);
      document.body.style.cursor = '';
      document.body.style.userSelect = '';
    };
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
    document.addEventListener('pointermove', onMove);
    document.addEventListener('pointerup', onUp);
  };
}

export function useToolbarGitSegmentWidths() {
  const [branchWidth, setBranchWidth] = React.useState(() =>
    readStoredSegment(
      TOOLBAR_BRANCH_KEY,
      TOOLBAR_GIT_SEGMENT_MIN,
      TOOLBAR_GIT_SEGMENT_DEFAULT,
      TOOLBAR_GIT_SEGMENT_MAX
    )
  );
  const [fetchWidth, setFetchWidth] = React.useState(() =>
    readStoredSegment(
      TOOLBAR_FETCH_KEY,
      TOOLBAR_GIT_SEGMENT_MIN,
      TOOLBAR_GIT_SEGMENT_DEFAULT,
      TOOLBAR_GIT_SEGMENT_MAX
    )
  );
  const [folderWidth, setFolderWidth] = React.useState(() =>
    readStoredSegment(
      TOOLBAR_FOLDER_KEY,
      TOOLBAR_GIT_SEGMENT_MIN,
      TOOLBAR_GIT_SEGMENT_DEFAULT,
      TOOLBAR_GIT_SEGMENT_MAX
    )
  );
  const [actionWidth, setActionWidth] = React.useState(() =>
    readStoredSegment(
      TOOLBAR_ACTION_KEY,
      TOOLBAR_ACTION_SEGMENT_MIN,
      TOOLBAR_ACTION_SEGMENT_DEFAULT,
      TOOLBAR_ACTION_SEGMENT_MAX
    )
  );

  React.useEffect(() => {
    try {
      localStorage.setItem(TOOLBAR_BRANCH_KEY, String(branchWidth));
    } catch {
      /* ignore */
    }
  }, [branchWidth]);

  React.useEffect(() => {
    try {
      localStorage.setItem(TOOLBAR_FETCH_KEY, String(fetchWidth));
    } catch {
      /* ignore */
    }
  }, [fetchWidth]);

  React.useEffect(() => {
    try {
      localStorage.setItem(TOOLBAR_FOLDER_KEY, String(folderWidth));
    } catch {
      /* ignore */
    }
  }, [folderWidth]);

  React.useEffect(() => {
    try {
      localStorage.setItem(TOOLBAR_ACTION_KEY, String(actionWidth));
    } catch {
      /* ignore */
    }
  }, [actionWidth]);

  return {
    branchWidth,
    fetchWidth,
    folderWidth,
    actionWidth,
    onBranchResize: makeSegmentResizeHandler(
      () => branchWidth,
      setBranchWidth,
      TOOLBAR_GIT_SEGMENT_MIN,
      TOOLBAR_GIT_SEGMENT_MAX
    ),
    onFetchResize: makeSegmentResizeHandler(
      () => fetchWidth,
      setFetchWidth,
      TOOLBAR_GIT_SEGMENT_MIN,
      TOOLBAR_GIT_SEGMENT_MAX
    ),
    onFolderResize: makeSegmentResizeHandler(
      () => folderWidth,
      setFolderWidth,
      TOOLBAR_GIT_SEGMENT_MIN,
      TOOLBAR_GIT_SEGMENT_MAX
    ),
    onActionResize: makeSegmentResizeHandler(
      () => actionWidth,
      setActionWidth,
      TOOLBAR_ACTION_SEGMENT_MIN,
      TOOLBAR_ACTION_SEGMENT_MAX
    ),
  };
}

/** Fixed-width git toolbar cell with drag handle on the right edge (sm+). */
export function ResizableToolbarSegment({
  segmentWidth,
  onResizePointerDown,
  children,
  className = '',
}: {
  segmentWidth: number;
  onResizePointerDown: (e: React.PointerEvent) => void;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <div
      className={`relative shrink-0 border-r bg-card max-sm:w-[7.5rem] max-sm:min-w-[7.5rem] sm:min-w-[var(--toolbar-segment-width)] sm:w-[var(--toolbar-segment-width)] ${className}`}
      style={
        {
          '--toolbar-segment-width': `${segmentWidth}px`,
        } as React.CSSProperties
      }
    >
      <div className="h-full w-full overflow-hidden">{children}</div>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize section"
        title="Drag to resize"
        className="absolute top-0 -right-1 z-20 hidden h-full w-2 cursor-col-resize touch-none sm:block hover:bg-primary/25 active:bg-primary/40"
        onPointerDown={onResizePointerDown}
      />
    </div>
  );
}

/** Mobile-only fallback when sidebar width is not applied. */
export const WORKSPACE_SIDEBAR_MOBILE = 'w-full min-w-0 shrink-0';

/** @deprecated use pixel width via useWorkspaceSidebarWidth */
export const WORKSPACE_SIDEBAR = 'w-full min-w-0 shrink-0 sm:w-[15rem] md:w-[16rem] lg:w-[17.5rem]';

/** @deprecated use pixel width for project toolbar cell on sm+ */
export const WORKSPACE_SIDEBAR_TOOLBAR =
  'w-[9.5rem] min-w-[9.5rem] shrink-0 sm:w-[15rem] md:w-[16rem] lg:w-[17.5rem]';

/** Narrower header cells (branch, fetch, push/PR). */
export const TOOLBAR_SEGMENT = 'w-[7.5rem] min-w-[7.5rem] shrink-0 sm:w-[8.5rem] md:w-[9.5rem]';

export function ToolbarSegmentCell({
  children,
  className = '',
  active = false,
  onClick,
  disabled,
  title,
  width = 'sidebar',
  pixelWidth,
  segmentPixelWidth,
}: {
  children: React.ReactNode;
  className?: string;
  active?: boolean;
  onClick?: () => void;
  disabled?: boolean;
  title?: string;
  /** sidebar = project column; segment = branch/fetch/push */
  width?: 'sidebar' | 'segment';
  /** When set, overrides Tailwind width for the project column (sm+). */
  pixelWidth?: number;
  /** When set with width=segment, uses pixel width instead of TOOLBAR_SEGMENT. */
  segmentPixelWidth?: number;
}) {
  const w = width === 'segment' ? TOOLBAR_SEGMENT : WORKSPACE_SIDEBAR_TOOLBAR;
  const style =
    pixelWidth != null && width === 'sidebar'
      ? ({ '--project-cell-width': `${pixelWidth}px` } as React.CSSProperties)
      : segmentPixelWidth != null && width === 'segment'
        ? ({ width: '100%', minWidth: 0 } as React.CSSProperties)
        : undefined;
  const sidebarCls =
    pixelWidth != null && width === 'sidebar'
      ? 'h-full w-full min-w-0 shrink-0 border-r text-left outline-none transition-colors sm:w-[var(--project-cell-width)] sm:min-w-[var(--project-cell-width)] '
      : segmentPixelWidth != null && width === 'segment'
        ? 'h-full w-full min-w-0 overflow-hidden border-r-0 text-left outline-none transition-colors '
        : `${w} border-r text-left outline-none transition-colors `;
  const cls =
    sidebarCls +
    (active ? 'bg-row-selected ' : onClick ? 'hover:bg-muted/80 ' : '') +
    (disabled ? 'pointer-events-none opacity-50 ' : '') +
    className;

  if (onClick !== undefined) {
    return (
      <button
        type="button"
        className={cls}
        style={style}
        onClick={onClick}
        disabled={disabled}
        title={title}
      >
        {children}
      </button>
    );
  }
  return (
    <div className={cls} style={style} title={title}>
      {children}
    </div>
  );
}

/** Full-height top-bar cell - same chrome as the project picker and git segments. */
export const topBarCellClass =
  'h-full shrink-0 border-r bg-card text-left outline-none transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-50';

export function ToolbarSegment({
  label,
  children,
  className = '',
  active = false,
  compact = false,
}: {
  label: string;
  children: React.ReactNode;
  className?: string;
  active?: boolean;
  /** One line, caption for screen readers only - for segments sharing a bar. */
  compact?: boolean;
}) {
  return (
    <div
      className={
        'flex min-w-0 overflow-hidden px-2 text-left transition-colors sm:px-3 ' +
        (compact ? 'min-h-10 ' : 'min-h-11 sm:min-h-12 ') +
        (compact ? 'items-center ' : 'flex-col justify-center gap-0.5 py-2 sm:py-2.5 ') +
        (active ? 'bg-row-selected' : 'hover:bg-muted/80') +
        ' ' +
        className
      }
    >
      <span
        className={
          compact
            ? 'sr-only'
            : 'truncate whitespace-nowrap text-[11px] leading-tight text-muted-foreground sm:text-xs'
        }
      >
        {label}
      </span>
      <span
        className={
          'flex min-w-0 items-center gap-1.5 whitespace-nowrap text-xs font-medium sm:gap-2 sm:text-sm' +
          // one row, so the content has to fill it or trailing actions bunch up left
          (compact ? ' flex-1' : '')
        }
      >
        {children}
      </span>
    </div>
  );
}

type ProjectPickerProps = {
  projects: Project[];
  selectedId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onSelect: (id: string) => void;
  onCreate: (name: string, folders: string[]) => void;
  onToggleActive: (id: string, active: boolean) => void;
  onDelete: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onOpenContext: (id: string) => void;
  sidebarWidthPx?: number;
};

function useProjectPickerState({
  projects,
  selectedId,
  open,
  onOpenChange,
  onSelect,
  onCreate,
  onToggleActive,
  onDelete,
  onRename,
  onOpenContext,
}: ProjectPickerProps) {
  const [filter, setFilter] = React.useState('');
  const [createOpen, setCreateOpen] = React.useState(false);
  const [pendingDelete, setPendingDelete] = React.useState<Project | null>(null);
  const [renaming, setRenaming] = React.useState<{
    id: string;
    name: string;
    original: string;
  } | null>(null);

  const current = projects.find(p => p.id === selectedId);
  const q = filter.trim().toLowerCase();
  const shown = q ? projects.filter(p => p.name.toLowerCase().includes(q)) : projects;

  React.useEffect(() => {
    if (!open) setFilter('');
  }, [open]);

  const commitRename = () => {
    if (!renaming) return;
    const next = renaming.name.trim();
    if (next && next !== renaming.original) onRename(renaming.id, next);
    setRenaming(null);
  };

  const pick = (id: string) => {
    onSelect(id);
    onOpenChange(false);
  };

  return {
    current,
    filter,
    setFilter,
    createOpen,
    setCreateOpen,
    pendingDelete,
    setPendingDelete,
    renaming,
    setRenaming,
    shown,
    q,
    commitRename,
    pick,
    onCreate,
    onToggleActive,
    onDelete,
    onOpenContext,
    onOpenChange,
    selectedId,
    projects,
  };
}

/** Top-left segment - same width as the sidebar column. */
export function ProjectPickerTrigger({
  projects,
  selectedId,
  open,
  onOpenChange,
  onSelect,
  onCreate,
  onToggleActive,
  onDelete,
  onRename,
  onOpenContext,
  sidebarWidthPx,
}: ProjectPickerProps) {
  const { current } = useProjectPickerState({
    projects,
    selectedId,
    open,
    onOpenChange,
    onSelect,
    onCreate,
    onToggleActive,
    onDelete,
    onRename,
    onOpenContext,
  });

  return (
    <ToolbarSegmentCell
      active={open}
      pixelWidth={sidebarWidthPx}
      className="!border-r-0 bg-sidebar text-sidebar-foreground hover:bg-sidebar"
    >
      <div className="flex h-10 w-full items-center gap-0.5 px-2">
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-1 py-1 text-left outline-none hover:bg-sidebar-accent/70"
          onClick={() => onOpenChange(!open)}
        >
          <BookOpenIcon className="size-4 shrink-0 opacity-70" />
          <span className="min-w-0 flex-1 truncate text-sm">
            {current?.name ?? 'Select project'}
          </span>
          {open ? (
            <ChevronUpIcon className="size-3.5 shrink-0 opacity-50" />
          ) : (
            <ChevronDownIcon className="size-3.5 shrink-0 opacity-50" />
          )}
        </button>
        <button
          type="button"
          title="Filter projects"
          className="flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-sidebar-accent hover:text-foreground"
          onClick={() => onOpenChange(true)}
        >
          <SearchIcon className="size-4" />
          <span className="sr-only">Filter projects</span>
        </button>
        {current ? (
          <button
            type="button"
            title="Project settings"
            className="flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-sidebar-accent hover:text-foreground"
            onClick={() => {
              onOpenChange(false);
              onOpenContext(current.id);
            }}
          >
            <Settings2Icon className="size-4" />
            <span className="sr-only">Project settings</span>
          </button>
        ) : null}
      </div>
    </ToolbarSegmentCell>
  );
}

/** Replaces prompts/changes/history in the left column when open. */
export function ProjectListPanel({
  projects,
  selectedId,
  open,
  onOpenChange,
  onSelect,
  onCreate,
  onToggleActive,
  onDelete,
  onRename,
  onOpenContext,
}: ProjectPickerProps) {
  const s = useProjectPickerState({
    projects,
    selectedId,
    open,
    onOpenChange,
    onSelect,
    onCreate,
    onToggleActive,
    onDelete,
    onRename,
    onOpenContext,
  });
  const rules = useTeamRules();

  if (!open) return null;

  return (
    <>
      <div className="flex min-h-0 flex-1 flex-col bg-sidebar text-sidebar-foreground">
        <div className={paneToolbarClass}>
          <div className="relative min-w-0 flex-1">
            <SearchIcon className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              className="h-9 pl-9 text-sm font-normal"
              placeholder="Filter"
              autoFocus
              value={s.filter}
              onChange={e => s.setFilter(e.target.value)}
            />
          </div>
          <Button
            size="sm"
            className="h-9 shrink-0 gap-1.5 px-2.5 text-sm font-normal"
            onClick={() => s.setCreateOpen(true)}
          >
            <CirclePlusIcon className="size-4" />
            Add
          </Button>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto py-1">
          {s.shown.length === 0 ? (
            <PaneEmpty
              title={s.projects.length === 0 ? 'No projects yet' : 'No matching projects'}
              description={
                s.projects.length === 0
                  ? 'Create a project to start capturing prompts and running agents.'
                  : 'Try a different name or clear the filter.'
              }
            />
          ) : (
            <>
              <p className="px-3 py-2 text-xs font-medium text-muted-foreground sm:text-sm">
                {s.q ? 'Matching' : 'Recent'}
              </p>
              {s.shown.map(p => (
                <div key={p.id} className="group relative flex items-center pr-1">
                  {s.renaming?.id === p.id ? (
                    <div className="flex flex-1 items-center gap-2 px-3 py-2">
                      <Input
                        autoFocus
                        className="h-9 text-sm font-normal"
                        value={s.renaming.name}
                        maxLength={MAX_PROJECT_NAME_LEN}
                        onChange={e => s.setRenaming({ ...s.renaming!, name: e.target.value })}
                        onBlur={s.commitRename}
                        onKeyDown={e => {
                          if (e.key === 'Enter') s.commitRename();
                          if (e.key === 'Escape') s.setRenaming(null);
                        }}
                      />
                    </div>
                  ) : (
                    <>
                      <button
                        type="button"
                        className={
                          'flex min-w-0 flex-1 items-center gap-2 py-2 pr-9 pl-3 text-left text-sm ' +
                          (p.id === s.selectedId ? 'bg-row-selected' : 'hover:bg-muted/80')
                        }
                        onClick={() => s.pick(p.id)}
                      >
                        <BookOpenIcon
                          className={
                            isLocked(p)
                              ? 'size-4 shrink-0 text-destructive'
                              : 'size-4 shrink-0 opacity-60'
                          }
                          aria-label={isLocked(p) ? 'Locked' : undefined}
                        />
                        <span className="min-w-0 flex-1 truncate font-normal leading-relaxed">
                          {p.name}
                        </span>
                        {!isLocked(p) && !isActive(p) && (
                          <span
                            className="size-2 shrink-0 rounded-full border border-muted-foreground/50"
                            title="Monitoring paused"
                          />
                        )}
                        {p.id === s.selectedId && (
                          <ChevronUpIcon className="size-4 shrink-0 text-muted-foreground" />
                        )}
                      </button>
                      <DropdownMenu>
                        <DropdownMenuTrigger
                          render={
                            <button
                              type="button"
                              className="absolute top-1/2 right-1 flex size-7 -translate-y-1/2 items-center justify-center rounded opacity-0 transition-opacity group-hover:opacity-100 hover:bg-muted"
                            />
                          }
                        >
                          <MoreHorizontalIcon className="size-4" />
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end" className="w-44" finalFocus={false}>
                          <DropdownMenuItem
                            onClick={() =>
                              s.setRenaming({ id: p.id, name: p.name, original: p.name })
                            }
                          >
                            <PencilIcon />
                            Rename
                          </DropdownMenuItem>
                          <DropdownMenuItem
                            // resuming is always allowed; a team can keep monitoring on
                            disabled={isLocked(p) || (isActive(p) && !rules.can('pauseProjects'))}
                            title={
                              isActive(p) && !rules.can('pauseProjects')
                                ? LOCKED_BY_TEAM
                                : undefined
                            }
                            onClick={() => s.onToggleActive(p.id, !isActive(p))}
                          >
                            {isActive(p) ? <PauseIcon /> : <PlayIcon />}
                            {isActive(p) ? 'Pause monitoring' : 'Resume monitoring'}
                          </DropdownMenuItem>
                          {rules.can('exportPrompts') && (
                            <DropdownMenuSub>
                              <DropdownMenuSubTrigger>
                                <DownloadIcon />
                                Export prompts
                              </DropdownMenuSubTrigger>
                              <DropdownMenuSubContent>
                                <DropdownMenuItem
                                  onClick={() => {
                                    void exportProjectPrompts(p, 'md')
                                      .then(() => toast('Exported as Markdown'))
                                      .catch(e => toast.error(String(e)));
                                  }}
                                >
                                  Markdown (.md)
                                </DropdownMenuItem>
                                <DropdownMenuItem
                                  onClick={() => {
                                    void exportProjectPrompts(p, 'txt')
                                      .then(() => toast('Exported as text'))
                                      .catch(e => toast.error(String(e)));
                                  }}
                                >
                                  Text (.txt)
                                </DropdownMenuItem>
                              </DropdownMenuSubContent>
                            </DropdownMenuSub>
                          )}
                          {rules.can('deleteProjects') && (
                            <>
                              <DropdownMenuSeparator />
                              <DropdownMenuItem
                                variant="destructive"
                                onClick={() => s.setPendingDelete(p)}
                              >
                                <Trash2Icon />
                                Delete
                              </DropdownMenuItem>
                            </>
                          )}
                        </DropdownMenuContent>
                      </DropdownMenu>
                    </>
                  )}
                </div>
              ))}
            </>
          )}
        </div>
      </div>

      <CreateProjectDialog
        open={s.createOpen}
        onOpenChange={s.setCreateOpen}
        onCreate={s.onCreate}
      />

      <AlertDialog
        open={s.pendingDelete !== null}
        onOpenChange={v => {
          if (!v) s.setPendingDelete(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete project?</AlertDialogTitle>
            <AlertDialogDescription>
              This will permanently delete{' '}
              <span className="font-medium text-foreground">{s.pendingDelete?.name}</span> and all
              of its prompts. This action cannot be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              variant="destructive"
              onClick={() => {
                if (s.pendingDelete) s.onDelete(s.pendingDelete.id);
                s.setPendingDelete(null);
              }}
            >
              Delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

/** @deprecated Use ProjectPickerTrigger + ProjectListPanel */
export function ProjectPicker(props: ProjectPickerProps) {
  return (
    <>
      <ProjectPickerTrigger {...props} />
      <ProjectListPanel {...props} />
    </>
  );
}
