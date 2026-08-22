// Commit history and the branch graph drawn beside it.

import * as React from 'react';
import {
  laneColor,
  layoutCommits,
  parseRefs,
  type CommitRef,
  type GraphRow,
} from '@/lib/commit-graph';
import { type GitCommit } from '@/store';
import { PaneEmpty } from '@/components/workspace/shared';

const ROW_H = 68;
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

const REF_STYLE: Record<CommitRef['kind'], string> = {
  head: 'border-primary/40 bg-primary/10 text-foreground',
  branch: 'border-border bg-muted text-muted-foreground',
  remote: 'border-border bg-transparent text-muted-foreground',
  tag: 'border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-400',
};

export function HistoryPane({
  commits,
  openHash,
  onSelect,
}: {
  commits: GitCommit[];
  openHash: string;
  onSelect: (c: GitCommit) => void;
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
        const refs = parseRefs(c.refs);
        return (
          <button
            key={c.hash}
            type="button"
            style={{ height: ROW_H }}
            className={
              'flex w-full min-w-0 items-stretch overflow-hidden text-left text-sm ' +
              (openHash === c.hash ? 'bg-row-selected' : 'hover:bg-muted/80')
            }
            onClick={() => onSelect(c)}
          >
            {row ? (
              <CommitRail row={row} lanes={graph.lanes} selected={openHash === c.hash} />
            ) : null}
            <span className="flex min-w-0 flex-1 flex-col justify-center gap-1 py-2 pl-2 pr-3">
              <span className="flex min-w-0 items-center gap-1.5">
                {refs.slice(0, 2).map(r => (
                  <span
                    key={r.kind + r.label}
                    className={
                      'max-w-[7rem] min-w-0 truncate rounded border px-1.5 py-px text-xs leading-4 ' +
                      REF_STYLE[r.kind]
                    }
                    title={r.kind === 'tag' ? `tag ${r.label}` : r.label}
                  >
                    {r.label}
                  </span>
                ))}
                <span className="min-w-0 truncate font-normal leading-relaxed">{c.subject}</span>
              </span>
              <span className="flex items-center gap-2.5 text-xs text-muted-foreground">
                <span>{c.short}</span>
                <span className="truncate">{c.author}</span>
                {row?.merge ? <span className="shrink-0">merge</span> : null}
                <span className="ml-auto shrink-0">{new Date(c.at).toLocaleDateString()}</span>
              </span>
            </span>
          </button>
        );
      })}
    </div>
  );
}
