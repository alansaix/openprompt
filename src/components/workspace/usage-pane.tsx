// The Usage tab: how each AI tool was used to build this project - totals,
// activity over time, per tool and model, and per pit batch, down to each
// batch's prompts. It shows the checked-out batch, as Captures does, or every
// batch. Nothing of git's: pit and git are kept apart.

import * as React from 'react';
import { createPortal } from 'react-dom';
import {
  CalendarIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  FolderGit2Icon,
  LayersIcon,
  RefreshCwIcon,
  RotateCcwIcon,
} from 'lucide-react';
import { toast } from 'sonner';

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { PaneEmpty, groupFileChanges, sourceMeta } from '@/components/workspace/shared';
import { ResizableCell, ToolbarSegment, topBarCellClass } from '@/components/project-picker';
import {
  METRIC_LABELS,
  RANGES,
  RANGE_LABELS,
  TOKEN_TOOLS,
  byBatch,
  byTool,
  filterPrompts,
  fmtAgo,
  fmtBucket,
  fmtCompact,
  fmtDate,
  fmtInt,
  fmtMetric,
  fmtMoment,
  metricOf,
  modelLabel,
  modelSeries,
  niceTicks,
  seriesByModel,
  shadedModels,
  timeline,
  toolColor,
  toolOf,
  topFiles,
  totals,
  type FileRow,
  type BatchRow,
  type Bucket,
  type Metric,
  type Range,
  type Tool,
  type ToolRow,
  type Totals,
  type Unit,
} from '@/lib/usage';
import { cn } from '@/lib/utils';
import { getUsage, resetUsage, windowOnScreen, type UsagePrompt, type UsageReport } from '@/store';

/** How often the open tab re-reads the report. */
const REFRESH_MS = 30_000;
const RANGE_KEY = 'openprompt:usage-range';
const METRIC_KEY = 'openprompt:usage-metric';
const SCOPE_KEY = 'openprompt:usage-scope';
/** The checked-out batch's usage, or every batch's. */
type Scope = 'batch' | 'all';
const SCOPES: Scope[] = ['batch', 'all'];

function stored<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v && (allowed as readonly string[]).includes(v) ? (v as T) : fallback;
  } catch {
    return fallback;
  }
}

function remember(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // a blocked store only loses the preference
  }
}

const METRICS: Metric[] = ['prompts', 'tokens', 'lines'];

/** Last report per project, so leaving Usage and coming back does not flash a spinner. */
const usageCache = new Map<string, UsageReport>();

export const toolLabel = (t: Tool) => (t === 'other' ? 'Other' : sourceMeta(t).label);

/** A tool's logo, or a dot of its colour when it has none. */
export function ToolMark({ tool, className }: { tool: Tool; className?: string }) {
  const size = cn('size-4 shrink-0', className);
  const meta = sourceMeta(tool);
  if (!meta.logo)
    return (
      <span
        className={cn(size, 'rounded-full')}
        style={{ background: toolColor(tool) }}
        aria-hidden
      />
    );
  return <img src={meta.logo} alt="" className={cn(size, meta.invertDark && 'dark:invert')} />;
}

/** One stacked series of the activity chart: a tool, or one model of a tool. */
type Seg = { key: string; label: string; color: string };

const toolSegs = (tools: Tool[]): Seg[] =>
  tools.map(t => ({ key: t, label: toolLabel(t), color: toolColor(t) }));

/** A tool's hue, lighter for each model down its list. */
const SHADES = [100, 70, 45, 26];
const shade = (t: Tool, i: number) =>
  `color-mix(in srgb, ${toolColor(t)} ${SHADES[Math.min(i, SHADES.length - 1)]}%, transparent)`;

/** Each tool's leading models as shades of its color, then the rest of that tool as one. */
function modelSegs(tools: ToolRow[]): Seg[] {
  return tools.flatMap(t => {
    const named = shadedModels(t);
    const segs = named.map((m, i) => ({
      key: modelSeries(t.tool, m),
      label: `${toolLabel(t.tool)} · ${modelLabel(m)}`,
      color: shade(t.tool, i),
    }));
    if (t.models.length > named.length)
      segs.push({
        key: t.tool,
        label: named.length ? `${toolLabel(t.tool)} · other` : toolLabel(t.tool),
        color: shade(t.tool, named.length ? SHADES.length - 1 : 0),
      });
    return segs;
  });
}

/** The color key beside a series' name: a rect, because the marks it keys are bars. */
function Swatch({ color }: { color: string }) {
  return (
    <span
      className="inline-block size-2.5 shrink-0 rounded-[3px]"
      style={{ background: color }}
      aria-hidden
    />
  );
}

type Props = {
  projectId: string;
  /** Show one prompt's file changes (the workspace's prompt pane). */
  onOpenPrompt: (prompt: UsagePrompt, folder: string | null) => void;
  /** The batch checked out in the Batches pane ('' is main); null until it is known. */
  checkedOut: string | null;
  /** The workspace top bar's slot for the batch tabs. */
  toolbar: HTMLElement | null;
};

export function UsagePane({ projectId, onOpenPrompt, checkedOut, toolbar }: Props) {
  const [report, setReport] = React.useState<UsageReport | null>(
    () => usageCache.get(projectId) ?? null
  );
  const [error, setError] = React.useState('');
  const [loading, setLoading] = React.useState(() => !usageCache.has(projectId));
  const [range, setRange] = React.useState<Range>(() => stored(RANGE_KEY, RANGES, 'all'));
  const [metric, setMetric] = React.useState<Metric>(() => stored(METRIC_KEY, METRICS, 'prompts'));
  const [tool, setToolOnly] = React.useState<Tool | 'all'>('all');
  /** One model of `tool`, or all of them. */
  const [model, setModel] = React.useState<string | 'all'>('all');
  const [scope, setScope] = React.useState<Scope>(() => stored(SCOPE_KEY, SCOPES, 'batch'));
  /** The batch the figures are cut to; null is every batch. */
  const batch = scope === 'batch' ? checkedOut : null;
  const setTool = (t: Tool | 'all', m: string | 'all' = 'all') => {
    setToolOnly(t);
    setModel(m);
  };
  const [confirmReset, setConfirmReset] = React.useState(false);

  const load = React.useCallback(() => {
    const quiet = usageCache.has(projectId);
    if (!quiet) setLoading(true);
    return getUsage(projectId)
      .then(r => {
        usageCache.set(projectId, r);
        setReport(r);
        setError('');
      })
      .catch(e => setError(String(e)))
      .finally(() => setLoading(false));
  }, [projectId]);

  React.useEffect(() => {
    const cached = usageCache.get(projectId) ?? null;
    setReport(cached);
    setLoading(!cached);
    setTool('all');
    void load();
    // Not while the window is in the tray: no one is looking.
    const t = setInterval(
      () =>
        void windowOnScreen().then(on => {
          if (on) void load();
        }),
      REFRESH_MS
    );
    return () => clearInterval(t);
  }, [load]);

  const now = report?.generatedAt ?? Date.now();
  const all = report?.prompts ?? [];
  const shown = React.useMemo(
    () => filterPrompts(all, { range, tool, model, batch }, now),
    [all, range, tool, model, batch, now]
  );
  const toolChoices = React.useMemo(() => byTool(all), [all]);

  if (!report) {
    return (
      <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-6 text-sm text-muted-foreground">
        {error ? (
          <>
            <p className="text-destructive">{error}</p>
            <Button variant="outline" size="sm" onClick={() => void load()}>
              Try again
            </Button>
          </>
        ) : (
          <p>Reading this project's usage…</p>
        )}
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Top bar, as Batches lays it out: which prompts, then the actions. The
          filter row below only changes how they are shown. */}
      {toolbar &&
        createPortal(
          <>
            {checkedOut !== null && (
              <ResizableCell id="usage-scope" min={184} initial={188} max={300}>
                <div className="flex h-full shrink-0 items-center border-r bg-card px-2">
                  <Segmented
                    label="Batches"
                    value={scope}
                    options={SCOPES}
                    labels={{ batch: 'This batch', all: 'All batches' }}
                    titles={{
                      batch: `${checkedOut || 'main'}, the checked-out batch`,
                      all: 'Every batch of this project',
                    }}
                    onChange={v => {
                      setScope(v);
                      remember(SCOPE_KEY, v);
                    }}
                  />
                </div>
              </ResizableCell>
            )}
            <ResizableCell id="usage-refresh" min={88} initial={112} max={220}>
              <button
                type="button"
                className={topBarCellClass}
                disabled={loading}
                title={`Updated ${fmtAgo(report.generatedAt, Date.now())}`}
                onClick={() => void load()}
              >
                <ToolbarSegment compact label="Refresh" className="pointer-events-none">
                  <RefreshCwIcon
                    className={cn('size-4 shrink-0 opacity-70', loading && 'animate-spin')}
                  />
                  <span className="min-w-0 truncate">Refresh</span>
                </ToolbarSegment>
              </button>
            </ResizableCell>
            <ResizableCell id="usage-reset" min={112} initial={136} max={240}>
              <button
                type="button"
                className={topBarCellClass}
                title="Usage counts from now. Prompts and batches stay."
                onClick={() => setConfirmReset(true)}
              >
                <ToolbarSegment compact label="Reset" className="pointer-events-none">
                  <RotateCcwIcon className="size-4 shrink-0 opacity-70" />
                  <span className="min-w-0 truncate">Reset usage</span>
                </ToolbarSegment>
              </button>
            </ResizableCell>
          </>,
          toolbar
        )}
      {/* One filter row; every figure below is this slice. */}
      <div className="flex h-11 shrink-0 items-center gap-2 overflow-x-auto overscroll-x-contain border-b bg-card px-3 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
        <RangeFilter
          value={range}
          onChange={r => {
            setRange(r);
            remember(RANGE_KEY, r);
          }}
        />
        <ToolFilter value={tool} model={model} options={toolChoices} onChange={setTool} />
        <div className="ml-auto shrink-0">
          <Segmented
            label="Measure"
            value={metric}
            options={METRICS}
            labels={{ prompts: 'Prompts', tokens: 'Tokens', lines: 'Lines' }}
            titles={METRIC_LABELS}
            onChange={m => {
              setMetric(m);
              remember(METRIC_KEY, m);
            }}
          />
        </div>
      </div>
      <AlertDialog open={confirmReset} onOpenChange={setConfirmReset}>
        <AlertDialogContent className="data-[size=default]:sm:max-w-md">
          <AlertDialogHeader>
            <AlertDialogTitle>Reset this project&apos;s usage?</AlertDialogTitle>
            <AlertDialogDescription>
              Usage counts from now. Prompts and batches stay. This cannot be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9 bg-destructive text-white hover:bg-destructive/90"
              onClick={() =>
                resetUsage(projectId)
                  .then(() => {
                    toast('Usage reset for this project');
                    return load();
                  })
                  .catch(e => toast.error(String(e)))
              }
            >
              Reset usage
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {/* A refetch keeps the frame: the last render dims, nothing jumps. */}
        <div
          className={cn(
            // sized by the pane, not the window: the sidebar takes a third of it
            '@container flex w-full max-w-6xl flex-col gap-4 px-4 py-6 transition-opacity md:px-8',
            loading && 'opacity-70'
          )}
        >
          <header className="px-1">
            <h1 className="text-xl font-semibold tracking-tight">Usage</h1>
            <p className="mt-1 text-sm text-muted-foreground">
              {report.countedFrom && all.length > 0
                ? `What your AI tools did in this project since ${fmtMoment(report.countedFrom)}, when usage was reset.`
                : 'What your AI tools did in this project: prompts, tokens, and code changed.'}
            </p>
          </header>
          {all.length === 0 && report.countedFrom ? (
            <PaneEmpty
              title="No AI usage since the reset"
              description={`Counting from ${fmtMoment(report.countedFrom)}.`}
            />
          ) : all.length === 0 ? (
            <PaneEmpty
              title="No AI usage yet"
              description="Prompts from your AI tools show up here."
            />
          ) : shown.length === 0 ? (
            <PaneEmpty
              title="Nothing in this slice"
              description="No prompts match this batch, time range, tool and model."
            >
              <Button
                variant="outline"
                size="sm"
                onClick={() => {
                  setRange('all');
                  setTool('all');
                  setScope('all');
                }}
              >
                Show everything
              </Button>
            </PaneEmpty>
          ) : (
            <Dashboard
              report={report}
              prompts={shown}
              range={range}
              metric={metric}
              now={now}
              onTool={(t, m = 'all') =>
                tool === t && model === m ? setTool('all') : setTool(t, m)
              }
              onOpenPrompt={onOpenPrompt}
            />
          )}
        </div>
      </div>
    </div>
  );
}

function Dashboard({
  report,
  prompts,
  range,
  metric,
  now,
  onTool,
  onOpenPrompt,
}: {
  report: UsageReport;
  prompts: UsagePrompt[];
  range: Range;
  metric: Metric;
  now: number;
  onTool: (t: Tool, model?: string) => void;
  onOpenPrompt: Props['onOpenPrompt'];
}) {
  const [split, setSplit] = React.useState<Split>('tool');
  const t = React.useMemo(() => totals(prompts), [prompts]);
  const tools = React.useMemo(() => byTool(prompts), [prompts]);
  const batches = React.useMemo(() => byBatch(prompts), [prompts]);
  const series = React.useMemo(
    () => timeline(prompts, range, now, split === 'model' ? seriesByModel(tools) : undefined),
    [prompts, range, now, split, tools]
  );
  const fileGroups = React.useMemo(() => {
    const rows = topFiles(prompts, report, Number.MAX_SAFE_INTEGER);
    return groupFileChanges(rows).map(g => ({ ...g, items: g.items.slice(0, 12) }));
  }, [prompts, report]);
  const present = tools.map(x => x.tool);
  const segs = split === 'model' ? modelSegs(tools) : toolSegs(present);
  const untracked = present.filter(x => !TOKEN_TOOLS.has(x));

  return (
    <>
      <div className="grid grid-cols-2 gap-3 @3xl:grid-cols-4">
        <Stat
          label="Prompts"
          value={fmtInt(t.prompts)}
          sub={`across ${tools.length} ${tools.length === 1 ? 'tool' : 'tools'}`}
        />
        <Stat
          label="Tokens"
          value={t.tallied ? fmtCompact(t.tokens) : '-'}
          sub={
            t.tallied
              ? `${fmtCompact(t.output)} output · ${fmtCompact(t.cacheRead)} cached`
              : 'Not reported by these tools'
          }
          title={
            t.tallied < t.prompts
              ? `Token counts for ${fmtInt(t.tallied)} of ${fmtInt(t.prompts)} prompts - the rest come from tools that log none, or from before counting began.`
              : undefined
          }
        />
        <Stat
          label="Code changed"
          value={
            t.added + t.removed === 0 ? (
              '-'
            ) : (
              <span>
                <span className="text-gh-added">+{fmtCompact(t.added)}</span>{' '}
                <span className="text-gh-deleted">−{fmtCompact(t.removed)}</span>
              </span>
            )
          }
          title={`${fmtInt(t.added)} lines added, ${fmtInt(t.removed)} removed`}
          sub={
            t.files
              ? `${fmtInt(t.files)} ${t.files === 1 ? 'file' : 'files'}${t.reverted ? ` · ${fmtInt(t.reverted)} reverted` : ''}`
              : t.reverted
                ? `${fmtInt(t.reverted)} reverted`
                : 'No file changes'
          }
        />
        <Stat
          label="Committed"
          value={`${fmtInt(t.committed)} of ${fmtInt(t.prompts)}`}
          sub={
            t.commits
              ? `prompts, in ${fmtInt(t.commits)} pit ${t.commits === 1 ? 'commit' : 'commits'}`
              : 'Nothing committed in pit yet'
          }
        />
      </div>

      <Section
        title="Activity"
        description={`${METRIC_LABELS[metric]} per ${series.unit}, by ${split}`}
      >
        <ActivityChart
          buckets={series.buckets}
          unit={series.unit}
          metric={metric}
          segs={segs}
          split={split}
          onSplit={setSplit}
          now={now}
        />
        {metric === 'tokens' && untracked.length > 0 && (
          <p className="px-4 pb-3 text-xs text-muted-foreground">
            {untracked.map(toolLabel).join(' and ')} {untracked.length === 1 ? 'logs' : 'log'} no
            tokens.
          </p>
        )}
      </Section>

      <Section title="By tool and model" description="Click one to see only its work">
        <ToolTable rows={tools} total={t} metric={metric} onTool={onTool} />
      </Section>

      <Section
        title="By batch"
        description="Click a batch to see its prompts"
        action={<Legend segs={toolSegs(present)} />}
      >
        <BatchTable
          rows={batches}
          report={report}
          metric={metric}
          now={now}
          onOpenPrompt={onOpenPrompt}
        />
      </Section>

      <Section
        title="Most-changed files"
        description={
          fileGroups.some(g => g.label)
            ? "Where the AI's edits landed, by repository · click a file to open its newest prompt"
            : "Where the AI's edits landed · click a file to open its newest prompt"
        }
      >
        <FileList groups={fileGroups} now={now} onOpenPrompt={onOpenPrompt} />
      </Section>
    </>
  );
}

function Stat({
  label,
  value,
  sub,
  title,
}: {
  label: string;
  value: React.ReactNode;
  sub?: string;
  title?: string;
}) {
  return (
    <div
      className="flex min-w-0 flex-col gap-1 rounded-xl border bg-card px-4 py-3.5"
      title={title}
    >
      <p className="text-sm text-muted-foreground">{label}</p>
      <p className="truncate text-2xl leading-tight font-semibold tracking-tight tabular-nums">
        {value}
      </p>
      {sub && <p className="truncate text-xs text-muted-foreground">{sub}</p>}
    </div>
  );
}

function Section({
  title,
  description,
  action,
  className,
  children,
}: {
  title: string;
  description?: string;
  action?: React.ReactNode;
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <section className={cn('flex min-w-0 flex-col rounded-xl border bg-card', className)}>
      <div className="flex flex-wrap items-start justify-between gap-x-3 gap-y-2 px-4 pt-3.5 pb-2">
        <div className="min-w-0">
          <h3 className="text-sm font-medium">{title}</h3>
          {description && <p className="mt-0.5 text-sm text-muted-foreground">{description}</p>}
        </div>
        {action}
      </div>
      {children}
    </section>
  );
}

function Segmented<T extends string>({
  label,
  value,
  options,
  labels,
  titles,
  onChange,
}: {
  label: string;
  value: T;
  options: readonly T[];
  labels: Record<T, string>;
  titles?: Record<T, string>;
  onChange: (v: T) => void;
}) {
  return (
    <div
      role="radiogroup"
      aria-label={label}
      className="flex h-8 shrink-0 items-center rounded-lg border bg-background p-0.5"
    >
      {options.map(o => (
        <button
          key={o}
          type="button"
          role="radio"
          aria-checked={o === value}
          title={titles?.[o]}
          className={cn(
            'h-full rounded-md px-2.5 text-sm whitespace-nowrap transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50',
            o === value
              ? 'bg-row-selected font-medium text-foreground'
              : 'text-muted-foreground hover:text-foreground'
          )}
          onClick={() => onChange(o)}
        >
          {labels[o]}
        </button>
      ))}
    </div>
  );
}

const filterTrigger =
  'flex h-8 shrink-0 items-center gap-1.5 rounded-lg border bg-background px-2.5 text-sm outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50';

function RangeFilter({ value, onChange }: { value: Range; onChange: (r: Range) => void }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={<button type="button" className={filterTrigger} aria-label="Time range" />}
      >
        <CalendarIcon className="size-3.5 opacity-70" />
        <span className="truncate">{RANGE_LABELS[value]}</span>
        <ChevronDownIcon className="size-3.5 opacity-50" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-44">
        {RANGES.map(r => (
          <DropdownMenuItem key={r} onClick={() => onChange(r)}>
            {RANGE_LABELS[r]}
            {value === r && <CheckIcon className="ml-auto" />}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function ToolFilter({
  value,
  model,
  options,
  onChange,
}: {
  value: Tool | 'all';
  model: string | 'all';
  options: ToolRow[];
  onChange: (t: Tool | 'all', model?: string) => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <button
            type="button"
            className={cn(filterTrigger, 'max-w-72', value !== 'all' && 'bg-row-selected')}
          />
        }
      >
        {value !== 'all' && <ToolMark tool={value} />}
        <span className="truncate">
          {value === 'all'
            ? 'All tools'
            : model === 'all'
              ? toolLabel(value)
              : `${toolLabel(value)} · ${modelLabel(model)}`}
        </span>
        <ChevronDownIcon className="size-3.5 opacity-50" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="max-h-96 w-64 overflow-y-auto">
        <DropdownMenuItem onClick={() => onChange('all')}>
          <span className="size-4" />
          All tools
          {value === 'all' && <CheckIcon className="ml-auto" />}
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        {options.map(({ tool: t, models }) => (
          <React.Fragment key={t}>
            <DropdownMenuItem onClick={() => onChange(t)}>
              <ToolMark tool={t} />
              {toolLabel(t)}
              {value === t && model === 'all' && <CheckIcon className="ml-auto" />}
            </DropdownMenuItem>
            {models.map(
              m =>
                m.model && (
                  <DropdownMenuItem key={m.model} onClick={() => onChange(t, m.model!)}>
                    <span className="size-4" />
                    <span className="truncate text-muted-foreground" title={m.model}>
                      {modelLabel(m.model)}
                    </span>
                    {value === t && model === m.model && <CheckIcon className="ml-auto" />}
                  </DropdownMenuItem>
                )
            )}
          </React.Fragment>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function Legend({ segs }: { segs: Seg[] }) {
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
      {segs.map(s => (
        <span key={s.key} className="flex items-center gap-1.5">
          <Swatch color={s.color} />
          {s.label}
        </span>
      ))}
    </div>
  );
}

/** Measure `ref` while `active`. Switching to the table unmounts the node; the effect must run again when the chart returns, or a detached observer leaves the width at 0 and the chart stays blank. */
function useWidth<T extends HTMLElement>(active: boolean) {
  const ref = React.useRef<T>(null);
  const [width, setWidth] = React.useState(0);
  React.useLayoutEffect(() => {
    const el = ref.current;
    if (!el || !active) return;
    const measure = () => {
      if (!el.isConnected) return;
      setWidth(Math.floor(el.getBoundingClientRect().width));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [active]);
  return [ref, width] as const;
}

/** A bar whose top corners are rounded and whose base is square. */
function topRounded(x: number, y: number, w: number, h: number, r: number) {
  const rr = Math.max(0, Math.min(r, w / 2, h));
  return `M${x},${y + h}V${y + rr}A${rr},${rr} 0 0 1 ${x + rr},${y}H${x + w - rr}A${rr},${rr} 0 0 1 ${x + w},${y + rr}V${y + h}Z`;
}

function bucketTitle(b: Bucket, unit: Unit, now: number) {
  if (unit === 'day')
    return new Date(b.start).toLocaleDateString(undefined, {
      weekday: 'short',
      month: 'short',
      day: 'numeric',
    });
  if (unit === 'week') return `Week of ${fmtDate(b.start, now)}`;
  return new Date(b.start).toLocaleDateString(undefined, { month: 'long', year: 'numeric' });
}

const PLOT_H = 150;
const AXIS_H = 22;
const TOP_PAD = 8;
const GUTTER = 44;
/** The surface gap between stacked segments. */
const GAP = 2;

/** What the activity chart stacks its bars by. */
type Split = 'tool' | 'model';

function ActivityChart({
  buckets,
  unit,
  metric,
  segs,
  split,
  onSplit,
  now,
}: {
  buckets: Bucket[];
  unit: Unit;
  metric: Metric;
  /** The series, bottom of the stack first. */
  segs: Seg[];
  split: Split;
  onSplit: (s: Split) => void;
  now: number;
}) {
  const [asTable, setAsTable] = React.useState(false);
  const [ref, width] = useWidth<HTMLDivElement>(!asTable);
  const [hover, setHover] = React.useState<number | null>(null);
  const values = buckets.map(b => metricOf(b.total, metric));
  const ticks = niceTicks(Math.max(0, ...values));
  const top = ticks[ticks.length - 1] || 1;
  const plotW = Math.max(0, width - GUTTER - 4);
  const band = buckets.length ? plotW / buckets.length : 0;
  // Thin marks: never wider than 24px, never touching the neighbour.
  const barW = Math.max(1, Math.min(24, band * 0.7, band - GAP));
  const y = (v: number) => TOP_PAD + PLOT_H - (v / top) * PLOT_H;
  const every = Math.max(1, Math.ceil(buckets.length / Math.max(1, Math.floor(plotW / 72))));
  const hovered = hover == null ? null : buckets[hover];

  const move = (dir: number) =>
    setHover(h => Math.min(buckets.length - 1, Math.max(0, (h ?? buckets.length - 1) + dir)));

  return (
    <div className="relative px-4 pb-3">
      <div className="mb-2 flex items-start justify-between gap-3">
        <Legend segs={segs} />
        <div className="flex shrink-0 items-center gap-2">
          <Segmented
            label="Split activity by"
            value={split}
            options={['tool', 'model']}
            labels={{ tool: 'Tool', model: 'Model' }}
            onChange={onSplit}
          />
          <Segmented
            label="Activity view"
            value={asTable ? 'table' : 'chart'}
            options={['chart', 'table']}
            labels={{ chart: 'Chart', table: 'Table' }}
            onChange={v => setAsTable(v === 'table')}
          />
        </div>
      </div>
      {asTable ? (
        <BucketTable buckets={buckets} unit={unit} metric={metric} segs={segs} now={now} />
      ) : (
        <div ref={ref} className="relative w-full">
          {width > 0 && (
            <svg
              width={width}
              height={TOP_PAD + PLOT_H + AXIS_H}
              role="img"
              aria-label={`${METRIC_LABELS[metric]} per ${unit}. Arrow keys step through the ${unit}s.`}
              tabIndex={0}
              className="block outline-none focus-visible:ring-3 focus-visible:ring-ring/50 rounded-md"
              onFocus={() => setHover(h => h ?? buckets.length - 1)}
              onBlur={() => setHover(null)}
              onKeyDown={e => {
                if (e.key === 'ArrowLeft') move(-1);
                else if (e.key === 'ArrowRight') move(1);
                else return;
                e.preventDefault();
              }}
              onPointerLeave={() => setHover(null)}
            >
              {ticks.map(v => (
                <g key={v}>
                  <line
                    x1={GUTTER}
                    x2={width}
                    y1={Math.round(y(v)) + 0.5}
                    y2={Math.round(y(v)) + 0.5}
                    stroke="var(--border)"
                    strokeOpacity={v === 0 ? 1 : 0.6}
                  />
                  <text
                    x={GUTTER - 8}
                    y={y(v)}
                    dy="0.32em"
                    textAnchor="end"
                    className="fill-muted-foreground text-[11px] tabular-nums"
                  >
                    {fmtMetric(v, metric)}
                  </text>
                </g>
              ))}
              {buckets.map((b, i) => {
                const x = GUTTER + i * band + (band - barW) / 2;
                const parts = segs
                  .map(s => ({
                    s,
                    v: b.parts[s.key] ? metricOf(b.parts[s.key]!, metric) : 0,
                  }))
                  .filter(p => p.v > 0);
                let acc = 0;
                return (
                  <g
                    key={b.start}
                    opacity={hover == null || hover === i ? 1 : 0.45}
                    className="transition-opacity"
                  >
                    {parts.map((p, j) => {
                      let y1 = y(acc);
                      acc += p.v;
                      let y0 = y(acc);
                      if (j > 0) y1 -= GAP / 2;
                      if (j < parts.length - 1) y0 += GAP / 2;
                      const h = y1 - y0;
                      if (h < 0.5) return null;
                      return j === parts.length - 1 ? (
                        <path key={p.s.key} d={topRounded(x, y0, barW, h, 4)} fill={p.s.color} />
                      ) : (
                        <rect key={p.s.key} x={x} y={y0} width={barW} height={h} fill={p.s.color} />
                      );
                    })}
                    {/* The whole column band is the hit target, not the painted bar. */}
                    <rect
                      x={GUTTER + i * band}
                      y={TOP_PAD}
                      width={band}
                      height={PLOT_H}
                      fill="transparent"
                      onPointerEnter={() => setHover(i)}
                    />
                    {(buckets.length - 1 - i) % every === 0 && (
                      <text
                        x={GUTTER + i * band + band / 2}
                        y={TOP_PAD + PLOT_H + 15}
                        textAnchor="middle"
                        className="fill-muted-foreground text-[11px]"
                      >
                        {fmtBucket(b.start, unit, now)}
                      </text>
                    )}
                  </g>
                );
              })}
            </svg>
          )}
          {hovered && hover != null && (
            <ChartTooltip
              bucket={hovered}
              segs={segs}
              unit={unit}
              metric={metric}
              now={now}
              x={GUTTER + hover * band + band / 2}
              clear={barW / 2 + 8}
              width={width}
            />
          )}
        </div>
      )}
    </div>
  );
}

function ChartTooltip({
  bucket,
  segs,
  unit,
  metric,
  now,
  x,
  clear,
  width,
}: {
  bucket: Bucket;
  segs: Seg[];
  unit: Unit;
  metric: Metric;
  now: number;
  /** Center of the hovered column, and how far to keep from it. */
  x: number;
  clear: number;
  width: number;
}) {
  const TIP_W = 240;
  // Beside the column, never over it: right of it while there is room.
  const left = x + clear + TIP_W <= width ? x + clear : Math.max(0, x - clear - TIP_W);
  // top of the stack first, as it is drawn
  const rows = [...segs]
    .reverse()
    .map(s => ({ s, v: bucket.parts[s.key] ? metricOf(bucket.parts[s.key]!, metric) : 0 }))
    .filter(r => r.v > 0);
  return (
    <div
      className="pointer-events-none absolute top-0 z-10 rounded-lg border bg-popover px-3 py-2 text-sm text-popover-foreground shadow-md"
      style={{ left, width: TIP_W }}
      role="status"
    >
      <p className="text-xs text-muted-foreground">{bucketTitle(bucket, unit, now)}</p>
      <p className="font-semibold tabular-nums">
        {fmtMetric(metricOf(bucket.total, metric), metric)}{' '}
        <span className="font-normal text-muted-foreground">
          {METRIC_LABELS[metric].toLowerCase()}
        </span>
      </p>
      {rows.length > 0 && (
        <div className="mt-1.5 space-y-0.5">
          {rows.map(r => (
            <div key={r.s.key} className="flex items-center gap-2">
              <span className="h-0.5 w-3 shrink-0 rounded-full" style={{ background: r.s.color }} />
              <span className="font-medium tabular-nums">{fmtMetric(r.v, metric)}</span>
              <span className="truncate text-muted-foreground">{r.s.label}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

const th = 'px-3 py-2 text-left text-xs font-normal whitespace-nowrap text-muted-foreground';
const thNum = cn(th, 'text-right');
const td = 'px-3 py-2 align-middle';
const tdNum = cn(td, 'text-right tabular-nums whitespace-nowrap');
/** Secondary columns that give way when the pane is narrow (container widths). */
const NARROW_HIDE = 'hidden @2xl:table-cell';
const WIDE_ONLY = 'hidden @3xl:table-cell';

function BucketTable({
  buckets,
  unit,
  metric,
  segs,
  now,
}: {
  buckets: Bucket[];
  unit: Unit;
  metric: Metric;
  segs: Seg[];
  now: number;
}) {
  const rows = buckets.filter(b => b.total.prompts > 0).reverse();
  return (
    <div className="max-h-80 overflow-auto rounded-lg border">
      <table className="w-full text-sm">
        <thead className="sticky top-0 bg-card">
          <tr className="border-b">
            <th className={th}>{unit === 'day' ? 'Day' : unit === 'week' ? 'Week' : 'Month'}</th>
            {segs.map(s => (
              <th key={s.key} className={thNum}>
                {s.label}
              </th>
            ))}
            <th className={thNum}>Total</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(b => (
            <tr key={b.start} className="border-b last:border-0">
              <td className={cn(td, 'whitespace-nowrap')}>{bucketTitle(b, unit, now)}</td>
              {segs.map(({ key }) => (
                <td key={key} className={tdNum}>
                  {!b.parts[key] ? (
                    ''
                  ) : metric === 'tokens' && !b.parts[key]!.tallied ? (
                    // a tool that logs no tokens used some; "0" would say it used none
                    <span className="text-muted-foreground">-</span>
                  ) : (
                    fmtMetric(metricOf(b.parts[key]!, metric), metric)
                  )}
                </td>
              ))}
              <td className={cn(tdNum, 'font-medium')}>
                {fmtMetric(metricOf(b.total, metric), metric)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Lines({ added, removed }: { added: number; removed: number }) {
  if (!added && !removed) return <span className="text-muted-foreground">-</span>;
  return (
    <span className="tabular-nums">
      <span className="text-gh-added">+{fmtInt(added)}</span>{' '}
      <span className="text-gh-deleted">−{fmtInt(removed)}</span>
    </span>
  );
}

function Tokens({ t, tool }: { t: Totals; tool?: Tool }) {
  if (t.tallied === 0)
    return (
      <span
        className="text-muted-foreground"
        title={
          tool && !TOKEN_TOOLS.has(tool)
            ? `${toolLabel(tool)} doesn't log token counts`
            : 'No token counts for these prompts'
        }
      >
        -
      </span>
    );
  return <span title={`${fmtInt(t.tokens)} tokens`}>{fmtCompact(t.tokens)}</span>;
}

function ToolTable({
  rows,
  total,
  metric,
  onTool,
}: {
  rows: ToolRow[];
  total: Totals;
  metric: Metric;
  onTool: (t: Tool, model?: string) => void;
}) {
  const whole = metricOf(total, metric) || 1;
  /** The figures of a tool's row, and of each model's row under it. */
  const cells = (tool: Tool, t: Totals, color: string) => {
    const share = metricOf(t, metric) / whole;
    return (
      <>
        <td className={tdNum}>{fmtInt(t.prompts)}</td>
        <td className={tdNum}>
          <Tokens t={t} tool={tool} />
        </td>
        <td className={tdNum}>
          <Lines added={t.added} removed={t.removed} />
        </td>
        <td className={cn(tdNum, NARROW_HIDE)}>{t.files ? fmtInt(t.files) : '-'}</td>
        <td className={cn(tdNum, NARROW_HIDE)}>
          {fmtInt(t.committed)}/{fmtInt(t.prompts)}
        </td>
        <td className={cn(td, 'pr-4')}>
          <span className="flex items-center gap-2">
            <span className="h-2 min-w-0 flex-1">
              <span
                className="block h-full rounded-r-[3px]"
                style={{
                  width: `${Math.max(share * 100, share > 0 ? 2 : 0)}%`,
                  background: color,
                }}
              />
            </span>
            <span className="w-9 shrink-0 text-right text-xs text-muted-foreground tabular-nums">
              {Math.round(share * 100)}%
            </span>
          </span>
        </td>
      </>
    );
  };
  return (
    <div className="overflow-x-auto pb-2">
      <table className="w-full text-sm">
        <thead>
          <tr className="border-b">
            <th className={cn(th, 'pl-4')}>Tool / model</th>
            <th className={thNum}>Prompts</th>
            <th className={thNum}>Tokens</th>
            <th className={thNum}>Lines</th>
            <th className={cn(thNum, NARROW_HIDE)}>Files</th>
            <th
              className={cn(thNum, NARROW_HIDE)}
              title="Prompts in a pit commit, of all its prompts"
            >
              Committed
            </th>
            <th className={cn(th, 'w-32 pr-4')}>Share of {METRIC_LABELS[metric].toLowerCase()}</th>
          </tr>
        </thead>
        <tbody className="[&>tr:last-child]:border-0">
          {rows.map(({ tool, totals: t, models }) => (
            <React.Fragment key={tool}>
              <tr
                className="cursor-pointer border-b hover:bg-muted/50"
                onClick={() => onTool(tool)}
              >
                <td className={cn(td, 'pl-4')}>
                  <span className="flex items-center gap-2 whitespace-nowrap">
                    <ToolMark tool={tool} />
                    {toolLabel(tool)}
                  </span>
                </td>
                {cells(tool, t, toolColor(tool))}
              </tr>
              {/* A tool that names no model is its own row and nothing more. */}
              {models.some(m => m.model) &&
                models.map((m, i) => (
                  <tr
                    key={m.model ?? ''}
                    className={cn(
                      'border-b text-muted-foreground',
                      m.model && 'cursor-pointer hover:bg-muted/50'
                    )}
                    onClick={m.model ? () => onTool(tool, m.model!) : undefined}
                  >
                    <td className={cn(td, 'max-w-64 truncate pl-10')} title={m.model ?? undefined}>
                      {m.model ? modelLabel(m.model) : 'Model not reported'}
                    </td>
                    {cells(tool, m.totals, shade(tool, m.model ? i : SHADES.length - 1))}
                  </tr>
                ))}
            </React.Fragment>
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** Each tool's share of a batch's measure, as one bar split by surface gaps. */
function MixBar({ tools, metric }: { tools: { tool: Tool; totals: Totals }[]; metric: Metric }) {
  const parts = tools
    .map(t => ({ tool: t.tool, v: metricOf(t.totals, metric) }))
    .filter(p => p.v > 0);
  const sum = parts.reduce((n, p) => n + p.v, 0);
  if (!sum) return <span className="block h-2 rounded-full bg-muted" />;
  return (
    <span
      className="flex h-2 w-full gap-[2px] overflow-hidden rounded-full"
      title={parts.map(p => `${toolLabel(p.tool)} ${Math.round((p.v / sum) * 100)}%`).join(' · ')}
    >
      {parts.map(p => (
        <span
          key={p.tool}
          className="min-w-[2px]"
          style={{ flexGrow: p.v, background: toolColor(p.tool) }}
        />
      ))}
    </span>
  );
}

/** Usage per pit batch, each opening onto its prompts. Nothing of git's: a batch is a name for some prompts. */
function BatchTable({
  rows,
  report,
  metric,
  now,
  onOpenPrompt,
}: {
  rows: BatchRow[];
  report: UsageReport;
  metric: Metric;
  now: number;
  onOpenPrompt: Props['onOpenPrompt'];
}) {
  const [open, setOpen] = React.useState<string | null>(null);
  return (
    <div className="overflow-x-auto pb-2">
      <table className="w-full text-sm">
        <thead>
          <tr className="border-b">
            <th className={cn(th, 'pl-4')}>Batch</th>
            <th className={cn(th, 'w-28')}>Tools</th>
            <th className={thNum}>Prompts</th>
            <th className={cn(thNum, NARROW_HIDE)}>Tokens</th>
            <th className={cn(thNum, WIDE_ONLY)}>Lines</th>
            <th className={thNum} title="Pit commits holding these prompts">
              Commits
            </th>
            <th className={thNum}>Last activity</th>
            <th className="w-8" aria-hidden />
          </tr>
        </thead>
        <tbody>
          {rows.map(r => {
            const key = r.main ? '' : r.name;
            const shown = open === key;
            return (
              <React.Fragment key={key}>
                <tr
                  className="cursor-pointer border-b last:border-0 hover:bg-muted/50"
                  aria-expanded={shown}
                  onClick={() => setOpen(shown ? null : key)}
                >
                  <td className={cn(td, 'max-w-80 pl-4')}>
                    <span className="flex min-w-0 items-center gap-1.5">
                      <LayersIcon className="size-3.5 shrink-0 opacity-60" />
                      <span className="min-w-0 truncate font-medium" title={r.name}>
                        {r.name}
                      </span>
                    </span>
                  </td>
                  <td className={td}>
                    <MixBar tools={r.tools} metric={metric} />
                  </td>
                  <td className={tdNum}>{fmtInt(r.totals.prompts)}</td>
                  <td className={cn(tdNum, NARROW_HIDE)}>
                    <Tokens t={r.totals} />
                  </td>
                  <td className={cn(tdNum, WIDE_ONLY)}>
                    <Lines added={r.totals.added} removed={r.totals.removed} />
                  </td>
                  <td className={tdNum}>{r.totals.commits ? fmtInt(r.totals.commits) : '-'}</td>
                  <td
                    className={cn(tdNum, 'text-muted-foreground')}
                    title={new Date(r.last).toLocaleString()}
                  >
                    {fmtAgo(r.last, now)}
                  </td>
                  <td className="pr-3">
                    <ChevronRightIcon
                      className={cn(
                        'size-3.5 opacity-40 transition-transform',
                        shown && 'rotate-90'
                      )}
                    />
                  </td>
                </tr>
                {shown && (
                  <tr className="border-b last:border-0">
                    <td colSpan={8} className="px-2 pb-2">
                      <PromptList
                        prompts={r.prompts}
                        report={report}
                        now={now}
                        onOpen={onOpenPrompt}
                      />
                    </td>
                  </tr>
                )}
              </React.Fragment>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function PromptRow({
  p,
  report,
  now,
  onOpen,
}: {
  p: UsagePrompt;
  report: UsageReport;
  now: number;
  onOpen: Props['onOpenPrompt'];
}) {
  const tool = toolOf(p.source);
  const kept = p.files.filter(f => !f[4]);
  const added = kept.reduce((n, f) => n + f[2], 0);
  const removed = kept.reduce((n, f) => n + f[3], 0);
  const tokens = p.input + p.output + p.cacheRead + p.cacheWrite;
  return (
    <li>
      <button
        type="button"
        className="flex w-full min-w-0 items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-muted/60"
        title="Open this prompt's file changes"
        onClick={() => onOpen(p, p.folder == null ? null : (report.folders[p.folder] ?? null))}
      >
        <ToolMark tool={tool} className="size-3.5" />
        <span className="min-w-0 flex-1 truncate">{p.text}</span>
        {p.model && (
          <span
            className="hidden max-w-40 shrink-0 truncate text-xs text-muted-foreground @2xl:inline"
            title={p.model}
          >
            {modelLabel(p.model)}
          </span>
        )}
        {p.tallied && tokens > 0 && (
          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
            {fmtCompact(tokens)} tok
          </span>
        )}
        <span className="shrink-0 text-xs">
          {kept.length ? (
            <Lines added={added} removed={removed} />
          ) : (
            <span className="text-muted-foreground">no files</span>
          )}
        </span>
        <span className="w-16 shrink-0 text-right text-xs text-muted-foreground">
          {fmtAgo(p.at, now)}
        </span>
      </button>
    </li>
  );
}

/** Prompts listed under one batch before the rest fold away. */
const PROMPTS_SHOWN = 4;

function PromptList({
  prompts,
  report,
  now,
  onOpen,
}: {
  prompts: UsagePrompt[];
  report: UsageReport;
  now: number;
  onOpen: Props['onOpenPrompt'];
}) {
  const [all, setAll] = React.useState(false);
  const shown = all ? prompts : prompts.slice(0, PROMPTS_SHOWN);
  return (
    <ul className="space-y-0.5">
      {shown.map(p => (
        <PromptRow key={p.id} p={p} report={report} now={now} onOpen={onOpen} />
      ))}
      {prompts.length > PROMPTS_SHOWN && (
        <li>
          <button
            type="button"
            className="px-2 py-1 text-xs text-muted-foreground hover:text-foreground"
            onClick={() => setAll(v => !v)}
          >
            {all ? 'Show fewer' : `${prompts.length - PROMPTS_SHOWN} more prompts`}
          </button>
        </li>
      )}
    </ul>
  );
}

function FileList({
  groups,
  now,
  onOpenPrompt,
}: {
  groups: { folder: string | null; label: string | null; items: FileRow[] }[];
  now: number;
  onOpenPrompt: Props['onOpenPrompt'];
}) {
  const rows = groups.flatMap(g => g.items);
  if (rows.length === 0)
    return (
      <p className="px-4 pb-4 text-sm text-muted-foreground">No file changes in this slice.</p>
    );
  return (
    <div className="overflow-x-auto pb-2">
      <table className="w-full text-sm">
        <thead>
          <tr className="border-b">
            <th className={cn(th, 'pl-4')}>File</th>
            <th className={th}>Tools</th>
            <th className={thNum}>Prompts</th>
            <th className={thNum}>Lines</th>
            <th className={cn(thNum, 'pr-4')}>Last changed</th>
          </tr>
        </thead>
        <tbody>
          {groups.map(group => {
            const added = group.items.reduce((n, f) => n + f.added, 0);
            const removed = group.items.reduce((n, f) => n + f.removed, 0);
            return (
              <React.Fragment key={group.folder ?? 'files'}>
                {/* Each repository's files under its own header, so two repos never blur together. */}
                {group.label ? (
                  <tr className="border-y bg-muted/50">
                    <td colSpan={5} className="px-4 py-2" title={group.folder ?? undefined}>
                      <span className="flex items-center gap-2 text-xs">
                        <FolderGit2Icon className="size-3.5 shrink-0 text-muted-foreground" />
                        <span className="font-medium text-foreground">{group.label}</span>
                        <span className="text-muted-foreground">
                          {group.items.length} {group.items.length === 1 ? 'file' : 'files'}
                        </span>
                        <span className="ml-auto tabular-nums">
                          <Lines added={added} removed={removed} />
                        </span>
                      </span>
                    </td>
                  </tr>
                ) : null}
                {group.items.map(f => (
                  <tr
                    key={`${f.folder}\0${f.path}`}
                    className={cn(
                      'border-b last:border-0',
                      f.latest && 'cursor-pointer hover:bg-muted/60'
                    )}
                    title={f.latest ? 'Open the newest prompt that changed this file' : undefined}
                    tabIndex={f.latest ? 0 : undefined}
                    onClick={() => f.latest && onOpenPrompt(f.latest, f.folder)}
                    onKeyDown={e => {
                      if (f.latest && (e.key === 'Enter' || e.key === ' ')) {
                        e.preventDefault();
                        onOpenPrompt(f.latest, f.folder);
                      }
                    }}
                  >
                    <td className={cn(td, 'max-w-96', group.label ? 'pl-9' : 'pl-4')}>
                      <span
                        className="block truncate font-mono text-xs"
                        title={f.folder ? `${f.folder}/${f.path}` : f.path}
                      >
                        {f.path}
                      </span>
                    </td>
                    <td className={td}>
                      <span className="flex items-center gap-1">
                        {f.tools.map(t => (
                          <span key={t} title={toolLabel(t)}>
                            <ToolMark tool={t} className="size-3.5" />
                          </span>
                        ))}
                      </span>
                    </td>
                    <td className={tdNum}>{fmtInt(f.prompts)}</td>
                    <td className={tdNum}>
                      <Lines added={f.added} removed={f.removed} />
                    </td>
                    <td className={cn(tdNum, 'pr-4 text-muted-foreground')}>
                      {fmtAgo(f.last, now)}
                    </td>
                  </tr>
                ))}
              </React.Fragment>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
