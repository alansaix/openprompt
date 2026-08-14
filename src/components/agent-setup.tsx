import * as React from 'react';
import { CheckCircle2Icon } from 'lucide-react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { cn } from '@/lib/utils';
import {
  agentStatus,
  connectAgent,
  disconnectAgent,
  setAgentModel,
  type AgentRow,
  type AgentStatus,
} from '@/store';

/** Model picker on agent / mode rows - same width so every card lines up. */
export const modelSelectClass =
  'h-8 w-full min-w-0 rounded-md border border-input bg-background px-2.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

/** Known local CLIs - shown immediately so Connect never waits on a scan spinner. */
const KNOWN_CLIS: { id: string; label: string; cli: string }[] = [
  { id: 'claude', label: 'Claude', cli: 'claude' },
  { id: 'codex', label: 'Codex', cli: 'codex' },
  { id: 'cursor', label: 'Cursor', cli: 'cursor-agent' },
  { id: 'antigravity', label: 'Antigravity', cli: 'agy' },
];

function placeholderRow(k: { id: string; label: string; cli: string }): AgentRow {
  return {
    id: k.id,
    label: k.label,
    cli: k.cli,
    cliFound: false,
    cliPath: null,
    command: null,
    via: null,
    connected: false,
  };
}

/** Detect the coding-agent CLIs on this machine, connect any combination, show what is connected. */
export function AgentSetup({
  compact = false,
  showRoster = true,
  onConnected,
  onLoaded,
  onFeature,
}: {
  compact?: boolean;
  /** Settings hides the CLI list so Enhance/Commit are not mixed with Agent Mode. */
  showRoster?: boolean;
  onConnected?: (status: AgentStatus) => void;
  /** Fires once the CLI scan finishes (success or empty result). */
  onLoaded?: (status: AgentStatus | null) => void;
  /** Settings only: which jobs the connected agents should do. */
  onFeature?: (patch: { enhanceAgent?: boolean; commitAgent?: boolean }) => void;
}) {
  const [status, setStatus] = React.useState<AgentStatus | null>(null);
  const [busy, setBusy] = React.useState('');
  const [error, setError] = React.useState('');

  React.useEffect(() => {
    agentStatus()
      .then(next => {
        setStatus(next);
        onLoaded?.(next);
      })
      .catch(e => {
        setError(String(e));
        onLoaded?.(null);
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const apply = (next: AgentStatus) => {
    setStatus(next);
    onConnected?.(next);
  };

  const connect = async (id: string) => {
    setBusy(id);
    setError('');
    try {
      const next = await connectAgent(id);
      apply(next);
      const label = next.agents.find(a => a.id === id)?.label ?? id;
      toast(`${label} connected`);
    } catch (e) {
      setError(String(e));
      // Refresh so "not installed" / path details stay accurate after a failed try.
      try {
        apply(await agentStatus());
      } catch {
        /* keep prior */
      }
    } finally {
      setBusy('');
    }
  };

  const pickModel = async (id: string, model: string) => {
    try {
      apply(await setAgentModel(id, model));
    } catch (e) {
      toast.error(String(e));
    }
  };

  const disconnect = async (id: string) => {
    setError('');
    try {
      apply(await disconnectAgent(id));
      toast('Agent disconnected');
    } catch (e) {
      toast.error(String(e));
    }
  };

  // Show the known roster right away; merge live detect when it arrives.
  // Compact (onboarding): always list the four CLIs. Settings: local CLIs only —
  // the hosted OpenPrompt agent lives on Plan & usage.
  const rows: AgentRow[] = (
    compact
      ? KNOWN_CLIS.map(k => status?.agents.find(a => a.id === k.id) ?? placeholderRow(k))
      : (status?.agents ?? KNOWN_CLIS.map(placeholderRow))
  ).filter(a => a.id !== 'openprompt');

  return (
    <div className="min-w-0 space-y-3">
      {showRoster && (
        <div className="min-w-0 divide-y overflow-hidden rounded-xl border">
          {rows.map(a => (
            <AgentLine
              key={a.id}
              agent={a}
              busy={busy}
              compact={compact}
              onConnect={() => void connect(a.id)}
              onDisconnect={() => void disconnect(a.id)}
              onModel={m => void pickModel(a.id, m)}
            />
          ))}
        </div>
      )}

      {!compact && onFeature && status?.bound && (
        <div className="divide-y rounded-xl border">
          <FeatureToggle
            id="commit-agent"
            label="Write commit messages"
            description="From staged changes."
            on={status.commitAgent}
            onChange={v => {
              setStatus({ ...status, commitAgent: v });
              onFeature({ commitAgent: v });
            }}
          />
          <FeatureToggle
            id="enhance-agent"
            label="Improve prompts (Enhance)"
            description="With project context."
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

/**
 * Hosted OpenPrompt agent: on when the plan includes it, off otherwise.
 * No Connect / Disconnect - Pro is the switch. Models are picked in Build / Test.
 */
export function OpenPromptAgentPanel({ allowed }: { allowed: boolean }) {
  return (
    <div className="min-w-0 overflow-hidden rounded-xl border">
      <div className="flex min-w-0 flex-wrap items-center gap-2 p-3 sm:gap-3">
        {allowed ? (
          <CheckCircle2Icon className="size-5 shrink-0 text-emerald-600 dark:text-emerald-500" />
        ) : (
          <span className="size-5 shrink-0" />
        )}
        <div className="min-w-0 flex-1 basis-[min(100%,10rem)]">
          <p className="truncate text-sm font-normal leading-relaxed">OpenPrompt</p>
          <p className="truncate text-sm text-muted-foreground">
            {allowed ? 'Connected · included on Pro' : 'Pro plan only.'}
          </p>
        </div>
      </div>
    </div>
  );
}

export function FeatureToggle({
  id,
  label,
  description,
  on,
  onChange,
  className,
}: {
  id: string;
  label: string;
  description: string;
  on: boolean;
  onChange: (on: boolean) => void;
  className?: string;
}) {
  return (
    <div className={cn('flex items-center justify-between gap-4 px-4 py-3', className)}>
      <div className="min-w-0 space-y-0.5">
        <Label htmlFor={id} className="font-normal">
          {label}
        </Label>
        <p className="text-sm leading-relaxed text-muted-foreground">{description}</p>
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
  onModel,
}: {
  agent: AgentRow;
  busy: string;
  compact: boolean;
  onConnect: () => void;
  onDisconnect: () => void;
  onModel: (model: string) => void;
}) {
  const working = busy === agent.id;
  const binding = agent.connected ? agent.binding : undefined;
  // The hosted agent has no CLI, so its "not ready" state is "sign in", not
  // "install something".
  const hosted = agent.id === 'openprompt';
  const detail = binding
    ? hosted
      ? 'Connected · hosted'
      : `Connected · ${[binding.agent, binding.agentVersion].filter(Boolean).join(' ')}`
    : agent.cliVersion
      ? agent.cliVersion
      : agent.command
        ? hosted
          ? 'Ready · nothing to install'
          : 'Ready to connect'
        : hosted
          ? 'Pro plan only'
          : 'Install this CLI, then connect';

  // Models the agent listed when it connected. Onboarding stays a one-click
  // Connect - the choice lives in Settings.
  const models = compact ? [] : (binding?.models ?? []);

  return (
    <div
      className={cn(
        'grid items-center gap-x-3 gap-y-2 p-3',
        compact
          ? 'grid-cols-[auto_minmax(0,1fr)_auto]'
          : 'grid-cols-[auto_minmax(0,1fr)] sm:grid-cols-[auto_minmax(0,1fr)_minmax(16rem,22rem)_auto]'
      )}
    >
      {binding ? (
        <CheckCircle2Icon className="size-5 shrink-0 text-emerald-600 dark:text-emerald-500" />
      ) : (
        <span className="size-5 shrink-0" />
      )}
      <div className="min-w-0">
        <p className="truncate text-sm font-normal leading-relaxed">{agent.label}</p>
        <p className="truncate text-sm text-muted-foreground">{detail}</p>
      </div>
      {!compact &&
        (models.length > 0 ? (
          <select
            aria-label={`Model for ${agent.label}`}
            className={cn(modelSelectClass, 'col-span-2 sm:col-span-1')}
            value={binding?.model ?? ''}
            disabled={!!busy}
            onChange={e => onModel(e.target.value)}
          >
            <option value="">Default model</option>
            {models.map(m => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>
        ) : (
          <span className="hidden sm:block" />
        ))}
      {hosted ? (
        <span className="hidden sm:block" />
      ) : binding ? (
        <div
          className={cn(
            'flex shrink-0 gap-2',
            !compact && 'col-span-2 justify-end sm:col-span-1 sm:justify-start'
          )}
        >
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
          className={cn(
            'shrink-0',
            !compact && 'col-span-2 justify-self-end sm:col-span-1 sm:justify-self-start'
          )}
          size="sm"
          disabled={!!busy}
          onClick={onConnect}
        >
          {working ? 'Connecting…' : 'Connect'}
        </Button>
      )}
    </div>
  );
}
