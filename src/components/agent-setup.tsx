import * as React from 'react';
import { CheckCircle2Icon, CircleAlertIcon } from 'lucide-react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import {
  agentStatus,
  connectAgent,
  disconnectAgent,
  type AgentRow,
  type AgentStatus,
} from '@/store';

/**
 * Detect the coding-agent CLIs on this machine, connect one, show what is
 * connected.
 *
 * One component for both places it is needed — the first-run step and the
 * Settings card — because "which agent is set up" has exactly one answer and
 * two audiences. `compact` is the onboarding dress; everything else is shared.
 *
 * Connecting is not a preference write: it runs the same ACP handshake the
 * commit path runs (`initialize` + `session/new`), so Connect can only succeed
 * when committing would. Disconnect is the real off switch — with nothing
 * stored, commit messages fall back to the local prompt-based suggestion.
 */
export function AgentSetup({
  compact = false,
  onConnected,
}: {
  compact?: boolean;
  onConnected?: (status: AgentStatus) => void;
}) {
  const [status, setStatus] = React.useState<AgentStatus | null>(null);
  const [busy, setBusy] = React.useState('');
  const [error, setError] = React.useState('');

  React.useEffect(() => {
    agentStatus()
      .then(setStatus)
      .catch(e => setError(String(e)));
  }, []);

  const connect = async (id: string) => {
    setBusy(id);
    setError('');
    try {
      const next = await connectAgent(id);
      setStatus(next);
      toast(`Connected — ${next.binding.agent ?? next.binding.label ?? id} is ready`);
      onConnected?.(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy('');
    }
  };

  const disconnect = async () => {
    setError('');
    try {
      setStatus(await disconnectAgent());
      toast('Disconnected — commit messages fall back to your prompts');
    } catch (e) {
      toast.error(String(e));
    }
  };

  if (!status) {
    return <p className="text-sm text-muted-foreground">Looking for agent CLIs…</p>;
  }

  // Onboarding shows only what can actually be connected right now; Settings
  // lists everything, so an uninstalled agent still tells you it exists.
  const rows = compact ? status.agents.filter(a => a.command) : status.agents;

  return (
    <div className="space-y-3">
      <div className="divide-y rounded-xl border">
        {rows.map(a => (
          <AgentLine
            key={a.id}
            agent={a}
            binding={a.connected ? status.binding : undefined}
            busy={busy}
            compact={compact}
            onConnect={() => void connect(a.id)}
            onDisconnect={() => void disconnect()}
          />
        ))}
        {rows.length === 0 && (
          <p className="p-4 text-sm text-muted-foreground">
            No agent CLI found. Install one — Claude, Gemini, Codex — then connect it here.
          </p>
        )}
      </div>

      {error && (
        <p className="rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-sm text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

function AgentLine({
  agent,
  binding,
  busy,
  compact,
  onConnect,
  onDisconnect,
}: {
  agent: AgentRow;
  binding?: AgentStatus['binding'];
  busy: string;
  compact: boolean;
  onConnect: () => void;
  onDisconnect: () => void;
}) {
  const working = busy === agent.id;
  const detail = binding
    ? // connected: what actually answered the handshake, not what we guessed
      [binding.agent, binding.agentVersion, `ACP v${binding.protocol ?? 1}`]
        .filter(Boolean)
        .join(' · ')
    : agent.cliVersion
      ? agent.cliVersion
      : agent.command
        ? agent.via === 'npx'
          ? 'Fetched with npx on first use — that run is slower'
          : agent.command
        : `Not installed — install ${agent.cli}, then connect`;

  return (
    <div className="flex flex-wrap items-center gap-3 p-3">
      {binding ? (
        <CheckCircle2Icon className="size-5 shrink-0 text-emerald-600 dark:text-emerald-500" />
      ) : agent.command ? (
        <span className="size-5 shrink-0" />
      ) : (
        <CircleAlertIcon className="size-5 shrink-0 text-muted-foreground/60" />
      )}
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm font-medium">{agent.label}</p>
        <p className="truncate text-sm text-muted-foreground">{detail}</p>
      </div>
      {binding ? (
        <div className="flex gap-2">
          {/* Update re-runs the handshake and rewrites the stored binding —
              what you press after upgrading the CLI or its adapter. */}
          {!compact && (
            <Button variant="outline" size="sm" disabled={!!busy} onClick={onConnect}>
              {working ? 'Checking…' : 'Update'}
            </Button>
          )}
          <Button variant="ghost" size="sm" disabled={!!busy} onClick={onDisconnect}>
            Disconnect
          </Button>
        </div>
      ) : (
        <Button size="sm" disabled={!!busy || !agent.command} onClick={onConnect}>
          {working ? 'Connecting…' : 'Connect'}
        </Button>
      )}
    </div>
  );
}
