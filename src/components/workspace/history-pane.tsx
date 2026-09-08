// Commit history and the branch graph drawn beside it.

import * as React from 'react';
import { MoreHorizontalIcon } from 'lucide-react';
import { laneColor, layoutCommits, type GraphRow } from '@/lib/commit-graph';
import { type GitCommit } from '@/store';
import { PaneEmpty } from '@/components/workspace/shared';

const ROW_H = 92;
const LANE_W = 16;
const RAIL_PAD = 10;
const NODE_R = 4;

/** One row of the branch graph: the lines through it and this commit's node. */
export function CommitRail({
  row,
  lanes,
  selected,
}: {
  row: GraphRow;
  lanes: number;
  selected: boolean;
}) {
  const width = RAIL_PAD * 2 + (lanes - 1) * LANE_W;
  const x = (lane: number) => RAIL_PAD + lane * LANE_W;
  const mid = ROW_H / 2;
  const color = laneColor(row.lane);
  /** S-curve between two lanes; a straight line when they're the same one. */
  const path = (from: number, to: number, y1: number, y2: number) =>
    from === to
      ? `M ${x(from)} ${y1} L ${x(to)} ${y2}`
      : `M ${x(from)} ${y1} C ${x(from)} ${(y1 + y2) / 2}, ${x(to)} ${(y1 + y2) / 2}, ${x(to)} ${y2}`;

  return (
    <svg
      width={width}
      height={ROW_H}
      viewBox={`0 0 ${width} ${ROW_H}`}
      className="pointer-events-none shrink-0"
      aria-hidden="true"
    >
      {row.through.map(lane => (
        <line
          key={`t${lane}`}
          x1={x(lane)}
          y1={0}
          x2={x(lane)}
          y2={ROW_H}
          stroke={laneColor(lane)}
          strokeWidth={2}
          strokeLinecap="round"
        />
      ))}
      {row.incoming.map(lane => (
        <path
          key={`i${lane}`}
          d={path(lane, row.lane, 0, mid)}
          fill="none"
          stroke={laneColor(lane)}
          strokeWidth={2}
          strokeLinecap="round"
        />
      ))}
      {row.outgoing.map(lane => (
        <path
          key={`o${lane}`}
          d={path(row.lane, lane, mid, ROW_H)}
          fill="none"
          stroke={laneColor(lane)}
          strokeWidth={2}
          strokeLinecap="round"
        />
      ))}
      <circle
        cx={x(row.lane)}
        cy={mid}
        r={selected ? NODE_R + 1.5 : NODE_R}
        fill={row.merge ? 'var(--background)' : color}
        stroke={color}
        strokeWidth={2}
      />
    </svg>
  );
}

export function HistoryPane({
  commits,
  openHash,
  onSelect,
  onMenu,
}: {
  commits: GitCommit[];
  openHash: string;
  onSelect: (c: GitCommit) => void;
  /** Right-click or the row's "…": the commit's actions, at that point. */
  onMenu?: (c: GitCommit, at: { x: number; y: number }) => void;
}) {
  const graph = React.useMemo(() => layoutCommits(commits), [commits]);

  if (commits.length === 0) {
    return (
      <PaneEmpty
        title="No commits yet"
        description="Commit history for this repository will show up here."
      />
    );
  }
  return (
    <div className="min-h-0 min-w-0 flex-1 overflow-x-hidden overflow-y-auto py-2 pr-2">
      {commits.map((c, i) => {
        const row = graph.rows[i];
        return (
          <div
            key={c.hash}
            role="button"
            tabIndex={0}
            style={{ minHeight: ROW_H }}
            className={
              'group/commit relative flex w-full min-w-0 cursor-default items-stretch text-left text-sm outline-none ' +
              (openHash === c.hash ? 'bg-row-selected' : 'hover:bg-muted/80')
            }
            onClick={() => onSelect(c)}
            onKeyDown={e => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                onSelect(c);
              }
            }}
            onContextMenu={e => {
              if (!onMenu) return;
              e.preventDefault();
              onSelect(c);
              onMenu(c, { x: e.clientX, y: e.clientY });
            }}
          >
            {row ? (
              <CommitRail row={row} lanes={graph.lanes} selected={openHash === c.hash} />
            ) : null}
            <span className="flex min-w-0 flex-1 flex-col justify-center gap-0.5 py-2 pl-2 pr-3">
              <span className="min-w-0 truncate font-normal leading-snug">{c.subject}</span>
              <span className="flex min-w-0 items-center gap-2.5 text-xs text-muted-foreground">
                <span className="shrink-0">{c.short}</span>
                <span className="truncate">{c.author}</span>
                {row?.merge ? <span className="shrink-0">merge</span> : null}
                <span className="ml-auto shrink-0">{new Date(c.at).toLocaleDateString()}</span>
              </span>
              {c.refs ? (
                <span className="min-w-0 text-xs leading-4 text-muted-foreground break-words">
                  {c.refs}
                </span>
              ) : null}
            </span>
            {onMenu && (
              <button
                type="button"
                aria-label={`Actions for ${c.short}`}
                className="absolute top-2 right-2 hidden size-6 items-center justify-center rounded-sm text-muted-foreground hover:bg-muted hover:text-foreground group-hover/commit:flex"
                onClick={e => {
                  e.stopPropagation();
                  onSelect(c);
                  const r = e.currentTarget.getBoundingClientRect();
                  onMenu(c, { x: r.left, y: r.bottom + 2 });
                }}
              >
                <MoreHorizontalIcon className="size-4" />
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}
