// Labels and order of the prompt list's source and date filters.

import {
  CAPTURE_SOURCES,
  sourceMeta,
  type DateSort,
  type SourceFilter,
} from '@/components/workspace/shared';

export const SOURCE_LABELS: Record<SourceFilter, string> = {
  all: 'All sources',
  ...Object.fromEntries(CAPTURE_SOURCES.map(id => [id, sourceMeta(id).label])),
} as Record<SourceFilter, string>;

export const SOURCE_OPTIONS: SourceFilter[] = ['all', ...CAPTURE_SOURCES];

export const SORT_LABELS: Record<DateSort, string> = {
  newest: 'Newest',
  oldest: 'Oldest',
};

export const SORT_OPTIONS: DateSort[] = ['newest', 'oldest'];
