import { useCallback, useEffect, useState } from 'react';
import { toast } from 'sonner';
import { ExternalLinkIcon, RefreshCwIcon } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
  settingsBodyTextClass,
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import { fmtAgo } from '@/lib/usage';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import {
  openUrl,
  setUsageSync,
  syncUsageNow,
  usageSyncStatus,
  type UsageSyncStatus,
} from '@/store';

const USAGE_URL = 'https://openprompt.tech/dashboard/usage';

/** Settings → App: whether the Usage tab's numbers go to the user's account on the web. */
export function UsageSyncCard() {
  const keptOn = !useTeamRules().can('changeCapture');
  const [status, setStatus] = useState<UsageSyncStatus | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(() => {
    usageSyncStatus()
      .then(setStatus)
      .catch(() => setStatus(null));
  }, []);
  useEffect(load, [load]);

  const toggle = async (on: boolean) => {
    try {
      setStatus(await setUsageSync(on));
      // the first sync runs in the background; pick up its result
      if (on) window.setTimeout(load, 8000);
    } catch (e) {
      toast.error(String(e));
    }
  };

  const now = async () => {
    setBusy(true);
    try {
      setStatus(await syncUsageNow());
      toast('Usage synced');
    } catch (e) {
      toast.error(String(e));
      load();
    } finally {
      setBusy(false);
    }
  };

  const on = status?.enabled !== false;
  const line = !status
    ? ''
    : !status.signedIn
      ? 'Sign in to OpenPrompt to sync.'
      : status.lastError
        ? `Last try failed: ${status.lastError}`
        : status.lastSyncAt
          ? `Synced ${fmtAgo(status.lastSyncAt, Date.now())}.`
          : on
            ? 'Not synced yet - it runs in the background.'
            : '';

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>Usage on openprompt.tech</CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          See your AI tool usage on the web - and, on a team plan, let your team owner see it.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4 pt-(--card-spacing)">
        <div className="flex items-start gap-3">
          <Checkbox
            id="usage-sync"
            checked={on}
            disabled={on && keptOn}
            title={on && keptOn ? LOCKED_BY_TEAM : undefined}
            onCheckedChange={v => void toggle(v === true)}
          />
          <div className="space-y-1">
            <Label htmlFor="usage-sync" className={settingsFieldLabelClass}>
              Sync usage to my account
            </Label>
            <p className={settingsBodyTextClass}>
              The Usage tab&apos;s numbers - prompts, tokens, lines and commits per project, branch
              and tool. Never the prompts, file names or code. Turning it off stops new syncs; what
              was sent stays on your dashboard.
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={!on || busy || status?.signedIn === false}
            onClick={() => void now()}
          >
            <RefreshCwIcon className={busy ? 'animate-spin' : undefined} />
            {busy ? 'Syncing…' : 'Sync now'}
          </Button>
          <Button variant="ghost" size="sm" onClick={() => void openUrl(USAGE_URL)}>
            <ExternalLinkIcon />
            Open on the web
          </Button>
          {line && (
            <span
              className={
                status?.lastError ? 'text-sm text-destructive' : 'text-sm text-muted-foreground'
              }
            >
              {line}
            </span>
          )}
        </div>
      </CardContent>
    </Card>
  );
}
