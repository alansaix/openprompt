// Small pieces every workspace pane needs: the source badges, the git status
// marks, and the one select style that has to match across panes.
import type { GitFile } from '@/store';

export type SourceFilter = 'all' | 'claude' | 'cursor' | 'antigravity';
export type DateSort = 'newest' | 'oldest';

export const selectClass =
  'h-9 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

export const SOURCE_META: Record<string, { label: string; logo: string; invertDark?: boolean }> = {
  claude: { label: 'Claude', logo: '/sources/claude.svg' },
  cursor: { label: 'Cursor', logo: '/sources/cursor.svg', invertDark: true },
  antigravity: { label: 'Antigravity', logo: '/sources/antigravity.svg' },
};

export function sourceMeta(source: string) {
  const key = source.trim().toLowerCase();
  return SOURCE_META[key] ?? { label: source || 'Unknown', logo: '' };
}

export const STATUS_MARK: Record<
  GitFile['status'],
  { mark: string; className: string; label: string }
> = {
  added: { mark: 'A', className: 'text-emerald-600 dark:text-emerald-400', label: 'Added' },
  modified: { mark: 'M', className: 'text-amber-600 dark:text-amber-400', label: 'Modified' },
  deleted: { mark: 'D', className: 'text-red-600 dark:text-red-400', label: 'Deleted' },
  renamed: { mark: 'R', className: 'text-sky-600 dark:text-sky-400', label: 'Renamed' },
};
