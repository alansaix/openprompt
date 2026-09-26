import { useEffect, useState } from 'react';
import { toast } from 'sonner';

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
  settingsBodyTextClass,
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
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
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>Project index in your IDEs</CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          Agents in your IDEs can search the whole project - every folder, past prompts, notes and
          agent transcripts - through OpenPrompt&apos;s MCP server. Agent Mode always has it.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4 pt-(--card-spacing)">
        <div className="flex items-start gap-3">
          <Checkbox
            id="ide-index"
            checked={status?.on ?? true}
            // off, and connecting apps is locked: it stays off
            disabled={!status || busy || (!status.on && appsLocked)}
            title={!status?.on && appsLocked ? LOCKED_BY_TEAM : undefined}
            onCheckedChange={v => void toggle(v === true)}
          />
          <div className="space-y-1">
            <Label htmlFor="ide-index" className={settingsFieldLabelClass}>
              Share the project index with IDE agents
            </Label>
            <p className={settingsBodyTextClass}>
              Adds an <code>openprompt</code> MCP server to each IDE&apos;s own config. It answers
              only in folders of a monitored project.
            </p>
          </div>
        </div>
        {status && (
          <ul className="space-y-1.5 pl-7">
            {found.length === 0 && (
              <li className={settingsBodyTextClass}>No supported IDE found on this machine.</li>
            )}
            {found.map(ide => (
              <li key={ide.id} className="flex items-center justify-between gap-3 text-sm">
                <span>{ide.label}</span>
                <span className="text-muted-foreground">{stateLabel(ide)}</span>
              </li>
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}

function stateLabel(ide: IdeIndexRow): string {
  if (!ide.registered) return 'Not added';
  return ide.elsewhere ? 'Added (another copy of OpenPrompt)' : 'Added';
}
