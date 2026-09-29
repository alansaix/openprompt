import * as React from 'react';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import {
  AlertTriangleIcon,
  CheckCircle2Icon,
  CopyIcon,
  ExternalLinkIcon,
  RefreshCwIcon,
} from 'lucide-react';
import { toast } from 'sonner';
import { listen } from '@tauri-apps/api/event';

import { Button } from '@/components/ui/button';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { PermissionDialog } from '@/components/permission-dialog';
import { permissionKey } from '@/lib/legal';
import { useAgentStatus } from '@/lib/use-agent-status';
import { Label } from '@/components/ui/label';
import { cn } from '@/lib/utils';
import {
  AGENT_HEALTH_EVENT,
  AGENT_STATUS_CHANGED,
  agentStatus,
  cachedAgentStatus,
  connectAgent,
  openUrl,
  refreshAgent,
  permissionStatus,
  disconnectAgent,
  setAgentModel,
  type AgentRow,
  type AgentStatus,
} from '@/store';

const DEFAULT_MODEL = '__default';

/** The CLI's own "use the default" catalog row - same choice as our empty pick. */
function isCliDefaultOption(o: { value: string; label: string }) {
  const id = o.value.trim().toLowerCase();
  const label = o.label.trim().toLowerCase();
  return (
    id === 'default' ||
    id === 'auto' ||
    label === 'default' ||
    label === 'default model' ||
    label === 'auto' ||
    label.startsWith('auto (')
  );
}

/** Portaled so the open list isn’t clipped, and wide enough for long names. */
export function ModelSelect({
  label,
  value,
  disabled,
  onChange,
  options,
  placeholder = 'Default model',
  className,
}: {
  label: string;
  value: string;
  disabled?: boolean;
  onChange: (v: string) => void;
  options: { value: string; label: string }[];
  placeholder?: string;
  className?: string;
}) {
  const seen = new Set<string>();
  const catalog = options.filter(o => {
    if (!o.value || o.value === DEFAULT_MODEL || isCliDefaultOption(o)) return false;
    if (seen.has(o.value)) return false;
    seen.add(o.value);
    return true;
  });
  const labels: Record<string, string> = { [DEFAULT_MODEL]: placeholder };
  for (const o of catalog) labels[o.value] = o.label;
  const current = !value || isCliDefaultOption({ value, label: value }) ? DEFAULT_MODEL : value;
  return (
    <Select
      items={labels}
      value={current}
      onValueChange={v => onChange(!v || v === DEFAULT_MODEL ? '' : v)}
      disabled={disabled}
      modal={false}
    >
      <SelectTrigger aria-label={label} className={cn('h-8 w-36 shrink-0', className)}>
        <SelectValue placeholder={placeholder} className="min-w-0 truncate" />
      </SelectTrigger>
      <SelectContent
        align="start"
        alignItemWithTrigger={false}
        className="z-[80] w-max min-w-(--anchor-width) max-w-[min(28rem,calc(100vw-2rem))] overflow-x-visible"
      >
        <SelectItem value={DEFAULT_MODEL}>{placeholder}</SelectItem>
        {catalog.map(o => (
          <SelectItem key={o.value} value={o.value}>
            {o.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

/**
 * Known local CLIs — shown immediately so Connect never waits on a scan.
 *
 * No install command here: it is platform-specific (`curl … | bash` on macOS and
 * Linux, PowerShell on Windows) and the scan that replaces these rows carries the
 * right one for this machine. Duplicating it would mean shipping a command that
 * is wrong on two platforms out of three.
 */
const KNOWN_CLIS: { id: string; label: string; cli: string }[] = [
  { id: 'claude', label: 'Claude', cli: 'claude' },
  { id: 'codex', label: 'Codex', cli: 'codex' },
  { id: 'cursor', label: 'Cursor', cli: 'cursor-agent' },
  { id: 'antigravity', label: 'Antigravity', cli: 'agy' },
  { id: 'copilot', label: 'Copilot', cli: 'copilot' },
];

function placeholderRow(k: (typeof KNOWN_CLIS)[number]): AgentRow {
  return {
    id: k.id,
    label: k.label,
    cli: k.cli,
    // Filled in by the scan; the row renders no install line until then.
    install: '',
    cliFound: false,
    cliPath: null,
    command: null,
    via: null,
    connected: false,
  };
}

/** Detect coding-agent CLIs here, connect any combination, show what's connected. */
export function AgentSetup({
  compact = false,
  showRoster = true,
  framed = true,
  onConnected,
  onLoaded,
  onFeature,
}: {
  compact?: boolean;
  /** Settings hides the CLI list so Enhance/Commit stay out of Agent Mode. */
  showRoster?: boolean;
  /** False when this list is already inside a shared bordered roster. */
  framed?: boolean;
  onConnected?: (status: AgentStatus) => void;
  /** Fires once the CLI scan finishes (success or empty result). */
  onLoaded?: (status: AgentStatus | null) => void;
  /** Settings only: which jobs the connected agents should do. */
  onFeature?: (patch: { enhanceAgent?: boolean; commitAgent?: boolean }) => void;
}) {
  // The last known status renders on the first frame; the scan below refreshes it.
  const [status, setStatus] = React.useState<AgentStatus | null>(cachedAgentStatus);
  const [busy, setBusy] = React.useState('');
  const [error, setError] = React.useState('');
  /** The agent waiting on permission, if Connect was pressed without one. */
  const [asking, setAsking] = React.useState<{ id: string; label: string } | null>(null);
  const [granted, setGranted] = React.useState<Record<string, unknown>>({});

  React.useEffect(() => {
    permissionStatus()
      .then(p => setGranted(p.granted))
      .catch(() => setGranted({}));
  }, []);

  React.useEffect(() => {
    // Follow every later answer as well - a Connect in another view, or a
    // background probe that found something new - so this list never lags.
    const onStatus = (e: Event) => setStatus((e as CustomEvent<AgentStatus>).detail);
    window.addEventListener(AGENT_STATUS_CHANGED, onStatus);
    const unlisten = listen(AGENT_HEALTH_EVENT, () => void agentStatus().catch(() => {}));
    agentStatus()
      .then(next => {
        setStatus(next);
        onLoaded?.(next);
      })
      .catch(e => {
        setError(String(e));
        onLoaded?.(null);
      });
    return () => {
      window.removeEventListener(AGENT_STATUS_CHANGED, onStatus);
      void unlisten.then(f => f());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const apply = (next: AgentStatus) => {
    setStatus(next);
    onConnected?.(next);
  };

  const [scanning, setScanning] = React.useState(false);
  /** Re-scan the machine: what the install block means by "press Refresh". */
  const rescan = async () => {
    if (scanning) return;
    setScanning(true);
    setError('');
    try {
      const next = await agentStatus();
      setStatus(next);
      onLoaded?.(next);
      const ready = next.agents.filter(a => a.id !== 'openprompt' && a.command && !a.connected);
      toast(
        ready.length
          ? `Ready to connect: ${ready.map(a => a.label).join(', ')}`
          : 'No new CLIs found'
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setScanning(false);
    }
  };

  /** First connect asks permission before starting a CLI on this machine. */
  const requestConnect = (id: string, label: string) => {
    if (granted[permissionKey('cli', id)]) {
      void connect(id);
      return;
    }
    setAsking({ id, label });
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

  /**
   * Re-run the handshake for an agent that is already connected.
   *
   * Signing a CLI in happens outside this app, so nothing here finds out that
   * it worked until it asks again. Without this the only cure was to disconnect
   * and connect back. Permission was granted when it was first connected, so
   * this does not ask a second time.
   */
  const refresh = async (id: string) => {
    setBusy(id);
    setError('');
    try {
      const next = await refreshAgent(id);
      apply(next);
      const row = next.agents.find(a => a.id === id);
      const label = row?.label ?? id;
      const stillStuck = row?.binding?.authError;
      if (stillStuck) {
        toast.error(`${label} still isn't signed in`, { description: stillStuck });
      } else {
        toast(`${label} refreshed`);
      }
    } catch (e) {
      setError(String(e));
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

  // Onboarding lists CLIs only. Settings shows OpenPrompt when the plan can connect it.
  const rows: AgentRow[] = (
    compact
      ? KNOWN_CLIS.map(k => status?.agents.find(a => a.id === k.id) ?? placeholderRow(k))
      : (status?.agents ?? KNOWN_CLIS.map(placeholderRow))
  ).filter(a => a.id !== 'openprompt' || (!compact && a.command));

  return (
    <div className={framed ? 'min-w-0 space-y-3' : 'contents'}>
      {showRoster && framed && (
        <div className="flex items-center gap-2">
          <p className="min-w-0 flex-1 text-sm text-muted-foreground">
            Installed something? Re-scan to pick it up.
          </p>
          <Button
            variant="outline"
            size="sm"
            className="h-8 shrink-0 gap-1.5 text-sm font-normal"
            disabled={scanning}
            onClick={() => void rescan()}
          >
            <RefreshCwIcon className={cn('size-3.5', scanning && 'animate-spin')} />
            {scanning ? 'Checking…' : 'Refresh'}
          </Button>
        </div>
      )}
      {showRoster && (
        <div className={framed ? 'min-w-0 divide-y overflow-hidden rounded-xl border' : 'contents'}>
          {rows.map(a => (
            <AgentLine
              key={a.id}
              agent={a}
              busy={busy}
              compact={compact}
              padded={framed}
              onConnect={() =>
                a.id === 'openprompt' ? void connect(a.id) : requestConnect(a.id, a.label)
              }
              onRefresh={() => void refresh(a.id)}
              onDisconnect={() => void disconnect(a.id)}
              onModel={m => void pickModel(a.id, m)}
            />
          ))}
        </div>
      )}

      {!compact && onFeature && status?.bound && (
        <div className="divide-y">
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

      {asking && (
        <PermissionDialog
          open
          kind="cli"
          id={asking.id}
          subject={`${asking.label} · runs on this machine, under your own account with that vendor`}
          onOpenChange={open => !open && setAsking(null)}
          onGranted={() => {
            const id = asking.id;
            setAsking(null);
            setGranted(g => ({ ...g, [permissionKey('cli', id)]: { grantedAt: Date.now() } }));
            void connect(id);
          }}
        />
      )}

      {error && (
        <p className="rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-sm text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

/** Billing lives on the website - Stripe Checkout and the portal are hosted redirects. */
const DASHBOARD_URL = 'https://openprompt.tech/dashboard';

/** Hosted OpenPrompt agent: Connect / Disconnect on Pro and Team, same as a CLI row. */
export function OpenPromptAgentPanel({
  allowed,
  pro,
  onToggled,
}: {
  allowed: boolean;
  /** Pro or Team: the connect switch is on these plans. */
  pro: boolean;
  onToggled?: () => void;
}) {
  const status = useAgentStatus();
  const connected = status?.agents.find(a => a.id === 'openprompt')?.connected ?? allowed;
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState('');

  const toggle = async (on: boolean) => {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      if (on) {
        await connectAgent('openprompt');
        toast('OpenPrompt connected');
      } else {
        await disconnectAgent('openprompt');
        toast('Agent disconnected');
      }
      onToggled?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const canSwitch = pro && allowed;
  const rules = useTeamRules();
  const connectLocked = !rules.can('connectAgents') || !rules.agentAllowed('openprompt');

  return (
    <div className="min-w-0 space-y-2">
      <div
        className={cn(
          'my-1 flex min-w-0 flex-wrap items-center gap-2 rounded-lg border px-3 py-3 sm:gap-3',
          canSwitch ? 'border-border bg-muted/40' : 'border-primary/30 bg-primary/5'
        )}
      >
        <div className="min-w-0 flex-1 basis-[min(100%,10rem)]">
          <p className="flex items-center gap-2 truncate text-sm font-normal leading-relaxed">
            OpenPrompt
            {!pro && (
              <span className="rounded-full bg-primary/15 px-1.5 py-0.5 text-xs font-medium text-primary">
                Pro
              </span>
            )}
          </p>
          <p className="truncate text-sm text-muted-foreground">
            {canSwitch
              ? connected
                ? 'Connected · no CLI to install'
                : 'Ready to connect · no CLI to install'
              : 'Included on Pro and Team · no CLI to install'}
          </p>
        </div>
        {canSwitch ? (
          connected ? (
            <Button
              variant="ghost"
              size="sm"
              className="h-8 shrink-0"
              disabled={busy}
              onClick={() => void toggle(false)}
            >
              {busy ? 'Disconnecting…' : 'Disconnect'}
            </Button>
          ) : (
            <Button
              size="sm"
              className="h-8 shrink-0"
              disabled={busy || connectLocked}
              title={connectLocked ? LOCKED_BY_TEAM : undefined}
              onClick={() => void toggle(true)}
            >
              {busy ? 'Connecting…' : 'Connect'}
            </Button>
          )
        ) : (
          <Button
            size="sm"
            className="h-8 shrink-0 gap-1.5 text-sm"
            onClick={() => void openUrl(DASHBOARD_URL).catch(() => {})}
          >
            Upgrade to Pro
            <ExternalLinkIcon className="size-3.5" />
          </Button>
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

export function FeatureToggle({
  id,
  label,
  description,
  on,
  onChange,
  className,
  disabled = false,
}: {
  id: string;
  label: string;
  description: string;
  on: boolean;
  onChange: (on: boolean) => void;
  className?: string;
  disabled?: boolean;
}) {
  return (
    <div
      className={cn(
        'flex items-center justify-between gap-4 py-3',
        disabled && 'opacity-60',
        className
      )}
    >
      <div className="min-w-0 flex-1 space-y-0.5">
        <Label htmlFor={id} className="font-normal">
          {label}
        </Label>
        <p className="text-sm leading-relaxed text-muted-foreground">{description}</p>
      </div>
      <SwitchToggle id={id} checked={on} onCheckedChange={onChange} disabled={disabled} />
    </div>
  );
}

/** The app's on/off switch. Exported so other surfaces show the same control. */
export function SwitchToggle({
  id,
  checked,
  onCheckedChange,
  disabled = false,
  small = false,
}: {
  id: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  /** For menu rows, where the settings-page size crowds the line. */
  small?: boolean;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        'relative inline-flex shrink-0 rounded-full border-2 border-transparent transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-50',
        small ? 'h-4 w-7' : 'h-5 w-9',
        checked ? 'bg-primary' : 'bg-input dark:bg-input/80'
      )}
    >
      <span
        className={cn(
          'pointer-events-none block rounded-full bg-background shadow-sm ring-1 ring-foreground/10 transition-transform',
          small ? 'size-3' : 'size-4',
          checked ? (small ? 'translate-x-3' : 'translate-x-4') : 'translate-x-0'
        )}
      />
    </button>
  );
}

function AgentLine({
  agent,
  busy,
  compact,
  padded,
  onConnect,
  onRefresh,
  onDisconnect,
  onModel,
}: {
  agent: AgentRow;
  busy: string;
  compact: boolean;
  padded: boolean;
  onConnect: () => void;
  /** Re-run the handshake for a connected agent — after signing its CLI in. */
  onRefresh: () => void;
  onDisconnect: () => void;
  onModel: (model: string) => void;
}) {
  const working = busy === agent.id;
  const binding = agent.connected ? agent.binding : undefined;
  const rules = useTeamRules();
  // The team rules out this agent, or connecting (and model changes) altogether.
  const blocked = agent.blocked === true || !rules.agentAllowed(agent.id);
  const connectLocked = blocked || !rules.can('connectAgents');
  // Hosted agent: "not ready" means sign in, not install a CLI.
  const hosted = agent.id === 'openprompt';
  /**
   * Connected, but the CLI told us it has no account behind it. The handshake
   * only proves the program starts — every prompt fails until this is dealt
   * with, so it must not read as a working connection.
   */
  const needsSignIn = !!binding?.authError;
  const detail = blocked
    ? 'Not allowed by your team'
    : needsSignIn
      ? 'Connected · not signed in'
      : binding
        ? hosted
          ? 'Connected · hosted'
          : `Connected · ${[binding.agent, binding.agentVersion].filter(Boolean).join(' ')}`
        : hosted
          ? agent.command
            ? 'Ready · nothing to install'
            : 'Recommended · no CLI to install'
          : agent.command || agent.cliFound
            ? (agent.cliVersion ?? 'Installed')
            : 'Not installed';

  // Models from connect-time; onboarding hides the picker (choice is in Settings).
  const models = compact ? [] : (binding?.models ?? []);

  return (
    <div className={cn('flex items-center gap-3 py-3', padded && 'px-3')}>
      {needsSignIn ? (
        <AlertTriangleIcon className="size-5 shrink-0 text-amber-600 dark:text-amber-500" />
      ) : binding ? (
        <CheckCircle2Icon className="size-5 shrink-0 text-emerald-600 dark:text-emerald-500" />
      ) : (
        <span className="size-5 shrink-0" />
      )}
      <div className="min-w-[7rem] flex-1">
        <p className="text-sm font-normal leading-relaxed">{agent.label}</p>
        <p className="truncate text-sm text-muted-foreground">{detail}</p>
        {/* Can't connect yet: the command that fixes it is right here to copy. */}
        {!binding && !agent.command && agent.install && (
          <div className="mt-1.5 rounded-md border bg-muted/40 p-2">
            <p className="pb-1.5 text-xs leading-relaxed text-muted-foreground">
              Paste this into a terminal to install it, then press{' '}
              <span className="font-medium text-foreground">Refresh</span>.
            </p>
            <div className="flex items-start gap-2">
              {/* break-all, not truncate: a half-shown command cannot be typed out */}
              <code className="min-w-0 flex-1 font-mono text-xs break-all text-foreground">
                {agent.install}
              </code>
              <Button
                variant="outline"
                size="sm"
                className="h-6 shrink-0 gap-1 px-1.5 text-xs font-normal"
                onClick={() => {
                  void navigator.clipboard.writeText(agent.install);
                  toast('Install command copied');
                }}
              >
                <CopyIcon className="size-3 shrink-0" />
                Copy
              </Button>
            </div>
          </div>
        )}
        {/* The CLI's own words, not a paraphrase: it usually names the exact
            command to run. Sign in outside the app, then press Refresh. */}
        {needsSignIn && (
          <p className="mt-1 rounded-md bg-amber-500/10 px-2 py-1 text-xs leading-relaxed text-amber-700 dark:text-amber-400">
            {binding?.authError} Sign in, then press Refresh.
          </p>
        )}
      </div>
      {!compact && models.length > 0 && (
        <ModelSelect
          label={`Model for ${agent.label}`}
          value={binding?.model ?? ''}
          disabled={!!busy || connectLocked}
          onChange={onModel}
          options={models.map(m => ({ value: m.id, label: m.label }))}
        />
      )}
      {binding ? (
        <div className="flex shrink-0 gap-1.5">
          {/* Settings only, except on a row that is signed out: there this is the
              only way back to a working connection, so the clutter earns itself. */}
          {!hosted && (!compact || needsSignIn) && (
            <Button
              variant={needsSignIn ? 'default' : 'outline'}
              size="sm"
              disabled={!!busy || connectLocked}
              title={
                connectLocked
                  ? LOCKED_BY_TEAM
                  : 'Re-run the handshake — use this after signing the CLI in'
              }
              onClick={onRefresh}
            >
              <RefreshCwIcon className={cn('size-3.5', working && 'animate-spin')} />
              {working ? 'Refreshing…' : 'Refresh'}
            </Button>
          )}
          <Button variant="ghost" size="sm" disabled={!!busy} onClick={onDisconnect}>
            Disconnect
          </Button>
        </div>
      ) : (
        <Button
          className="relative shrink-0 overflow-hidden transition-colors"
          size="sm"
          // Hosted: sign in. CLI: the binary has to be on this machine.
          disabled={!!busy || !agent.command || connectLocked}
          title={
            connectLocked
              ? LOCKED_BY_TEAM
              : agent.command
                ? hosted
                  ? 'Use the hosted agent in the chat'
                  : `Use ${agent.label} in the OpenPrompt chat. Nothing is downloaded.`
                : hosted
                  ? 'Sign in to OpenPrompt first'
                  : 'Run the install command below first'
          }
          onClick={onConnect}
        >
          {/* Names what it connects to: an installed CLI reads a bare "Connect" as a download. */}
          <span className="invisible" aria-hidden>
            {hosted ? 'Connecting…' : 'Connect to OpenPrompt'}
          </span>
          <span className="absolute inset-0 grid place-items-center">
            {working ? 'Connecting…' : hosted ? 'Connect' : 'Connect to OpenPrompt'}
          </span>
        </Button>
      )}
    </div>
  );
}
