// The prompts side of the workspace: the captured list, its filters, and the
// per-prompt selection the diff pane follows.

import { toast } from 'sonner';
import * as React from 'react';
import {
  ChevronDownIcon,
  CheckIcon,
  CopyIcon,
  FileDiffIcon,
  GitBranchIcon,
  RefreshCwIcon,
  FolderPlusIcon,
  StarIcon,
  WaypointsIcon,
} from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from '@/components/ui/empty';
import { Input } from '@/components/ui/input';
import { type Prompt } from '@/store';
import {
  paneToolbarClass,
  sourceMeta,
  type DateSort,
  type SourceFilter,
} from '@/components/workspace/shared';

const SOURCE_LABELS: Record<SourceFilter, string> = {
  all: 'All sources',
  claude: 'Claude',
  cursor: 'Cursor',
  antigravity: 'Antigravity',
  codex: 'Codex',
  agent: 'Agent Mode',
};

const SOURCE_OPTIONS: SourceFilter[] = ['all', 'claude', 'cursor', 'antigravity', 'codex', 'agent'];

const SORT_LABELS: Record<DateSort, string> = {
  newest: 'Newest',
  oldest: 'Oldest',
};

const SORT_OPTIONS: DateSort[] = ['newest', 'oldest'];

function FilterDropdown<T extends string>({
  value,
  options,
  labels,
  onChange,
  ariaLabel,
  renderOptionIcon,
}: {
  value: T;
  options: T[];
  labels: Record<T, string>;
  onChange: (v: T) => void;
  ariaLabel: string;
  renderOptionIcon?: (option: T) => React.ReactNode;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            variant="outline"
            className="h-9 shrink-0 gap-1.5 px-2.5 text-sm font-normal"
            aria-label={ariaLabel}
          />
        }
      >
        {labels[value]}
        <ChevronDownIcon className="size-3.5 shrink-0 opacity-50" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-44">
        {options.map(option => (
          <DropdownMenuItem
            key={option}
            className="flex items-center justify-between"
            onClick={() => onChange(option)}
          >
            <span className="flex min-w-0 items-center gap-2">
              {renderOptionIcon?.(option)}
              {labels[option]}
            </span>
            {value === option ? <CheckIcon className="size-3.5 shrink-0" /> : null}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function promptGroupKey(pr: Prompt) {
  return `${pr.branch ?? ''}\0${pr.commit ?? ''}`;
}

function PromptGroupHeader({
  branch,
  commit,
  count,
}: {
  branch?: string;
  commit?: string;
  count: number;
}) {
  return (
    <div className="sticky top-0 z-10 flex items-center gap-3 bg-background/95 px-3 py-2.5 backdrop-blur">
      <div className="h-px min-w-3 flex-1 bg-border" />
      <div className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
        <GitBranchIcon className="size-3.5 shrink-0" />
        <span className="max-w-32 truncate font-medium text-foreground">
          {branch || 'No branch'}
        </span>
        <span className="text-muted-foreground/50">·</span>
        <span className="font-mono">{commit || 'uncommitted'}</span>
        <span className="tabular-nums">
          ({count} prompt{count === 1 ? '' : 's'})
        </span>
      </div>
      <div className="h-px min-w-3 flex-1 bg-border" />
    </div>
  );
}

function PromptCard({
  pr,
  active,
  onSelect,
  onToggleFavorite,
}: {
  pr: Prompt & { project: string };
  active: boolean;
  onSelect: (p: Prompt) => void;
  onToggleFavorite: (id: string, favorite: boolean) => void;
}) {
  const src = sourceMeta(pr.source);
  // Agent Mode prompts get a soft theme-matched tint: the same project also
  // collects prompts typed outside (IDEs), and the tint is what separates the
  // two at a glance.
  const isAgent = pr.source.trim().toLowerCase() === 'agent';
  return (
    <button
      type="button"
      className={
        'flex w-full flex-col gap-1.5 px-3 py-2 text-left text-xs transition-colors ' +
        (active
          ? 'bg-row-selected'
          : isAgent
            ? 'bg-primary/5 hover:bg-primary/10'
            : 'hover:bg-muted/80')
      }
      onClick={() => onSelect(pr)}
    >
      <div className="flex items-center gap-2.5">
        {src.logo ? (
          <img
            src={src.logo}
            alt={src.label}
            title={src.label}
            className={src.invertDark ? 'size-4 shrink-0 dark:invert' : 'size-4 shrink-0'}
          />
        ) : isAgent ? (
          <WaypointsIcon className="size-4 shrink-0 text-muted-foreground" aria-label={src.label} />
        ) : (
          <span className="text-xs text-muted-foreground">{src.label.slice(0, 1)}</span>
        )}
        {pr.changes ? (
          <Badge variant="secondary" className="h-6 gap-1 px-2 text-xs">
            <FileDiffIcon className="size-3.5" />
            {pr.changes}
          </Badge>
        ) : null}
        <div className="ml-auto flex shrink-0 items-center gap-1">
          <Button
            variant="ghost"
            size="icon"
            className="size-7 text-muted-foreground"
            title="Copy prompt"
            onClick={e => {
              e.stopPropagation();
              navigator.clipboard
                .writeText(pr.text)
                .then(() => toast('Copied to clipboard'))
                .catch(() => {});
            }}
          >
            <CopyIcon className="size-3.5" />
          </Button>
          <span
            role="button"
            tabIndex={0}
            title={pr.favorite ? 'Unfavorite' : 'Favorite'}
            className="cursor-pointer p-1 text-muted-foreground hover:text-yellow-500"
            onClick={e => {
              e.stopPropagation();
              onToggleFavorite(pr.id, !pr.favorite);
            }}
          >
            <StarIcon
              className={pr.favorite ? 'size-4 fill-yellow-400 text-yellow-400' : 'size-4'}
            />
          </span>
        </div>
      </div>
      <p className="line-clamp-4 whitespace-pre-wrap text-sm leading-relaxed">{pr.text}</p>
      <span className="text-xs text-muted-foreground">{new Date(pr.at).toLocaleString()}</span>
    </button>
  );
}

export function PromptsPane({
  prompts,
  selectedId,
  onSelect,
  query,
  onQuery,
  sourceFilter,
  onSourceFilter,
  dateSort,
  onDateSort,
  favOnly,
  onFavOnly,
  onToggleFavorite,
  hasOlder,
  loadingOlder,
  onLoadOlder,
  scanning,
  onRescan,
}: {
  prompts: (Prompt & { project: string })[];
  selectedId: string;
  onSelect: (p: Prompt) => void;
  query: string;
  onQuery: (q: string) => void;
  sourceFilter: SourceFilter;
  onSourceFilter: (s: SourceFilter) => void;
  dateSort: DateSort;
  onDateSort: (d: DateSort) => void;
  favOnly: boolean;
  onFavOnly: (v: boolean) => void;
  onToggleFavorite: (id: string, favorite: boolean) => void;
  hasOlder: boolean;
  loadingOlder: boolean;
  onLoadOlder: () => void;
  scanning: boolean;
  onRescan: () => void;
}) {
  const groups = React.useMemo(() => {
    const byKey = new Map<string, (Prompt & { project: string })[]>();
    for (const pr of prompts) {
      const key = promptGroupKey(pr);
      const list = byKey.get(key);
      if (list) list.push(pr);
      else byKey.set(key, [pr]);
    }
    return [...byKey.entries()]
      .map(([, items]) => ({
        branch: items[0]!.branch,
        commit: items[0]!.commit,
        prompts: [...items].sort((a, b) => (dateSort === 'newest' ? b.at - a.at : a.at - b.at)),
      }))
      .sort((a, b) => {
        const peak = (g: typeof a) =>
          dateSort === 'newest'
            ? Math.max(...g.prompts.map(p => p.at))
            : Math.min(...g.prompts.map(p => p.at));
        return dateSort === 'newest' ? peak(b) - peak(a) : peak(a) - peak(b);
      });
  }, [prompts, dateSort]);

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className={paneToolbarClass}>
        <FilterDropdown
          value={sourceFilter}
          options={SOURCE_OPTIONS}
          labels={SOURCE_LABELS}
          ariaLabel="Filter by source"
          onChange={onSourceFilter}
          renderOptionIcon={option => {
            if (option === 'all') return null;
            if (option === 'agent') return <WaypointsIcon className="size-4 shrink-0" />;
            const meta = sourceMeta(option);
            return meta.logo ? (
              <img
                src={meta.logo}
                alt=""
                className={meta.invertDark ? 'size-4 shrink-0 dark:invert' : 'size-4 shrink-0'}
              />
            ) : null;
          }}
        />
        <FilterDropdown
          value={dateSort}
          options={SORT_OPTIONS}
          labels={SORT_LABELS}
          ariaLabel="Sort by date"
          onChange={onDateSort}
        />
        <Button
          variant="outline"
          size="icon"
          className="size-9 shrink-0"
          title={favOnly ? 'Show all prompts' : 'Show favorites only'}
          aria-pressed={favOnly}
          onClick={() => onFavOnly(!favOnly)}
        >
          <StarIcon className={favOnly ? 'fill-yellow-400 text-yellow-400' : undefined} />
        </Button>
        <Button
          variant="outline"
          size="icon"
          className="size-9 shrink-0"
          disabled={scanning}
          title="Scan for file changes"
          onClick={onRescan}
        >
          <RefreshCwIcon className={scanning ? 'animate-spin' : undefined} />
        </Button>
      </div>
      <div className="shrink-0 border-b px-3 py-2">
        <Input
          className="h-9 w-full"
          value={query}
          placeholder="Filter prompts…"
          aria-label="Filter prompts"
          onChange={e => onQuery(e.target.value)}
        />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {prompts.length === 0 ? (
          <Empty className="border-0 py-16">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <FolderPlusIcon />
              </EmptyMedia>
              <EmptyTitle className="text-base">No prompts yet</EmptyTitle>
              <EmptyDescription>
                Link a folder, then send prompts from your IDE — they land here.
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div className="flex flex-col gap-2 p-2">
            {groups.map(group => (
              <div key={promptGroupKey(group.prompts[0]!)} className="flex flex-col gap-2">
                <PromptGroupHeader
                  branch={group.branch}
                  commit={group.commit}
                  count={group.prompts.length}
                />
                {group.prompts.map(pr => (
                  <PromptCard
                    key={pr.id}
                    pr={pr}
                    active={selectedId === pr.id}
                    onSelect={onSelect}
                    onToggleFavorite={onToggleFavorite}
                  />
                ))}
              </div>
            ))}
            {hasOlder && (
              <Button
                variant="ghost"
                size="sm"
                className="mx-2 my-3"
                disabled={loadingOlder}
                onClick={onLoadOlder}
              >
                {loadingOlder ? 'Loading…' : 'Load older prompts'}
              </Button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
