// Labels and order of the prompt list's source and date filters.

import { type DateSort, type SourceFilter } from '@/components/workspace/shared';

export const SOURCE_LABELS: Record<SourceFilter, string> = {
  all: 'All sources',
  claude: 'Claude',
  cursor: 'Cursor',
  antigravity: 'Antigravity',
  codex: 'Codex',
  vscode: 'VS Code',
  agent: 'Agent Mode',
};

export const SOURCE_OPTIONS: SourceFilter[] = [
  'all',
  'claude',
  'cursor',
  'antigravity',
  'codex',
  'vscode',
  'agent',
];

export const SORT_LABELS: Record<DateSort, string> = {
  newest: 'Newest',
  oldest: 'Oldest',
};

export const SORT_OPTIONS: DateSort[] = ['newest', 'oldest'];
