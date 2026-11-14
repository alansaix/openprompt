// Each AI tool's own plan and limits, as it reports them on this machine: the
// same readings the notch draws as rings, laid out as cards.

import * as React from 'react';
import { RefreshCwIcon } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { fmtTokens, hasMeasured, measuredLines } from '@/lib/measured-usage';
import { cn } from '@/lib/utils';
import { toolLimits, type LimitWindow, type ToolLimits } from '@/store';

function untilText(at: number) {
  const mins = Math.max(1, Math.round((at - Date.now()) / 60_000));
  if (mins >= 24 * 60) return `in ${Math.round(mins / (24 * 60))}d`;
  if (mins >= 60) return `in ${Math.floor(mins / 60)}h ${mins % 60}m`;
  return `in ${mins}m`;
}

/** Compact gauge for one limit window (5h, weekly, per-model…). */
function LimitBar({ label, usedPercent, resetsAt, used, limit }: LimitWindow) {
  const pct = Math.min(100, Math.max(0, usedPercent));
  const shown = pct > 0 && pct < 1 ? '<1' : String(Math.round(pct));
  const amount =
    used != null && limit != null ? `${fmtTokens(used)} / ${fmtTokens(limit)}` : `${shown}%`;
  return (
    <div className="space-y-1">
      <div className="flex items-baseline justify-between gap-2 text-sm">
        <span className="min-w-0 truncate text-muted-foreground" title={label}>
          {label}
        </span>
        <span className="shrink-0 tabular-nums">{amount}</span>
      </div>
      <div className="h-1.5 overflow-hidden rounded-full bg-muted">
        <div
          className={cn(
            'h-full rounded-full transition-[width]',
            pct >= 90 ? 'bg-destructive' : pct >= 70 ? 'bg-amber-500' : 'bg-primary'
          )}
          style={{ width: `${Math.max(pct, 1.5)}%` }}
        />
      </div>
      {resetsAt != null && resetsAt > Date.now() && (
        <p className="text-xs text-muted-foreground">resets {untilText(resetsAt)}</p>
      )}
    </div>
  );
}

function LimitCard({ tool: t }: { tool: ToolLimits }) {
  const measured = hasMeasured(t.measured) ? t.measured : null;
  return (
    <div className="flex h-full w-60 shrink-0 flex-col gap-3 rounded-xl border bg-card p-4">
      <div className="min-w-0">
        <p className="truncate text-sm font-medium">{t.label}</p>
        {t.plan && <p className="truncate text-sm text-muted-foreground">{t.plan}</p>}
      </div>
      {t.windows.length > 0 ? (
        <div className="space-y-3">
          {t.windows.map((w, i) => (
            <LimitBar key={i} {...w} />
          ))}
        </div>
      ) : (
        <div className="space-y-1.5 text-sm text-muted-foreground">
          {measured && measuredLines(measured).map(line => <p key={line}>{line}</p>)}
          {measured && <p className="text-xs">From session logs</p>}
          {t.note && <p className={cn(measured && 'text-xs')}>{t.note}</p>}
        </div>
      )}
    </div>
  );
}

/** Laid over the pane that opened it, so opening it does not shift what is below. */
export function LimitsPanel() {
  const [tools, setTools] = React.useState<ToolLimits[] | null>(null);
  const [busy, setBusy] = React.useState(false);
  const load = React.useCallback((refresh: boolean) => {
    setBusy(true);
    toolLimits(refresh)
      .then(setTools)
      .catch(() => setTools(prev => prev ?? []))
      .finally(() => setBusy(false));
  }, []);
  React.useEffect(() => load(false), [load]);

  return (
    <div
      data-limits-panel
      className="absolute inset-x-0 top-0 z-20 max-h-full overflow-y-auto border-b bg-card/95 p-4 shadow-md backdrop-blur-sm"
    >
      <div className="mx-auto w-full min-w-0 max-w-5xl space-y-3">
        <div className="flex items-center justify-between gap-3">
          <p className="min-w-0 text-sm text-muted-foreground">
            Your plan and limits in each tool, as the tool reports them on this machine.
          </p>
          <Button
            variant="ghost"
            size="sm"
            className="h-7 shrink-0 gap-1.5 px-2 text-sm font-normal text-muted-foreground"
            disabled={busy}
            onClick={() => load(true)}
          >
            <RefreshCwIcon className={cn('size-3.5', busy && 'animate-spin')} />
            Refresh
          </Button>
        </div>
        {tools === null ? (
          <p className="text-sm text-muted-foreground">Reading…</p>
        ) : tools.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            None of Claude, Codex, Cursor, Antigravity or Copilot is set up on this machine yet.
          </p>
        ) : (
          <div className="-mx-1 overflow-x-auto overscroll-x-contain px-1 pb-1 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
            <div className="flex w-max items-stretch gap-3">
              {tools.map(t => (
                <LimitCard key={t.id} tool={t} />
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
