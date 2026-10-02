import { useEffect, useState } from 'react';
import { toast } from 'sonner';

import { SwitchToggle } from '@/components/agent-setup';
import { Label } from '@/components/ui/label';
import { SettingsSection } from '@/components/workspace/shared';
import { ideIndexSet, ideIndexStatus, type IdeIndexRow, type IdeIndexStatus } from '@/store';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';

/**
 * The project index as an MCP server in every installed IDE, so their agents
 * can search a whole project - every folder - not just the one they opened.
 */
export function IdeIndexCard() {
  const appsLocked = !useTeamRules().can('connectApps');
  const [status, setStatus] = useState<IdeIndexStatus | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    ideIndexStatus()
      .then(setStatus)
      .catch(() => {});
  }, []);

  const toggle = async (on: boolean) => {
    setBusy(true);
    try {
      const next = await ideIndexSet(on);
      setStatus(next);
      for (const f of next.failed ?? []) toast.error(`${f.label}: ${f.error}`);
      if (!next.failed?.length) toast(on ? 'Added to your IDEs' : 'Removed from your IDEs');
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const found = status?.ides.filter(i => i.found) ?? [];
  return (
    <SettingsSection
      title="Project index in your IDEs"
      description="IDE agents can search this whole project. Agent Mode already can."
    >
      <div className="min-w-0 divide-y overflow-hidden rounded-lg border border-border/70">
        <div className="flex items-center justify-between gap-4 px-3 py-3">
          <div className="min-w-0 flex-1 space-y-0.5">
            <Label htmlFor="ide-index" className="font-normal">
              Share the project index with IDE agents
            </Label>
            <p className="text-sm leading-relaxed text-muted-foreground">
              Adds an openprompt server to each IDE.
            </p>
          </div>
          <span title={!status?.on && appsLocked ? LOCKED_BY_TEAM : undefined}>
            <SwitchToggle
              id="ide-index"
              checked={status?.on ?? true}
              disabled={!status || busy || (!status.on && appsLocked)}
              onCheckedChange={v => void toggle(v)}
            />
          </span>
        </div>
        {status && found.length === 0 && (
          <p className="px-3 py-3 text-sm text-muted-foreground">
            No supported IDE found on this machine.
          </p>
        )}
        {found.map(ide => (
          <div key={ide.id} className="flex items-center justify-between gap-3 px-3 py-3">
            <span className="min-w-0 truncate text-sm">{ide.label}</span>
            <span className="shrink-0 text-sm text-muted-foreground">{stateLabel(ide)}</span>
          </div>
        ))}
      </div>
    </SettingsSection>
  );
}

function stateLabel(ide: IdeIndexRow): string {
  if (!ide.registered) return 'Not added';
  return ide.elsewhere ? 'Added (another copy of OpenPrompt)' : 'Added';
}
