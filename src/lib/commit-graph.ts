/** Lane assignment for the commit graph - the "which vertical line does this commit sit on, and where do its lines go" half of a GitHub-Desktop-style history view. */

export type Commit = { hash: string; parents?: string[] };

export type GraphRow = {
  /** Lane this commit's node sits in. */
  lane: number;
  /** Lanes carrying unrelated work past this row, drawn straight through. */
  through: number[];
  /** Lanes above that end at this node, drawn from the top edge down to it. */
  incoming: number[];
  /** Lanes below that carry this commit's parents. */
  outgoing: number[];
  /** A merge: more than one parent. */
  merge: boolean;
};

export type CommitGraph = {
  rows: GraphRow[];
  /** Widest point, i.e. how many columns the graph needs. */
  lanes: number;
};

export function layoutCommits(commits: Commit[]): CommitGraph {
  // lane index -> hash that lane is waiting for, or null when free
  const active: (string | null)[] = [];
  const rows: GraphRow[] = [];
  let lanes = 0;

  const free = () => {
    const i = active.indexOf(null);
    return i === -1 ? active.length : i;
  };
  /** The lane already waiting for `hash`, or a new one. */
  const claim = (hash: string) => {
    const existing = active.indexOf(hash);
    const i = existing === -1 ? free() : existing;
    active[i] = hash;
    return i;
  };

  for (const c of commits) {
    const parents = c.parents ?? [];

    // Every lane pointing at this commit ends here: those are the branches
    // being drawn into this node.
    const incoming: number[] = [];
    active.forEach((h, i) => h === c.hash && incoming.push(i));
    // Nothing points here when the commit is a tip (a branch head, or simply
    // the newest commit) - it opens a lane of its own.
    const lane = incoming.length > 0 ? incoming[0]! : free();

    // Anything else still in flight just passes this row by.
    const through: number[] = [];
    active.forEach((h, i) => {
      if (h !== null && i !== lane && !incoming.includes(i)) through.push(i);
    });

    for (const i of incoming) active[i] = null;
    active[lane] = null;

    // The first parent always inherits this lane, so unbranched history stays
    // in one column. It deliberately does *not* jump to another lane already
    // waiting for that parent: two lanes then hold the same hash and converge
    // at its node, which keeps the trunk in the leftmost lane instead of
    // dragging it sideways. Extra parents (a merge) do reuse a waiting lane -
    // that is what pulls a merged-in branch back into its own line.
    const outgoing: number[] = [];
    parents.forEach((p, i) => {
      if (i === 0) {
        active[lane] = p;
        outgoing.push(lane);
        return;
      }
      outgoing.push(claim(p));
    });

    lanes = Math.max(lanes, lane + 1, active.length, ...through.map(i => i + 1));
    rows.push({ lane, through, incoming, outgoing, merge: parents.length > 1 });

    // keep the graph narrow: a lane freed at the right edge is gone for good
    while (active.length > 0 && active[active.length - 1] === null) active.pop();
  }

  return { rows, lanes: Math.max(lanes, 1) };
}

/** Colour per lane, so a branch keeps its colour down the page. */
export const LANE_COLORS = [
  '#3b82f6',
  '#22c55e',
  '#f59e0b',
  '#a855f7',
  '#ef4444',
  '#06b6d4',
  '#ec4899',
  '#84cc16',
] as const;

export const laneColor = (lane: number) => LANE_COLORS[lane % LANE_COLORS.length]!;

export type CommitRef = { label: string; kind: 'head' | 'branch' | 'remote' | 'tag' };

/** `%D` from git log ("HEAD -> main, origin/main, tag: v1.0") as chips. */
export function parseRefs(refs?: string | null): CommitRef[] {
  if (!refs) return [];
  const out: CommitRef[] = [];
  for (const raw of refs.split(',')) {
    const ref = raw.trim();
    if (!ref || ref === 'HEAD') continue;
    if (ref.startsWith('tag: ')) out.push({ label: ref.slice(5), kind: 'tag' });
    else if (ref.startsWith('HEAD -> ')) out.push({ label: ref.slice(8), kind: 'head' });
    else if (ref.includes('/')) out.push({ label: ref, kind: 'remote' });
    else out.push({ label: ref, kind: 'branch' });
  }
  const rank = { head: 0, branch: 1, tag: 2, remote: 3 };
  return out.sort((a, b) => rank[a.kind] - rank[b.kind]);
}
