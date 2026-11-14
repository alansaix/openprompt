// The Usage tab's arithmetic: slice the project's prompt rows by time range,
// tool and branch, and total them the ways the page shows. Pure, so the
// report is fetched once and every filter re-renders from it.

import type { UsagePrompt, UsageReport, UsageRepo } from '@/store';

/**
 * The tools, in the order their colors are assigned and stacked. The order is
 * what keeps neighbouring hues apart for colour-blind readers (validated in
 * both themes), so a tool's color never depends on which tools are shown.
 * `agent` is the Agent Mode the app once had: nothing new is filed under it,
 * and it shows only where old prompts carry it. `copilot` joined after that
 * validation and has not been through it.
 */
export const TOOL_ORDER = [
  'vscode',
  'claude',
  'codex',
  'cursor',
  'antigravity',
  'agent',
  'copilot',
] as const;
export type Tool = (typeof TOOL_ORDER)[number] | 'other';

export const toolOf = (source: string): Tool => {
  const s = source.trim().toLowerCase();
  return (TOOL_ORDER as readonly string[]).includes(s) ? (s as Tool) : 'other';
};

export const toolColor = (t: Tool) => `var(--tool-${t})`;

/** Tools whose logs report token counts. Cursor and Antigravity log none. */
export const TOKEN_TOOLS: ReadonlySet<Tool> = new Set<Tool>([
  'claude',
  'codex',
  'vscode',
  'copilot',
  'agent',
]);

export type Range = '7d' | '30d' | '90d' | 'all';
export const RANGES: Range[] = ['7d', '30d', '90d', 'all'];
export const RANGE_LABELS: Record<Range, string> = {
  '7d': 'Last 7 days',
  '30d': 'Last 30 days',
  '90d': 'Last 90 days',
  all: 'All time',
};
const RANGE_DAYS: Record<Range, number | null> = { '7d': 7, '30d': 30, '90d': 90, all: null };

export type Metric = 'prompts' | 'tokens' | 'lines';
export const METRIC_LABELS: Record<Metric, string> = {
  prompts: 'Prompts',
  tokens: 'Tokens',
  lines: 'Lines changed',
};

/** Branch key of prompts typed outside a repository, or before branches were recorded. */
export const NO_BRANCH = '';

/**
 * `${folder index}\\0${branch name}`. The same name in two repos of one project
 * is two branches. A prompt with no branch is `NO_BRANCH`.
 */
export const branchKey = (p: UsagePrompt) =>
  p.branch ? `${p.folder ?? ''}\0${p.branch}` : NO_BRANCH;

export function branchParts(key: string): { folder: number | null; name: string } {
  if (!key) return { folder: null, name: '' };
  const at = key.indexOf('\0');
  if (at < 0) return { folder: null, name: key };
  const raw = key.slice(0, at);
  const folder = raw === '' ? null : Number(raw);
  return {
    folder: Number.isInteger(folder) ? folder : null,
    name: key.slice(at + 1),
  };
}

export type Filter = {
  range: Range;
  tool: Tool | 'all';
  branch: string | 'all';
  /** One model of `tool`; absent or 'all' for every model. */
  model?: string | 'all';
};

const DAY = 86_400_000;

export function startOfDay(ms: number) {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** First instant the range covers: today counts as one of its days. */
export function rangeStart(range: Range, now: number, first = now) {
  const days = RANGE_DAYS[range];
  return days == null ? startOfDay(first) : startOfDay(now - (days - 1) * DAY);
}

/** When the first and last of these prompts were sent. A loop, not a spread: a long history is more arguments than a call takes. */
export function span(prompts: UsagePrompt[]) {
  let first = Infinity;
  let last = -Infinity;
  for (const p of prompts) {
    if (p.at < first) first = p.at;
    if (p.at > last) last = p.at;
  }
  return { first, last };
}

export function filterPrompts(prompts: UsagePrompt[], f: Filter, now: number) {
  const since = f.range === 'all' ? -Infinity : rangeStart(f.range, now);
  return prompts.filter(
    p =>
      p.at >= since &&
      (f.tool === 'all' || toolOf(p.source) === f.tool) &&
      (f.model == null || f.model === 'all' || p.model === f.model) &&
      (f.branch === 'all' || branchKey(p) === f.branch)
  );
}

export type Totals = {
  prompts: number;
  /** Prompts the tool reported tokens for. */
  tallied: number;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  /** All four token kinds. */
  tokens: number;
  requests: number;
  /** Lines of kept changes; reverted ones are counted apart. */
  added: number;
  removed: number;
  /** Distinct files changed and kept. */
  files: number;
  /** Prompts that changed a file and kept it. */
  changed: number;
  /** …of which a commit carried the work. */
  committed: number;
  /** Distinct commits that carried prompt work. */
  commits: number;
  /** File changes later reverted. */
  reverted: number;
};

/** Accumulates prompts into Totals; distinct files and commits need sets. */
class Acc {
  t: Totals = {
    prompts: 0,
    tallied: 0,
    input: 0,
    output: 0,
    cacheRead: 0,
    cacheWrite: 0,
    tokens: 0,
    requests: 0,
    added: 0,
    removed: 0,
    files: 0,
    changed: 0,
    committed: 0,
    commits: 0,
    reverted: 0,
  };
  private fileSet = new Set<string>();
  private commitSet = new Set<string>();

  add(p: UsagePrompt) {
    const t = this.t;
    t.prompts += 1;
    if (p.tallied) t.tallied += 1;
    t.input += p.input;
    t.output += p.output;
    t.cacheRead += p.cacheRead;
    t.cacheWrite += p.cacheWrite;
    t.tokens += p.input + p.output + p.cacheRead + p.cacheWrite;
    t.requests += p.requests;
    let kept = false;
    for (const [path, folder, added, removed, reverted] of p.files) {
      if (reverted) {
        t.reverted += 1;
        continue;
      }
      kept = true;
      t.added += added;
      t.removed += removed;
      this.fileSet.add(`${folder ?? ''}\0${path}`);
    }
    if (kept) {
      t.changed += 1;
      if (p.commit) {
        t.committed += 1;
        this.commitSet.add(p.commit);
      }
    }
    return this;
  }

  done(): Totals {
    return { ...this.t, files: this.fileSet.size, commits: this.commitSet.size };
  }
}

export const totals = (prompts: UsagePrompt[]) => {
  const a = new Acc();
  for (const p of prompts) a.add(p);
  return a.done();
};

export function metricOf(t: Totals, m: Metric) {
  return m === 'prompts' ? t.prompts : m === 'tokens' ? t.tokens : t.added + t.removed;
}

/** `claude:opus` (a tool and its model, as old Agent Mode prompts name it) reads as `claude · opus`. */
export const modelLabel = (model: string) => model.replace(':', ' · ');

/** A tool's work on one model; `model` is null for prompts whose tool named none. */
export type ModelRow = { model: string | null; totals: Totals };
export type ToolRow = { tool: Tool; totals: Totals; models: ModelRow[] };

/**
 * Totals per tool present, in tool order, each split by the model its prompts
 * ran on - heaviest first, the unnamed rest last.
 */
export function byTool(prompts: UsagePrompt[]): ToolRow[] {
  const groups = new Map<Tool, { all: Acc; models: Map<string | null, Acc> }>();
  for (const p of prompts) {
    const tool = toolOf(p.source);
    const g =
      groups.get(tool) ?? groups.set(tool, { all: new Acc(), models: new Map() }).get(tool)!;
    g.all.add(p);
    const model = p.model || null;
    (g.models.get(model) ?? g.models.set(model, new Acc()).get(model)!).add(p);
  }
  return [...TOOL_ORDER, 'other' as const]
    .filter(t => groups.has(t))
    .map(tool => {
      const g = groups.get(tool)!;
      return {
        tool,
        totals: g.all.done(),
        models: [...g.models]
          .map(([model, a]) => ({ model, totals: a.done() }))
          .sort(
            (a, b) =>
              Number(!a.model) - Number(!b.model) ||
              b.totals.tokens - a.totals.tokens ||
              b.totals.prompts - a.totals.prompts ||
              (a.model ?? '').localeCompare(b.model ?? '')
          ),
      };
    });
}

/** Models per tool the activity chart gives a shade of their own; the rest stack as one. */
export const MODEL_SHADES = 3;

/** A tool's models that get their own chart series. */
export const shadedModels = (t: ToolRow) =>
  t.models.flatMap(m => (m.model ? [m.model] : [])).slice(0, MODEL_SHADES);

/** The series a model of a tool stacks as. */
export const modelSeries = (tool: Tool, model: string) => `${tool}\0${model}`;

/**
 * Chart series of a prompt when the chart splits by model: its tool's shaded
 * model, else the tool itself (minor models, and tools that name none).
 */
export function seriesByModel(tools: ToolRow[]): (p: UsagePrompt) => string {
  const shaded = new Map(tools.map(t => [t.tool, shadedModels(t)]));
  return p => {
    const tool = toolOf(p.source);
    return p.model && shaded.get(tool)?.includes(p.model) ? modelSeries(tool, p.model) : tool;
  };
}

export type BranchStatus = {
  /** A local branch by this name exists in one of the project's repos. */
  exists: boolean;
  current: boolean;
  default: boolean;
  merged: boolean;
  /** Its own commits since the first prompt, across repos (0 when gone). */
  commits: number;
  /** The newest of them, newest first. */
  recent: string[];
  /** Repos (folder indices) that have it. */
  folders: number[];
};

export type BranchRow = {
  key: string;
  totals: Totals;
  tools: { tool: Tool; totals: Totals }[];
  first: number;
  last: number;
  status: BranchStatus;
};

export function branchStatus(key: string, repos: UsageRepo[]): BranchStatus {
  const { folder, name } = branchParts(key);
  const s: BranchStatus = {
    exists: false,
    current: false,
    default: false,
    merged: false,
    commits: 0,
    recent: [],
    folders: [],
  };
  if (!name) return s;
  const scoped = folder == null ? repos : repos.filter(r => r.folder === folder);
  for (const r of scoped) {
    const b = r.branches.find(b => b.name === name);
    if (!b) continue;
    s.exists = true;
    s.current ||= b.current;
    s.default ||= b.default;
    s.merged ||= b.merged;
    s.commits += b.commits;
    s.recent.push(...b.recent);
    s.folders.push(r.folder);
  }
  return s;
}

export type BranchMenuRow = {
  key: string;
  name: string;
  prompts: number;
  current: boolean;
};

/**
 * Every repository in the project, in folder order. Repos that already have
 * prompts keep those branches. A repo with none still appears, on the branch
 * it is on now, so it is not missing from the menu.
 */
export function branchMenuGroups(
  rows: BranchRow[],
  repos: UsageRepo[]
): { folder: number | null; rows: BranchMenuRow[] }[] {
  const byFolder = new Map<number | null, BranchMenuRow[]>();
  for (const row of rows) {
    if (row.key === NO_BRANCH) continue;
    const { folder, name } = branchParts(row.key);
    const item: BranchMenuRow = {
      key: row.key,
      name,
      prompts: row.totals.prompts,
      current: row.status.current,
    };
    const list = byFolder.get(folder);
    if (list) list.push(item);
    else byFolder.set(folder, [item]);
  }
  for (const repo of repos) {
    if (byFolder.has(repo.folder)) continue;
    const name = repo.current || repo.default || '';
    if (!name) {
      byFolder.set(repo.folder, []);
      continue;
    }
    const key = `${repo.folder}\0${name}`;
    byFolder.set(repo.folder, [
      {
        key,
        name,
        prompts: 0,
        current: branchStatus(key, repos).current,
      },
    ]);
  }
  return [...byFolder.entries()]
    .sort(([a], [b]) => (a ?? 1e9) - (b ?? 1e9))
    .map(([folder, menuRows]) => ({ folder, rows: menuRows }));
}

/**
 * One row per repository branch the prompts were typed on. The same name in
 * two repos stays two rows. Newest activity first, prompts on no branch last.
 */
export function byBranch(prompts: UsagePrompt[], repos: UsageRepo[]): BranchRow[] {
  const groups = new Map<string, UsagePrompt[]>();
  for (const p of prompts) {
    const k = branchKey(p);
    (groups.get(k) ?? groups.set(k, []).get(k)!).push(p);
  }
  return [...groups.entries()]
    .map(([key, ps]) => ({
      key,
      totals: totals(ps),
      tools: byTool(ps),
      ...span(ps),
      status: branchStatus(key, repos),
    }))
    .sort((a, b) =>
      a.key === NO_BRANCH
        ? 1
        : b.key === NO_BRANCH
          ? -1
          : b.last - a.last || a.key.localeCompare(b.key)
    );
}

export type Unit = 'day' | 'week' | 'month';

export type Bucket = {
  start: number;
  end: number;
  total: Totals;
  /** Totals per series: a tool, or a tool's model (see `seriesByModel`). */
  parts: Partial<Record<string, Totals>>;
};

function bucketStart(ms: number, unit: Unit) {
  const d = new Date(startOfDay(ms));
  if (unit === 'week') d.setDate(d.getDate() - ((d.getDay() + 6) % 7)); // Monday
  if (unit === 'month') d.setDate(1);
  return d.getTime();
}

function nextStart(ms: number, unit: Unit) {
  const d = new Date(ms);
  if (unit === 'day') d.setDate(d.getDate() + 1);
  else if (unit === 'week') d.setDate(d.getDate() + 7);
  else d.setMonth(d.getMonth() + 1);
  return d.getTime();
}

/** The bucket size that keeps a span to a readable number of columns. */
export function unitFor(from: number, to: number): Unit {
  const days = (to - from) / DAY;
  return days <= 45 ? 'day' : days <= 26 * 7 ? 'week' : 'month';
}

/** Activity per day / week / month across the range, every bucket present. */
export function timeline(
  prompts: UsagePrompt[],
  range: Range,
  now: number,
  seriesOf: (p: UsagePrompt) => string = p => toolOf(p.source)
): { unit: Unit; buckets: Bucket[] } {
  const first = prompts.length ? span(prompts).first : now;
  const from = rangeStart(range, now, first);
  const unit = unitFor(from, now);
  const starts: number[] = [];
  for (let s = bucketStart(from, unit); s <= now; s = nextStart(s, unit)) starts.push(s);
  const accs = starts.map(() => new Map<string, Acc>());
  const all = starts.map(() => new Acc());
  for (const p of prompts) {
    // the last bucket whose start is not after the prompt
    let lo = 0;
    let hi = starts.length - 1;
    if (hi < 0 || p.at < starts[0]) continue;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (starts[mid] <= p.at) lo = mid;
      else hi = mid - 1;
    }
    const key = seriesOf(p);
    const m = accs[lo];
    (m.get(key) ?? m.set(key, new Acc()).get(key)!).add(p);
    all[lo].add(p);
  }
  return {
    unit,
    buckets: starts.map((start, i) => ({
      start,
      end: nextStart(start, unit),
      total: all[i].done(),
      parts: Object.fromEntries([...accs[i]].map(([k, a]) => [k, a.done()])),
    })),
  };
}

export type FileRow = {
  path: string;
  folder: string | null;
  prompts: number;
  added: number;
  removed: number;
  tools: Tool[];
  last: number;
};

/** The files AI changed most (by lines), across the given prompts. */
export function topFiles(prompts: UsagePrompt[], report: UsageReport, limit = 10): FileRow[] {
  const rows = new Map<string, FileRow & { toolSet: Set<Tool> }>();
  for (const p of prompts) {
    for (const [path, folder, added, removed, reverted] of p.files) {
      if (reverted) continue;
      const key = `${folder ?? ''}\0${path}`;
      const r = rows.get(key) ?? {
        path: report.paths[path] ?? '',
        folder: folder == null ? null : (report.folders[folder] ?? null),
        prompts: 0,
        added: 0,
        removed: 0,
        tools: [],
        last: 0,
        toolSet: new Set<Tool>(),
      };
      r.prompts += 1;
      r.added += added;
      r.removed += removed;
      r.last = Math.max(r.last, p.at);
      r.toolSet.add(toolOf(p.source));
      rows.set(key, r);
    }
  }
  return [...rows.values()]
    .map(({ toolSet, ...r }) => ({
      ...r,
      tools: [...TOOL_ORDER, 'other' as const].filter(t => toolSet.has(t)),
    }))
    .sort((a, b) => b.added + b.removed - (a.added + a.removed) || b.prompts - a.prompts)
    .slice(0, limit);
}

export type CommitRow = {
  hash: string;
  short: string;
  subject: string;
  at: number;
  /** The prompts whose work it carried, newest first. Empty = written by hand. */
  prompts: UsagePrompt[];
  totals: Totals;
};

/**
 * A branch's story: its commits newest first, each with the prompts it
 * carried, then the prompts whose changes are not committed yet.
 */
export function branchCommits(
  prompts: UsagePrompt[],
  status: BranchStatus,
  report: UsageReport
): { commits: CommitRow[]; pending: UsagePrompt[]; chats: number } {
  const byCommit = new Map<string, UsagePrompt[]>();
  const pending: UsagePrompt[] = [];
  let chats = 0;
  for (const p of prompts) {
    const kept = p.files.some(f => !f[4]);
    if (!kept) chats += p.files.length === 0 ? 1 : 0;
    else if (p.commit)
      (byCommit.get(p.commit) ?? byCommit.set(p.commit, []).get(p.commit)!).push(p);
    else pending.push(p);
  }
  const hashes = new Set([...status.recent, ...byCommit.keys()]);
  const commits = [...hashes]
    .flatMap(hash => {
      const c = report.commits[hash];
      if (!c) return [];
      const ps = (byCommit.get(hash) ?? []).sort((a, b) => b.at - a.at);
      return [
        { hash, short: c.short, subject: c.subject, at: c.at, prompts: ps, totals: totals(ps) },
      ];
    })
    .sort((a, b) => b.at - a.at);
  return { commits, pending: pending.sort((a, b) => b.at - a.at), chats };
}

// -- formatting --

const nf = new Intl.NumberFormat();

export const fmtInt = (n: number) => nf.format(Math.round(n));

/** 1,284 · 12.9k · 4.2M · 1.3B - compact past four digits. */
export function fmtCompact(n: number) {
  const a = Math.abs(n);
  if (a >= 1e9) return `${(n / 1e9).toFixed(1)}B`;
  if (a >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (a >= 1e4) return `${(n / 1e3).toFixed(1)}k`;
  return fmtInt(n);
}

export function fmtMetric(n: number, m: Metric) {
  return m === 'tokens' ? fmtCompact(n) : fmtInt(n);
}

export function fmtAgo(ms: number, now: number) {
  const s = Math.max(0, (now - ms) / 1000);
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86_400) return `${Math.floor(s / 3600)}h ago`;
  if (s < 30 * 86_400) return `${Math.floor(s / 86_400)}d ago`;
  return fmtDate(ms, now);
}

export function fmtDate(ms: number, now = Date.now()) {
  const d = new Date(ms);
  const sameYear = d.getFullYear() === new Date(now).getFullYear();
  return d.toLocaleDateString(undefined, {
    month: 'short',
    day: 'numeric',
    ...(sameYear ? {} : { year: 'numeric' }),
  });
}

/** An instant to the minute - when usage started over: `Oct 7, 3:04 PM`. */
export function fmtMoment(ms: number, now = Date.now()) {
  const time = new Date(ms).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  return `${fmtDate(ms, now)}, ${time}`;
}

export function fmtBucket(ms: number, unit: Unit, now = Date.now()) {
  if (unit !== 'month') return fmtDate(ms, now);
  return new Date(ms).toLocaleDateString(undefined, { month: 'short', year: '2-digit' });
}

/** Round axis ticks from 0 to at least `max`: 0 / 250 / 500 / 750. */
export function niceTicks(max: number, count = 4): number[] {
  if (!(max > 0)) return [0, 1];
  const raw = max / count;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map(f => f * mag).find(s => s >= raw) ?? 10 * mag;
  const ticks: number[] = [];
  for (let v = 0; v < max + step * 0.999; v += step) ticks.push(Math.round(v * 1e6) / 1e6);
  return ticks;
}
