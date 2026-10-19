import { useEffect, useState } from 'react';
import { AlertTriangleIcon } from 'lucide-react';
import { toast } from 'sonner';

import { SwitchToggle } from '@/components/agent-setup';
import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { SettingsSection } from '@/components/workspace/shared';
import { fmtAgo } from '@/lib/usage';
import {
  ideIndexSet,
  ideIndexStatus,
  type IdeIndexRow,
  type IdeIndexSeen,
  type IdeIndexStatus,
} from '@/store';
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
      if (!next.failed?.length) {
        if (on) toast('Added to your IDEs', { description: RESTART_HINT });
        else toast('Removed from your IDEs');
      }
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
        {status?.problem && (
          <p className="px-3 py-3 text-sm text-amber-700 dark:text-amber-400">{status.problem}</p>
        )}
        {status && found.length === 0 && (
          <p className="px-3 py-3 text-sm text-muted-foreground">
            No supported IDE found on this machine.
          </p>
        )}
        {found.map(ide => (
          <div key={ide.id} className="space-y-1 px-3 py-3">
            <div className="flex items-center justify-between gap-3">
              <span className="min-w-0 truncate text-sm">{ide.label}</span>
              <span className="shrink-0 text-sm text-muted-foreground">{stateLabel(ide)}</span>
            </div>
            {ide.registered && <SeenLine seen={ide.seen} />}
          </div>
        ))}
      </div>
    </SettingsSection>
  );
}

/** An IDE reads its MCP servers when a chat starts. */
const RESTART_HINT = 'New chats pick it up. Restart chats that are already open.';

/** Installed IDEs the server is not added to, by label. */
function missingFrom(status: IdeIndexStatus): string[] {
  return status.ides.filter(i => i.found && !i.registered).map(i => i.label);
}

/** Turn sharing on, everywhere; true when every IDE took it. */
export async function shareIndexWithIdes(): Promise<boolean> {
  try {
    const next = await ideIndexSet(true);
    for (const f of next.failed ?? []) toast.error(`${f.label}: ${f.error}`);
    if (next.failed?.length) return false;
    toast('Added to your IDEs', { description: RESTART_HINT });
    return true;
  } catch (e) {
    toast.error(String(e));
    return false;
  }
}

/**
 * Says so when IDE agents cannot reach the project index - sharing is off, or
 * an installed IDE lacks the server - with the fix one click away. Without it
 * a project looked set up and its agents still could not see the other
 * folders, and nothing said why.
 */
export function IdeIndexNotice() {
  const appsLocked = !useTeamRules().can('connectApps');
  const [status, setStatus] = useState<IdeIndexStatus | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    ideIndexStatus()
      .then(s => live && setStatus(s))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);

  if (!status) return null;
  if (status.problem) {
    return (
      <div
        role="status"
        className="flex items-start gap-3 rounded-lg border border-amber-500/40 bg-amber-500/5 px-3 py-3 text-sm text-amber-800 dark:text-amber-300"
      >
        <AlertTriangleIcon className="mt-0.5 size-4 shrink-0" />
        <p className="leading-relaxed">{status.problem}</p>
      </div>
    );
  }
  const missing = missingFrom(status);
  if (status.on && missing.length === 0) return null;
  if (!status.ides.some(i => i.found)) return null; // no IDE to add it to

  return (
    <div
      role="status"
      className="flex items-start gap-3 rounded-lg border border-amber-500/40 bg-amber-500/5 px-3 py-3 text-sm text-amber-800 dark:text-amber-300"
    >
      <AlertTriangleIcon className="mt-0.5 size-4 shrink-0" />
      <div className="min-w-0 flex-1 space-y-0.5">
        <p className="font-medium">
          {status.on
            ? `${missing.join(', ')} can't reach this project's index yet`
            : "IDE agents can't see this project"}
        </p>
        <p className="leading-relaxed text-amber-800/80 dark:text-amber-300/80">
          {status.on
            ? 'Its openprompt server is missing there, so agents only see the folder they were opened in.'
            : "Sharing the project index with IDE agents is off, so Claude Code, Cursor and the others only see the folder they were opened in - never the project's other folders."}
        </p>
      </div>
      <Button
        size="sm"
        variant="outline"
        className="shrink-0"
        disabled={busy || appsLocked}
        title={appsLocked ? LOCKED_BY_TEAM : undefined}
        onClick={async () => {
          setBusy(true);
          if (await shareIndexWithIdes()) {
            setStatus(await ideIndexStatus().catch(() => status));
          }
          setBusy(false);
        }}
      >
        {status.on ? 'Add' : 'Turn on'}
      </Button>
    </div>
  );
}

/**
 * What the server saw of this IDE's agents: added is not the same as reached.
 * A chat opened before the server was added never starts it.
 */
function SeenLine({ seen }: { seen?: IdeIndexSeen | null }) {
  const now = Date.now();
  if (!seen?.connectedAt) {
    return (
      <p className="text-xs text-muted-foreground">
        Not connected yet. Start a new chat in it to load the server.
      </p>
    );
  }
  if (seen.callAt && seen.error) {
    return (
      <p className="text-xs text-amber-700 dark:text-amber-400" title={seen.error}>
        Last call {fmtAgo(seen.callAt, now)} found no project: {seen.error}
      </p>
    );
  }
  if (seen.callAt) {
    return (
      <p className="truncate text-xs text-muted-foreground" title={seen.folder ?? undefined}>
        Last used {fmtAgo(seen.callAt, now)}
        {seen.project ? ` in ${seen.project}` : ''}
        {seen.tool ? ` (${seen.tool})` : ''}
      </p>
    );
  }
  return (
    <p className="text-xs text-muted-foreground">
      Connected {fmtAgo(seen.connectedAt, now)}; its agent hasn&apos;t called the index yet.
    </p>
  );
}

function stateLabel(ide: IdeIndexRow): string {
  if (!ide.registered) return 'Not added';
  return ide.elsewhere ? 'Added (another copy of OpenPrompt)' : 'Added';
}
