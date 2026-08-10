import * as React from 'react';
import { CheckCircle2Icon, CircleAlertIcon } from 'lucide-react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { Spinner } from '@/components/ui/spinner';
import { cn } from '@/lib/utils';
import {
  agentStatus,
  connectAgent,
  disconnectAgent,
  type AgentRow,
  type AgentStatus,
} from '@/store';

/**
 * Detect the coding-agent CLIs on this machine, connect any combination, show
 * what is connected.
 *
 * Connecting is independent per row: connecting Cursor does not disconnect
 * Claude. The connected set is the universal roster for Enhance, Commit and
 * Agent Mode — disconnect one and it stops being used everywhere. With nobody
 * connected, Enhance and Commit use OpenPrompt cloud instead.
 *
 * Connecting is not a preference write: it runs the same ACP handshake the
 * commit path runs (`initialize` + `session/new`), so Connect can only succeed
 * when committing would.
 */
export function AgentSetup({
  compact = false,
  onConnected,
  onLoaded,
  onFeature,
}: {
  compact?: boolean;
  onConnected?: (status: AgentStatus) => void;
  /** Fires once the CLI scan finishes (success or empty result). */
  onLoaded?: (status: AgentStatus | null) => void;
  /** Settings only: which jobs the connected agents should do. */
  onFeature?: (patch: { enhanceAgent?: boolean; commitAgent?: boolean }) => void;
}) {
  const [status, setStatus] = React.useState<AgentStatus | null>(null);
  const [busy, setBusy] = React.useState('');
  const [error, setError] = React.useState('');
  const [scanning, setScanning] = React.useState(true);

  React.useEffect(() => {
    agentStatus()
      .then(next => {
        setStatus(next);
        setScanning(false);
        onLoaded?.(next);
      })
      .catch(e => {
        setError(String(e));
        setScanning(false);
        onLoaded?.(null);
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const connect = async (id: string) => {
    setBusy(id);
    setError('');
    try {
      const next = await connectAgent(id);
      setStatus(next);
      const label = next.agents.find(a => a.id === id)?.label ?? id;
      toast(`${label} connected`);
      onConnected?.(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy('');
    }
  };

  const disconnect = async (id: string) => {
    setError('');
    try {
      setStatus(await disconnectAgent(id));
      toast('Agent disconnected');
    } catch (e) {
      toast.error(String(e));
    }
  };

  if (scanning) {
    return (
      <div
        className={cn(
          'flex flex-col items-center justify-center gap-3 text-center',
          compact ? 'min-h-[12rem] py-10' : 'py-6'
        )}
        role="status"
        aria-live="polite"
      >
        <Spinner className="size-6 text-muted-foreground" />
        <p className="text-sm text-muted-foreground">
          {compact
            ? 'Scanning for installed agent CLIs…'
            : 'Looking for agent CLIs on this machine…'}
        </p>
      </div>
    );
  }

  if (!status) {
    return (
      <p className="text-sm text-muted-foreground text-balance">
        {error ||
          (compact
            ? 'Could not scan for agent CLIs. Skip for now, or try again in Settings.'
            : 'Could not look up agent CLIs on this machine.')}
      </p>
    );
  }

  // Onboarding shows only what can actually be connected right now; Settings
  // lists everything, so an uninstalled agent still tells you it exists.
  const rows = compact ? status.agents.filter(a => a.command) : status.agents;
  const connectedCount = status.agents.filter(a => a.connected).length;

  return (
    <div className="min-w-0 space-y-3">
      <div className="min-w-0 divide-y overflow-hidden rounded-xl border">
        {rows.map(a => (
          <AgentLine
            key={a.id}
            agent={a}
            busy={busy}
            compact={compact}
            onConnect={() => void connect(a.id)}
            onDisconnect={() => void disconnect(a.id)}
          />
        ))}
        {rows.length === 0 && (
          <p className="p-4 text-sm text-muted-foreground text-balance">
            {compact
              ? 'No supported agent CLI found on this machine. Install Claude, Codex, Cursor, or Antigravity — or skip for now.'
              : 'No agent CLI found. Install Claude, Codex, Cursor, or Antigravity, then connect it here.'}
          </p>
        )}
      </div>

      {!compact && (
        <div className="rounded-xl border px-4 py-3">
          <p className="text-sm font-normal leading-relaxed">Shared roster</p>
          <p className="text-xs leading-relaxed text-muted-foreground sm:text-sm">
            {connectedCount === 0
              ? 'No agents connected — Enhance and Commit use OpenPrompt cloud. Connect CLIs above to run them locally; Agent Mode also uses only this list.'
              : `${connectedCount} agent${connectedCount === 1 ? '' : 's'} connected. Enhance, Commit and Agent Mode all share this roster — disconnect one and it drops out of every job, with failover across whoever stays connected.`}
          </p>
        </div>
      )}

      {!compact && onFeature && status.bound && (
        <div className="divide-y rounded-xl border">
          <FeatureToggle
            id="commit-agent"
            label="Write commit messages"
            description="Generate commit messages from staged changes, using the connected agents."
            on={status.commitAgent}
            onChange={v => {
              setStatus({ ...status, commitAgent: v });
              onFeature({ commitAgent: v });
            }}
          />
          <FeatureToggle
            id="enhance-agent"
            label="Improve prompts (Enhance)"
            description="Rewrite tray drafts with project context, using the connected agents."
            on={status.enhanceAgent}
            onChange={v => {
              setStatus({ ...status, enhanceAgent: v });
              onFeature({ enhanceAgent: v });
            }}
          />
        </div>
      )}

      {error && (
        <p className="rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-sm text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

function FeatureToggle({
  id,
  label,
  description,
  on,
  onChange,
}: {
  id: string;
  label: string;
  description: string;
  on: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-4 px-4 py-3">
      <div className="min-w-0 space-y-0.5">
        <Label htmlFor={id} className="font-normal">
          {label}
        </Label>
        <p className="text-xs leading-relaxed text-muted-foreground sm:text-sm">{description}</p>
      </div>
      <SwitchToggle id={id} checked={on} onCheckedChange={onChange} />
    </div>
  );
}

function SwitchToggle({
  id,
  checked,
  onCheckedChange,
}: {
  id: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        'relative inline-flex h-5 w-9 shrink-0 rounded-full border-2 border-transparent transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50',
        checked ? 'bg-primary' : 'bg-input dark:bg-input/80'
      )}
    >
      <span
        className={cn(
          'pointer-events-none block size-4 rounded-full bg-background shadow-sm ring-1 ring-foreground/10 transition-transform',
          checked ? 'translate-x-4' : 'translate-x-0'
        )}
      />
    </button>
  );
}

function AgentLine({
  agent,
  busy,
  compact,
  onConnect,
  onDisconnect,
}: {
  agent: AgentRow;
  busy: string;
  compact: boolean;
  onConnect: () => void;
  onDisconnect: () => void;
}) {
  const working = busy === agent.id;
  const binding = agent.connected ? agent.binding : undefined;
  const detail = binding
    ? `Connected · ${[binding.agent, binding.agentVersion].filter(Boolean).join(' ')}`
    : agent.cliVersion
      ? agent.cliVersion
      : agent.command
        ? 'Ready to connect'
        : `Install ${agent.cli} first`;

  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2 p-3 sm:gap-3">
      {binding ? (
        <CheckCircle2Icon className="size-5 shrink-0 text-emerald-600 dark:text-emerald-500" />
      ) : agent.command ? (
        <span className="size-5 shrink-0" />
      ) : (
        <CircleAlertIcon className="size-5 shrink-0 text-muted-foreground/60" />
      )}
      <div className="min-w-0 flex-1 basis-[min(100%,10rem)]">
        <p className="truncate text-sm font-normal leading-relaxed">{agent.label}</p>
        <p className="truncate text-xs text-muted-foreground sm:text-sm">{detail}</p>
      </div>
      {binding ? (
        <div className="ml-auto flex shrink-0 gap-2">
          {/* Update re-runs the handshake and rewrites this agent's binding. */}
          {!compact && (
            <Button variant="outline" size="sm" disabled={!!busy} onClick={onConnect}>
              {working ? 'Reconnecting…' : 'Update'}
            </Button>
          )}
          <Button variant="ghost" size="sm" disabled={!!busy} onClick={onDisconnect}>
            Disconnect
          </Button>
        </div>
      ) : (
        <Button
          className="ml-auto shrink-0"
          size="sm"
          disabled={!!busy || !agent.command}
          onClick={onConnect}
        >
          {working ? 'Connecting…' : 'Connect'}
        </Button>
      )}
    </div>
  );
}
