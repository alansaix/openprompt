import { useCallback, useEffect, useState } from 'react';
import { toast } from 'sonner';
import { ExternalLinkIcon, RefreshCwIcon, RotateCcwIcon } from 'lucide-react';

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
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
  SettingsSection,
  settingsBodyTextClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import { fmtAgo, fmtMoment } from '@/lib/usage';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import {
  openUrl,
  resetUsage,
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
  const [confirmReset, setConfirmReset] = useState(false);
  const [resetting, setResetting] = useState(false);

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

  const reset = async () => {
    setResetting(true);
    try {
      setStatus(await resetUsage());
      setConfirmReset(false);
      toast('Usage reset', { description: 'Counting from now, here and on openprompt.tech.' });
    } catch (e) {
      toast.error(String(e));
    } finally {
      setResetting(false);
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
  const since = status?.countedFrom
    ? `Counting since ${fmtMoment(status.countedFrom)}.` +
      (status.resetPending ? ' The website’s copy is deleted on the next sync.' : '')
    : '';

  return (
    <SettingsSection
      title="Usage on openprompt.tech"
      description="Your usage numbers on the web, including for a team owner."
    >
      <div className="space-y-4">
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
              Counts only. Never prompts, file names, or code.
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
          <Button
            variant="ghost"
            size="sm"
            // erasing what a team owner sees is the same rule as turning sync off
            disabled={keptOn || resetting}
            title={keptOn ? LOCKED_BY_TEAM : 'Count usage from now on this device'}
            onClick={() => setConfirmReset(true)}
          >
            <RotateCcwIcon />
            Reset usage…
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
        {since && <p className={settingsBodyTextClass}>{since}</p>}
      </div>

      <AlertDialog open={confirmReset} onOpenChange={open => !resetting && setConfirmReset(open)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Start counting usage from now?</AlertDialogTitle>
            <AlertDialogDescription>
              On this device, the Usage tab counts only prompts from now on, and the usage it synced
              to openprompt.tech is deleted. Your prompts stay, and your other devices keep their
              usage - to reset your whole account, use Reset usage on the website.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={resetting}>Cancel</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={resetting}
              onClick={() => void reset()}
            >
              {resetting ? 'Resetting…' : 'Reset usage'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsSection>
  );
}
