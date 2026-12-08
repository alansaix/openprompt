// The Usage tab's arithmetic: slice the project's prompt rows by time range
// and tool, and total them the ways the page shows. Pure, so the
// report is fetched once and every filter re-renders from it.

import type { UsagePrompt, UsageReport } from '@/store';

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

/**
 * Tools whose token counts are captured. Cursor (Grok Build) logs none in its
 * transcripts; they come from its usage list while it is signed in
 * (`capture/cursor_usage.rs`). Antigravity logs none.
 */
export const TOKEN_TOOLS: ReadonlySet<Tool> = new Set<Tool>([
  'claude',
  'codex',
  'vscode',
  'copilot',
  'cursor',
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

export type Filter = {
  range: Range;
  tool: Tool | 'all';
  /** One model of `tool`; absent or 'all' for every model. */
  model?: string | 'all';
  /** One pit batch by name ('' is main); absent or null for every batch. */
  batch?: string | null;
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
  if (days == null) return startOfDay(first);
  // By the calendar: a day is 23 or 25 hours long where the clocks change.
  const d = new Date(startOfDay(now));
  d.setDate(d.getDate() - (days - 1));
  return d.getTime();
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
      (f.batch == null || (p.batch ?? '') === f.batch)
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
  /** Prompts in a pit commit. */
  committed: number;
  /** Distinct pit commits among them. */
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
    for (const [path, folder, added, removed, reverted] of p.files) {
      if (reverted) {
        t.reverted += 1;
        continue;
      }
      t.added += added;
      t.removed += removed;
      this.fileSet.add(`${folder ?? ''}\0${path}`);
    }
    if (p.commit) {
      t.committed += 1;
      this.commitSet.add(p.commit);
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

/** A pit batch's share of the usage. Main is the prompts in no made batch. */
export type BatchRow = {
  name: string;
  main: boolean;
  totals: Totals;
  tools: { tool: Tool; totals: Totals }[];
  last: number;
  /** Its prompts, newest first. */
  prompts: UsagePrompt[];
};

/** Per pit batch: main first, then the made ones, newest activity first. */
export function byBatch(prompts: UsagePrompt[]): BatchRow[] {
  const groups = new Map<string | null, UsagePrompt[]>();
  for (const p of prompts) {
    (groups.get(p.batch) ?? groups.set(p.batch, []).get(p.batch)!).push(p);
  }
  return [...groups.entries()]
    .map(([name, ps]) => ({
      name: name ?? 'main',
      main: name === null,
      totals: totals(ps),
      tools: byTool(ps),
      last: span(ps).last,
      prompts: [...ps].sort((a, b) => b.at - a.at),
    }))
    .sort((a, b) => Number(b.main) - Number(a.main) || b.last - a.last);
}

export type Unit = 'day' | 'week' | 'month';

export type Bucket = {
  start: number;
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
  /** The newest prompt that changed it: what opening the file shows. */
  latest: UsagePrompt | null;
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
        latest: null,
        toolSet: new Set<Tool>(),
      };
      r.prompts += 1;
      r.added += added;
      r.removed += removed;
      if (p.at >= r.last) r.latest = p;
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

// -- formatting --

const nf = new Intl.NumberFormat();

export const fmtInt = (n: number) => nf.format(Math.round(n));

/** 1,284 · 12.9k · 4.2M · 1.3B - compact past four digits. */
export function fmtCompact(n: number) {
  const a = Math.abs(n);
  if (a < 1e4) return fmtInt(n);
  // The unit goes by the rounded figure: 999,960 is 1.0M, not 1000.0k.
  const fits = (unit: number) => Number((a / unit).toFixed(1)) < 1000;
  if (fits(1e3)) return `${(n / 1e3).toFixed(1)}k`;
  if (fits(1e6)) return `${(n / 1e6).toFixed(1)}M`;
  return `${(n / 1e9).toFixed(1)}B`;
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

/**
 * Round axis ticks from 0 to at least `max`: 0 / 250 / 500 / 750. Every metric
 * is a count, so a step is a whole number: a fraction would print as the count
 * beside it (0, 0, 1, 1, 1).
 */
export function niceTicks(max: number, count = 4): number[] {
  if (!(max > 0)) return [0, 1];
  const raw = Math.max(1, max / count);
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step =
    [1, 2, 2.5, 5, 10].map(f => f * mag).find(s => s >= raw && Number.isInteger(s)) ?? 10 * mag;
  const ticks: number[] = [];
  for (let v = 0; v < max + step * 0.999; v += step) ticks.push(Math.round(v * 1e6) / 1e6);
  return ticks;
}
