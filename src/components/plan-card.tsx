import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { ExternalLinkIcon, RefreshCwIcon } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsSectionTitleClass,
} from '@/components/workspace/shared';
import { ACCOUNT_EVENT, accountState, openUrl, type AccountState, type MeteredOp } from '@/store';
import { cn } from '@/lib/utils';

/** Plan and remaining quota, as the website reports them. */

const METERS: { key: MeteredOp; label: string }[] = [
  { key: 'commit', label: 'Commit messages' },
  { key: 'enhance', label: 'Smart Enhance' },
  { key: 'wording', label: 'Fix Wording' },
  { key: 'model', label: 'All model calls' },
];

const DASHBOARD_URL = 'https://openprompt.tech/dashboard';

/** "in 5h 51m" / "in 12 min" — floor hours so 5h 51m is not shown as 6h. */
function resetsIn(iso: string | null): string {
  if (!iso) return 'No limit on Pro';
  const mins = Math.round((new Date(iso).getTime() - Date.now()) / 60_000);
  if (Number.isNaN(mins)) return 'Unknown';
  return formatMins(mins);
}

function formatMins(mins: number): string {
  if (mins <= 0) return 'Any moment now';
  if (mins < 60) return `in ${mins} min`;
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  return m === 0 ? `in ${h}h` : `in ${h}h ${m}m`;
}

function Meter({ label, used, limit }: { label: string; used: number; limit: number | null }) {
  const unlimited = limit === null;
  const spent = !unlimited && used >= limit;
  const pct = unlimited ? 0 : Math.min(100, Math.round((used / Math.max(1, limit)) * 100));

  return (
    <div className="space-y-1.5">
      <div className="flex items-baseline justify-between gap-2">
        <span className="text-sm font-medium">{label}</span>
        <span
          className={cn(
            'text-sm tabular-nums',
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
    const un = listen<AccountState>(ACCOUNT_EVENT, e => setAccount(e.payload));
    return () => {
      clearInterval(t);
      void un.then(f => f());
    };
  }, []);

  const pro = account?.tier === 'pro';
  const team = account?.tier === 'team';
  // A seat holder's numbers are their team owner's to set; the owner manages
  // the roster on the website, so both roles get pointed there.
  const teamOwner = team && account?.team?.owner === true;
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
                <Badge
                  variant={pro || team ? 'default' : 'secondary'}
                  className="h-5 px-1.5 text-xs"
                >
                  {team ? (teamOwner ? 'Team owner' : 'Team seat') : pro ? 'Pro' : 'Free'}
                </Badge>
              ) : null}
            </CardTitle>
            <CardDescription className={settingsCardDescriptionClass}>
              {team
                ? teamOwner
                  ? 'Your team plan. Seats and allowances are managed on the website.'
                  : 'Your seat on this team - already active, nothing to subscribe to.'
                : pro
                  ? 'Unlimited hosted calls.'
                  : 'Hosted calls reset each period. Plan changes go through OpenPrompt support.'}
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

      <CardContent className="space-y-6 pt-(--card-spacing)">
        {!account ? (
          <p className="text-sm text-muted-foreground">Checking your plan…</p>
        ) : (
          <>
            <section className="space-y-3">
              <SectionHead
                title="Hosted calls"
                detail={
                  pro
                    ? 'Unlimited on Pro. Local CLIs are free.'
                    : `Resets ${resetsIn(account.resetsAt).toLowerCase()}. Local CLIs are free.`
                }
              />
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
              <p className="text-sm text-muted-foreground">
                Projects{' '}
                <span
                  className={cn('tabular-nums', projectsFull && 'font-semibold text-destructive')}
                >
                  {projects?.count ?? 0} / {projects?.limit ?? '∞'}
                </span>
              </p>
            </section>

            {account.stale ? (
              <p className="text-sm text-muted-foreground">
                Couldn&apos;t reach openprompt.tech · showing last known plan.
              </p>
            ) : null}

            {!pro ? (
              <Button
                size="sm"
                variant="outline"
                className="h-8 gap-1.5 text-sm"
                onClick={() => void openUrl(DASHBOARD_URL).catch(() => {})}
              >
                {teamOwner ? 'Manage team' : 'View plan'}
                <ExternalLinkIcon className="size-3.5" />
              </Button>
            ) : null}
          </>
        )}
      </CardContent>
    </Card>
  );
}

function SectionHead({ title, detail }: { title: string; detail: string }) {
  return (
    <div className="space-y-0.5">
      <h3 className={settingsSectionTitleClass}>{title}</h3>
      <p className="text-sm leading-relaxed text-muted-foreground">{detail}</p>
    </div>
  );
}

/**
 * Agent Mode's meter, separate from the call meters because it counts Bedrock
 * tokens rather than button presses - and unlike the others it is capped on Pro
 * as well as Free.
 */
export function AgentMeter({ agent }: { agent: AccountState['agent'] }) {
  if (!agent) return null;
  const spent = agent.remaining === 0;
  const pct = Math.min(100, Math.round((agent.tokens / Math.max(1, agent.limit)) * 100));
  const compact = (n: number) => (n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));
  const reset = agent.resetsAt ? resetsIn(agent.resetsAt) : windowFromSeconds(agent.resetSeconds);

  return (
    <div className="space-y-1.5">
      <div className="flex items-baseline justify-between gap-2">
        <span className="text-sm font-medium">Tokens this window</span>
        <span
          className={cn(
            'text-sm tabular-nums',
            spent ? 'font-semibold text-destructive' : 'text-muted-foreground'
          )}
        >
          {compact(agent.tokens)} / {compact(agent.limit)}
        </span>
      </div>
      <div className="h-1 overflow-hidden rounded-full bg-muted">
        <div
          className={cn('h-full rounded-full', spent ? 'bg-destructive' : 'bg-primary')}
          style={{ width: `${pct}%` }}
        />
      </div>
      <p className="text-sm text-muted-foreground">
        {spent ? 'Spent' : `${compact(agent.remaining)} left`} · resets {reset.toLowerCase()}
      </p>
      {agent.overTokens ? (
        <p className="text-sm">
          Extra usage: {compact(agent.overTokens)} tokens · ${(agent.overCost ?? 0).toFixed(2)}
        </p>
      ) : null}
    </div>
  );
}

function windowFromSeconds(seconds: number | undefined) {
  return formatMins(Math.round((seconds ?? 0) / 60));
}
