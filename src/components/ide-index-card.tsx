import { useEffect, useState } from 'react';
import { AlertTriangleIcon } from 'lucide-react';
import { toast } from 'sonner';

import { SwitchToggle } from '@/components/ui/switch';
import { Button } from '@/components/ui/button';
import {
  SettingsRow,
  SettingsSection,
  SourceLogo,
  StatusBadge,
  type BadgeTone,
} from '@/components/workspace/shared';
import { cn } from '@/lib/utils';
import { fmtAgo } from '@/lib/usage';
import { ideIndexSet, ideIndexStatus, type IdeIndexRow, type IdeIndexStatus } from '@/store';

/**
 * Each tool the server can be added to (`IDES` in mcp/install.rs), in the
 * order Monitored tools lists them: its mark, and where its agent runs.
 */
const AGENTS: Record<string, { source: string; where: string }> = {
  claude: { source: 'claude', where: 'Claude Code in the terminal, IDEs and the Claude app' },
  cursor: { source: 'cursor', where: 'The editor’s agent, and cursor-agent in the terminal' },
  antigravity: { source: 'antigravity', where: 'The editor and its agent manager' },
  'antigravity-cli': { source: 'antigravity', where: 'agy in the terminal' },
  codex: { source: 'codex', where: 'Codex in the terminal, the IDE extension and the app' },
  vscode: { source: 'vscode', where: 'Copilot Chat in VS Code' },
  copilot: { source: 'copilot', where: 'GitHub Copilot in the terminal' },
};
const ORDER = Object.keys(AGENTS);
const rank = (id: string) => (ORDER.includes(id) ? ORDER.indexOf(id) : ORDER.length);

/**
 * OpenPrompt as an MCP server in every supported IDE and CLI, so each agent
 * works from the same project: every folder of it, the prompts sent from the
 * other tools, and its saved context. Every supported tool is listed, the
 * ones not installed too, each with whether its agent has connected.
 */
export function IdeIndexCard({
  rescanned,
}: {
  /** What Settings' Rescan found, which may have added the server to a new IDE. */
  rescanned?: IdeIndexStatus | null;
} = {}) {
  const [status, setStatus] = useState<IdeIndexStatus | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    // Again on focus: an IDE installed while Settings was open is listed on return.
    const load = () => {
      ideIndexStatus()
        .then(setStatus)
        .catch(() => {});
    };
    load();
    window.addEventListener('focus', load);
    return () => window.removeEventListener('focus', load);
  }, []);
  useEffect(() => {
    if (rescanned) setStatus(rescanned);
  }, [rescanned]);

  const toggle = async (on: boolean) => {
    setBusy(true);
    try {
      const next = await ideIndexSet(on);
      setStatus(next);
      for (const f of next.failed ?? []) toast.error(`${f.label}: ${f.error}`);
      if (!next.failed?.length) {
        if (on) toast('Connected to your agents', { description: RESTART_HINT });
        else toast('Disconnected from your agents');
      }
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const on = status?.on ?? true;
  const ides = [...(status?.ides ?? [])].sort((a, b) => rank(a.id) - rank(b.id));
  const installed = ides.filter(i => i.found);
  return (
    <SettingsSection
      flush
      title="Share context with every agent"
      description={
        <>
          OpenPrompt connects to each IDE and CLI below as an MCP server, so every agent works from
          the same project: it can search all of the project’s folders, see the prompts sent from
          the other tools, and read its saved context.
        </>
      }
      action={
        <SwitchToggle
          id="ide-index"
          label="Share context with every agent"
          checked={on}
          disabled={!status || busy}
          onCheckedChange={v => void toggle(v)}
        />
      }
    >
      {status?.problem && (
        <p className="px-4 py-3 text-sm text-amber-700 dark:text-amber-400">{status.problem}</p>
      )}
      {ides.map(ide => {
        const meta = AGENTS[ide.id];
        const state = ideState(ide);
        const warn = on && ide.found && state.tone === 'warn';
        return (
          <SettingsRow
            key={ide.id}
            label={
              <>
                <SourceLogo
                  source={meta?.source ?? ide.id}
                  className={cn(!ide.found && 'opacity-40 grayscale')}
                />
                <span className={cn(!ide.found && 'text-muted-foreground')}>{ide.label}</span>
              </>
            }
            description={
              warn ? (
                <span className="text-amber-700 dark:text-amber-400">{state.detail}</span>
              ) : (
                meta?.where
              )
            }
          >
            {!ide.found ? (
              <span className="text-xs text-muted-foreground">Not installed</span>
            ) : !on ? (
              <span className="text-xs text-muted-foreground">Off</span>
            ) : !ide.registered ? (
              <Button
                size="sm"
                variant="outline"
                disabled={!status || busy}
                title={`Add OpenPrompt to ${ide.label}`}
                onClick={() => void toggle(true)}
              >
                Connect
              </Button>
            ) : (
              <span title={state.detail}>
                <StatusBadge tone={state.tone}>{state.label}</StatusBadge>
              </span>
            )}
          </SettingsRow>
        );
      })}
      {status && (
        <p className="px-4 py-3 text-xs leading-relaxed text-muted-foreground">
          {installed.length === 0
            ? 'None of these is installed. Installed one since? Use Rescan above.'
            : on
              ? RESTART_HINT
              : 'Off: each agent sees only the folder it opened, and nothing from the other tools.'}
        </p>
      )}
    </SettingsSection>
  );
}

/** A tool reads its MCP servers when a chat starts. */
const RESTART_HINT =
  'A tool connects when a new chat starts; restart chats that were already open.';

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
    toast('Connected to your agents', { description: RESTART_HINT });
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
            ? 'Agents only see the folder they opened.'
            : 'Turn on sharing so agents see every folder.'}
        </p>
      </div>
      <Button
        size="sm"
        variant="outline"
        className="shrink-0"
        disabled={busy}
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
 * One IDE in a word or two, with the rest for its tooltip. What the server saw
 * of its agents counts: added is not the same as reached, because a chat opened
 * before the server was added never starts it.
 */
function ideState(ide: IdeIndexRow): { label: string; tone: BadgeTone; detail?: string } {
  if (!ide.registered) return { label: 'Not connected', tone: 'idle' };
  const seen = ide.seen;
  const now = Date.now();
  if (seen?.callAt && seen.error) {
    return {
      label: 'Problem',
      tone: 'warn',
      detail: `Last call ${fmtAgo(seen.callAt, now)} found no project: ${seen.error}`,
    };
  }
  if (seen?.callAt) {
    const where = seen.project ? ` in ${seen.project}` : '';
    return {
      label: 'In use',
      tone: 'ok',
      detail: `Last used ${fmtAgo(seen.callAt, now)}${where}`,
    };
  }
  if (seen?.connectedAt) {
    return {
      label: 'Connected',
      tone: 'ok',
      detail: `Connected ${fmtAgo(seen.connectedAt, now)}. Its agent hasn't searched yet.`,
    };
  }
  return {
    label: ide.elsewhere ? 'Added elsewhere' : 'Added',
    tone: 'idle',
    detail: ide.elsewhere
      ? 'Added for another copy of OpenPrompt. It moves here next launch.'
      : 'Added. Start a new chat in it to connect.',
  };
}
