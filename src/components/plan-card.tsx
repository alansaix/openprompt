import { useEffect, useState } from 'react';
import { ExternalLinkIcon, RefreshCwIcon } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
} from '@/components/workspace/shared';
import { accountState, openUrl, type AccountState, type MeteredOp } from '@/store';
import { cn } from '@/lib/utils';

/**
 * Plan and remaining quota, as the website reports them.
 *
 * Read-only on purpose: the tier is changed on the dashboard (there is no
 * checkout here), and this app's job is to show the state it is enforcing
 * against. The same snapshot drives the local blocks in `account.rs`, so what
 * this card shows and what a button will let you do can't disagree.
 */

const METERS: { key: MeteredOp; label: string }[] = [
  { key: 'commit', label: 'Commit messages' },
  { key: 'enhance', label: 'Smart Enhance' },
  { key: 'wording', label: 'Fix Wording' },
  { key: 'model', label: 'All model calls' },
];

const DASHBOARD_URL = 'https://openprompt.tech/dashboard';

/** "in 3 hours" / "in 12 minutes" — the same wording the block message uses. */
function resetsIn(iso: string | null): string {
  if (!iso) return 'No limit on Pro';
  const mins = Math.round((new Date(iso).getTime() - Date.now()) / 60_000);
  if (Number.isNaN(mins)) return 'Unknown';
  if (mins <= 0) return 'Any moment now';
  if (mins < 60) return `in ${mins} min`;
  return `in ${Math.round(mins / 60)}h`;
}

function Meter({ label, used, limit }: { label: string; used: number; limit: number | null }) {
  const unlimited = limit === null;
  const spent = !unlimited && used >= limit;
  const pct = unlimited ? 0 : Math.min(100, Math.round((used / Math.max(1, limit)) * 100));

  return (
    <div className="space-y-1.5">
      <div className="flex items-baseline justify-between gap-2">
        <span className="text-xs font-medium">{label}</span>
        <span
          className={cn(
            'text-xs tabular-nums',
            spent ? 'font-semibold text-destructive' : 'text-muted-foreground'
          )}
        >
          {unlimited ? 'unlimited' : `${used} / ${limit}`}
        </span>
      </div>
      <div className="h-1 overflow-hidden rounded-full bg-muted">
        <div
          className={cn('h-full rounded-full', spent ? 'bg-destructive' : 'bg-primary')}
          style={{ width: unlimited ? '0%' : `${pct}%` }}
        />
      </div>
    </div>
  );
}

/** Settings is behind the sign-in gate (see App.tsx), so there is always a session. */
export function PlanCard() {
  const [account, setAccount] = useState<AccountState | null>(null);
  const [loading, setLoading] = useState(false);

  const load = (refresh: boolean) => {
    setLoading(true);
    accountState(refresh)
      .then(setAccount)
      .catch(() => {})
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    // Forced on mount: a tier just flipped on the website should be visible by
    // the time this card finishes rendering, not up to 30s later.
    load(true);
    // A quota spent in another window, or a reset that has since come round,
    // both show up here without the user reopening the page.
    const t = setInterval(() => load(false), 30_000);
    return () => clearInterval(t);
  }, []);

  const pro = account?.tier === 'pro';
  const projects = account?.projects;
  const projectsFull =
    projects != null && projects.limit !== null && projects.count >= projects.limit;

  return (
    <Card>
      <CardHeader className="border-b">
        <div className="flex items-start justify-between gap-3">
          <div className="min-w-0">
            <CardTitle className={cn(settingsCardTitleClass, 'flex items-center gap-2')}>
              Plan &amp; usage
              {account ? (
                <Badge variant={pro ? 'default' : 'secondary'} className="h-4 px-1.5 text-[10px]">
                  {pro ? 'Pro' : 'Free'}
                </Badge>
              ) : null}
            </CardTitle>
            <CardDescription className={settingsCardDescriptionClass}>
              {pro
                ? 'Unlimited hosted calls and projects, full codebase indexing.'
                : 'Hosted calls are capped per period. Work your connected agent does locally is never counted.'}
            </CardDescription>
          </div>
          <Button
            size="icon"
            variant="ghost"
            className="size-7 shrink-0"
            title="Refresh from the website"
            disabled={loading}
            onClick={() => load(true)}
          >
            <RefreshCwIcon className={cn('size-3.5', loading && 'animate-spin')} />
          </Button>
        </div>
      </CardHeader>

      <CardContent className="space-y-4 pt-(--card-spacing)">
        {!account ? (
          <p className="text-xs text-muted-foreground">Checking your plan…</p>
        ) : (
          <>
            <div className="grid gap-3 sm:grid-cols-2">
              {METERS.map(m => (
                <Meter
                  key={m.key}
                  label={m.label}
                  used={account.used[m.key] ?? 0}
                  limit={account.limits[m.key]}
                />
              ))}
            </div>

            <div className="flex flex-wrap items-center gap-x-6 gap-y-1 border-t pt-3 text-xs text-muted-foreground">
              <span>
                Projects{' '}
                <span
                  className={cn('tabular-nums', projectsFull && 'font-semibold text-destructive')}
                >
                  {projects?.count ?? 0} / {projects?.limit ?? '∞'}
                </span>
              </span>
              <span>Resets {resetsIn(account.resetsAt)}</span>
              <span>Codebase indexing {account.features.codebaseIndexing ? 'on' : 'Pro only'}</span>
            </div>

            {account.stale ? (
              <p className="text-xs text-muted-foreground">
                Couldn&apos;t reach openprompt.tech — showing the last known plan. Limits
                aren&apos;t enforced locally while offline.
              </p>
            ) : null}

            {!pro ? (
              <Button
                size="sm"
                variant="outline"
                className="h-7 gap-1.5 text-xs"
                onClick={() => void openUrl(DASHBOARD_URL).catch(() => {})}
              >
                Manage plan
                <ExternalLinkIcon className="size-3" />
              </Button>
            ) : null}
          </>
        )}
      </CardContent>
    </Card>
  );
}
