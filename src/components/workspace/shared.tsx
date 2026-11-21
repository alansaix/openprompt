// Source badges, git status marks, and the shared select style.
import { createContext, useContext, type ReactNode } from 'react';
import { CheckIcon } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { cn } from '@/lib/utils';
import type { GitFile } from '@/store';

const BADGE_TONES = {
  ok: 'border-emerald-500/30 bg-emerald-500/10 text-emerald-700! dark:text-emerald-400!',
  warn: 'border-amber-500/30 bg-amber-500/10 text-amber-700! dark:text-amber-400!',
  idle: 'text-muted-foreground!',
  off: 'border-dashed text-muted-foreground!',
};

export type BadgeTone = keyof typeof BADGE_TONES;

/**
 * A state in a list. The `!` holds each colour when a menu row is hovered,
 * which otherwise repaints everything inside it in one colour.
 */
export const StatusBadge = ({ tone, children }: { tone: BadgeTone; children: ReactNode }) => (
  <Badge variant="outline" className={cn('h-5 px-1.5 font-normal', BADGE_TONES[tone])}>
    {children}
  </Badge>
);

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

/**
 * Every tool capture reads, by the source id its prompts carry, in the order
 * the app lists them (`CAPTURE_TOOLS` in settings.rs). One id covers a tool's
 * app and its CLI: `claude` is Claude Desktop and Claude Code.
 */
export const CAPTURE_SOURCES = [
  'claude',
  'cursor',
  'antigravity',
  'codex',
  'vscode',
  'copilot',
] as const;
export type CaptureSource = (typeof CAPTURE_SOURCES)[number];
export type SourceFilter = 'all' | CaptureSource;
export type DateSort = 'newest' | 'oldest';

/** Horizontal toolbar row - matches Changes / Prompts filter bars. */
export const paneToolbarClass =
  'flex shrink-0 flex-nowrap items-center gap-2 overflow-x-auto overscroll-x-contain border-b px-3 py-2 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden';

/** Settings / profile / project context - same scale as workspace UI. */
export const settingsPageClass = 'mx-auto flex w-full max-w-3xl flex-col gap-6 px-4 py-8 md:px-8';

/**
 * Settings draws each section as a card; the project panes that share
 * SettingsSection keep it flat. SettingsView provides `true`.
 */
export const SettingsCards = createContext(false);

/**
 * One settings block: a title, a line of explanation, then the controls. In
 * Settings it is a card: the title sits above it, or - with no controls but an
 * `action` - beside the action in a one-row card. `flush` drops the padding
 * for a list of SettingsRows; `tone="danger"` marks what can't be undone.
 */
export function SettingsSection({
  title,
  description,
  action,
  children,
  flush,
  tone,
}: {
  title: ReactNode;
  description?: ReactNode;
  action?: ReactNode;
  children?: ReactNode;
  flush?: boolean;
  tone?: 'danger';
}) {
  const cards = useContext(SettingsCards);
  const danger = tone === 'danger';
  const heading = (
    <div className="min-w-0">
      <h2 className={cn('text-sm font-medium leading-snug', danger && 'text-destructive')}>
        {title}
      </h2>
      {description ? (
        <div
          className={cn(
            'mt-1 leading-relaxed text-muted-foreground',
            cards ? 'text-[13px]' : 'text-sm'
          )}
        >
          {description}
        </div>
      ) : null}
    </div>
  );
  const side = action ? <div className="shrink-0">{action}</div> : null;
  if (!cards) {
    return (
      <section className="flex flex-col gap-3">
        <div className="flex items-start justify-between gap-3">
          {heading}
          {side}
        </div>
        {children}
      </section>
    );
  }
  const card = cn(
    'rounded-xl border bg-card text-card-foreground',
    danger && 'border-destructive/30'
  );
  if (!children) {
    return (
      <section className={cn(card, 'flex items-center justify-between gap-4 px-4 py-3')}>
        {heading}
        {side}
      </section>
    );
  }
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-end justify-between gap-3 px-1">
        {heading}
        {side}
      </div>
      <div className={cn(card, flush ? 'divide-y' : 'p-4')}>{children}</div>
    </section>
  );
}

/** One setting in a flush card: what it is on the left, its control on the right. */
export function SettingsRow({
  label,
  description,
  htmlFor,
  children,
}: {
  label: ReactNode;
  description?: ReactNode;
  /** The control's id, so clicking the label works it. */
  htmlFor?: string;
  children?: ReactNode;
}) {
  return (
    <div className="flex items-center justify-between gap-4 px-4 py-3">
      <div className="min-w-0">
        <label htmlFor={htmlFor} className="flex items-center gap-2 text-sm">
          {label}
        </label>
        {description ? (
          <p className="mt-0.5 text-[13px] leading-relaxed text-muted-foreground">{description}</p>
        ) : null}
      </div>
      {children ? <div className="shrink-0">{children}</div> : null}
    </div>
  );
}

/** A row of exclusive choices, one track instead of a grid of cards. */
export const settingsChoiceRowClass = 'grid gap-1 rounded-lg bg-muted/60 p-1';

/** In-card section headings - same size as card titles. */
export const settingsSectionTitleClass = 'text-base font-medium leading-snug';

export const settingsFieldLabelClass = 'text-sm font-normal';

export const settingsBodyTextClass = 'text-sm font-normal leading-relaxed text-muted-foreground';

/** Exclusive choice tile — Appearance theme, Notch size and edge. */
export function SettingsChoiceTile({
  active,
  icon,
  title,
  description,
  disabled,
  onClick,
}: {
  active: boolean;
  icon: ReactNode;
  title: string;
  description: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      disabled={disabled}
      aria-pressed={active}
      onClick={onClick}
      className={cn(
        'flex flex-col gap-1 rounded-md px-3 py-2 text-left outline-none hover:bg-background/80 focus-visible:ring-2 focus-visible:ring-ring/50',
        active && 'bg-background',
        disabled && 'pointer-events-none opacity-50'
      )}
    >
      <div className="flex w-full items-center justify-between">
        <div className="flex items-center gap-2 text-sm font-normal">
          {icon}
          {title}
        </div>
        {active && <CheckIcon className="size-4 text-primary" aria-hidden />}
      </div>
      <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{description}</p>
    </button>
  );
}

export const SOURCE_META: Record<
  string,
  {
    label: string;
    logo: string;
    invertDark?: boolean;
    /** Where the tool is used and still captured: its app, its extension, its CLI. */
    covers?: string;
  }
> = {
  claude: {
    label: 'Claude',
    logo: '/sources/claude.svg',
    covers: 'Claude Code in the terminal, an IDE or the desktop app, and Cowork',
  },
  cursor: {
    label: 'Cursor',
    logo: '/sources/cursor.svg',
    invertDark: true,
    covers: 'The editor’s agent, and cursor-agent in the terminal',
  },
  antigravity: {
    label: 'Antigravity',
    logo: '/sources/antigravity.svg',
    covers: 'The editor, the agent manager and its CLI',
  },
  codex: {
    label: 'Codex',
    logo: '/sources/codex.svg',
    invertDark: true,
    covers: 'Codex in the terminal, the IDE extension and the app',
  },
  vscode: {
    label: 'VS Code',
    logo: '/sources/vscode.svg',
    covers: 'Copilot Chat in VS Code and VS Code Insiders',
  },
  copilot: {
    label: 'Copilot CLI',
    logo: '/sources/copilot.svg',
    invertDark: true,
    covers: 'GitHub Copilot in the terminal',
  },
  // Not captured any more: prompts the app's own Agent Mode once recorded.
  agent: { label: 'Agent Mode', logo: '/logo-mark.png', invertDark: true },
};

export function sourceMeta(source: string): (typeof SOURCE_META)[string] {
  const key = source.trim().toLowerCase();
  return SOURCE_META[key] ?? { label: source || 'Unknown', logo: '' };
}

/** A capture source's own mark; an empty box of the same size when it has none. */
export function SourceLogo({ source, className }: { source: string; className?: string }) {
  const meta = sourceMeta(source);
  if (!meta.logo) return <span className={cn('size-4 shrink-0', className)} aria-hidden />;
  return (
    <img
      src={meta.logo}
      alt=""
      className={cn('size-4 shrink-0', meta.invertDark && 'dark:invert', className)}
    />
  );
}

export function folderBasename(path: string) {
  return path.split(/[/\\]/).filter(Boolean).pop() || path;
}

/**
 * Group prompt file changes by workspace folder when more than one is present.
 * `always` names the repository even when there is only one, so the files say
 * where they are and not only which of several.
 */
export function groupFileChanges<T extends { folder?: string | null }>(
  changes: T[],
  { always = false }: { always?: boolean } = {}
): { folder: string | null; label: string | null; items: T[] }[] {
  const keys = [...new Set(changes.map(c => c.folder || ''))];
  const named = keys.filter(Boolean).length;
  if (named < 2 && !(always && named > 0)) return [{ folder: null, label: null, items: changes }];
  return keys
    .slice()
    .sort()
    .map(folder => ({
      folder: folder || null,
      label: folder ? folderBasename(folder) : 'Other folder',
      items: changes.filter(c => (c.folder || '') === folder),
    }));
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
