// Labels and order of the prompt list's source and date filters.

import {
  CAPTURE_SOURCES,
  sourceMeta,
  type DateSort,
  type SourceFilter,
} from '@/components/workspace/shared';

/** A source filter's name: the tool's installed one (Cursor or Grok Build). */
export const sourceFilterLabel = (filter: SourceFilter): string =>
  filter === 'all' ? 'All sources' : sourceMeta(filter).label;

export const SOURCE_OPTIONS: SourceFilter[] = ['all', ...CAPTURE_SOURCES];

export const SORT_LABELS: Record<DateSort, string> = {
  newest: 'Newest first',
  oldest: 'Oldest first',
};

export const SORT_OPTIONS: DateSort[] = ['newest', 'oldest'];
