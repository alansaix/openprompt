// Source badges, git status marks, and the shared select style.
import type { ReactNode } from 'react';
import type { GitFile } from '@/store';

/** Sidebar empty state - same centered title + copy as the Git changes pane. */
export function PaneEmpty({
  title,
  description,
  children,
}: {
  title: string;
  description?: string;
  children?: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center gap-3 px-6 py-16 text-center">
      <p className="text-sm font-medium">{title}</p>
      {description ? <p className="max-w-xs text-sm text-muted-foreground">{description}</p> : null}
      {children}
    </div>
  );
}

export type SourceFilter =
  'all' | 'claude' | 'cursor' | 'antigravity' | 'codex' | 'vscode' | 'agent';
export type DateSort = 'newest' | 'oldest';

export const selectClass =
  'h-9 shrink-0 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

/** Horizontal toolbar row - matches Changes / Prompts filter bars. */
export const paneToolbarClass =
  'flex shrink-0 flex-nowrap items-center gap-2 overflow-x-auto overscroll-x-contain border-b px-3 py-2 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden';

/** Settings / profile / project context - same scale as workspace UI. */
export const settingsPageClass =
  'mx-auto flex w-full max-w-5xl flex-col gap-4 px-4 py-4 md:gap-5 md:py-5 lg:px-6';

export const settingsCardTitleClass = 'text-base font-medium leading-snug';

export const settingsCardDescriptionClass = 'text-sm leading-relaxed text-muted-foreground';

/** In-card section headings - same size as card titles. */
export const settingsSectionTitleClass = 'text-base font-medium leading-snug';

export const settingsFieldLabelClass = 'text-sm font-normal';

export const settingsBodyTextClass = 'text-sm font-normal leading-relaxed text-muted-foreground';

export const SOURCE_META: Record<string, { label: string; logo: string; invertDark?: boolean }> = {
  claude: { label: 'Claude', logo: '/sources/claude.svg' },
  cursor: { label: 'Cursor', logo: '/sources/cursor.svg', invertDark: true },
  antigravity: { label: 'Antigravity', logo: '/sources/antigravity.svg' },
  codex: { label: 'Codex', logo: '/sources/codex.svg', invertDark: true },
  vscode: { label: 'VS Code', logo: '/sources/vscode.svg' },
  agent: { label: 'Agent Mode', logo: '' },
};

export function sourceMeta(source: string) {
  const key = source.trim().toLowerCase();
  return SOURCE_META[key] ?? { label: source || 'Unknown', logo: '' };
}

/**
 * Sidebar row box. A transparent border is always on so hover fill and the
 * selected outline swap in place instead of changing the item's size.
 */
export const sidebarItemClass =
  'flex w-full items-center gap-2 rounded-md border border-transparent px-2 py-1.5 text-left text-sm hover:bg-sidebar-accent/60';

export const STATUS_MARK: Record<
  GitFile['status'],
  { mark: string; className: string; label: string }
> = {
  added: { mark: 'A', className: 'text-gh-added', label: 'Added' },
  modified: { mark: 'M', className: 'text-gh-modified', label: 'Modified' },
  deleted: { mark: 'D', className: 'text-gh-deleted', label: 'Deleted' },
  renamed: { mark: 'R', className: 'text-gh-accent', label: 'Renamed' },
};
