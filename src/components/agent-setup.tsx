import * as React from 'react';
import { CheckCircle2Icon, CircleAlertIcon } from 'lucide-react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { cn } from '@/lib/utils';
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
  onFeature,
}: {
  compact?: boolean;
  onConnected?: (status: AgentStatus) => void;
  /** Settings only: which jobs the connected agent should do. */
  onFeature?: (patch: { enhanceAgent?: boolean; commitAgent?: boolean }) => void;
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
      toast(`${next.binding.label ?? id} connected`);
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
      toast('Agent disconnected');
    } catch (e) {
      toast.error(String(e));
    }
  };

  if (!status) {
    return (
      <p className="text-sm text-muted-foreground">
        {compact ? 'Scanning for installed agent CLIs…' : 'Looking for agent CLIs on this machine…'}
      </p>
    );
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
            {compact
              ? 'No supported agent CLI found on this machine. Install Claude, Codex, Cursor, or Antigravity — or skip for now.'
              : 'No agent CLI found. Install Claude, Codex, Cursor, or Antigravity, then connect it here.'}
          </p>
        )}
      </div>

      {/* Agent Mode uses every installed CLI, not just the bound one — with
          two or more, sub-tasks are routed to whoever fits and fail over on
          usage limits. Worth saying here, where agents are set up. */}
      {!compact && status.agents.filter(a => a.cliFound).length >= 2 && (
        <div className="rounded-xl border px-4 py-3">
          <p className="text-sm font-normal leading-relaxed">Pipeline roles (Agent Mode)</p>
          <p className="text-xs leading-relaxed text-muted-foreground sm:text-sm">
            In the workspace's Agents view these CLIs collaborate on one task: Claude plans, reasons
            and reviews; Cursor and Codex write code and tests; Antigravity handles docs and
            research. If one hits its usage limit mid-task, the sub-task continues on the next agent
            with the full context.
          </p>
        </div>
      )}

      {!compact && onFeature && status.bound && (
        <div className="divide-y rounded-xl border">
          <FeatureToggle
            id="commit-agent"
            label="Write commit messages"
            description="Generate commit messages from staged changes."
            on={status.commitAgent}
            onChange={v => {
              setStatus({ ...status, commitAgent: v });
              onFeature({ commitAgent: v });
            }}
          />
          <FeatureToggle
            id="enhance-agent"
            label="Improve prompts (Enhance)"
            description="Rewrite tray drafts with project context."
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
    ? `Connected · ${[binding.agent, binding.agentVersion].filter(Boolean).join(' ')}`
    : agent.cliVersion
      ? agent.cliVersion
      : agent.command
        ? 'Ready to connect'
        : `Install ${agent.cli} first`;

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
        <p className="truncate text-sm font-normal leading-relaxed">{agent.label}</p>
        <p className="truncate text-xs text-muted-foreground sm:text-sm">{detail}</p>
      </div>
      {binding ? (
        <div className="flex gap-2">
          {/* Update re-runs the handshake and rewrites the stored binding —
              what you press after upgrading the CLI or its adapter. */}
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
        <Button size="sm" disabled={!!busy || !agent.command} onClick={onConnect}>
          {working ? 'Connecting…' : 'Connect'}
        </Button>
      )}
    </div>
  );
}
