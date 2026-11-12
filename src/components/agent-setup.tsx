import * as React from 'react';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import {
  CopyIcon,
  DownloadIcon,
  ExternalLinkIcon,
  Loader2Icon,
  LogInIcon,
  RefreshCwIcon,
  Trash2Icon,
} from 'lucide-react';
import { toast } from 'sonner';
import { listen } from '@tauri-apps/api/event';

import { Button } from '@/components/ui/button';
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { PermissionDialog } from '@/components/permission-dialog';
import { AgentLogo, StatusBadge, type BadgeTone } from '@/components/workspace/shared';
import { permissionKey } from '@/lib/legal';
import { Label } from '@/components/ui/label';
import { cn } from '@/lib/utils';
import { manualCommand, signInCommand } from '@/lib/agent-errors';
import { signInTerminal } from '@/lib/terminals';
import {
  AGENT_HEALTH_EVENT,
  AGENT_INSTALL_EVENT,
  AGENT_STATUS_CHANGED,
  agentStatus,
  cachedAgentStatus,
  connectAgent,
  installAgent,
  openEditor,
  openUrl,
  rescanAgents,
  uninstallAgent,
  refreshAgent,
  permissionStatus,
  disconnectAgent,
  setAgentModel,
  type AgentRow,
  type AgentStatus,
} from '@/store';

/** Where "Get Node.js" goes: the adapters and most of these CLIs are npm packages. */
const NODE_DOWNLOAD_URL = 'https://nodejs.org/en/download';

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

/** The CLI is here, or at least something that starts it is. */
const onThisMachine = (a: AgentRow) => a.connected || a.cliFound || !!a.command;

/**
 * The CLI is here and only the adapter that drives it is not (Claude, Codex).
 * Connect fetches that itself, so the row offers Connect, not a second Install.
 */
const adapterOnly = (a: AgentRow) => !a.connected && a.setup === 'adapter';

type Job = 'install' | 'update' | 'uninstall';
/**
 * The install / update / uninstall in flight. Module state, not component state:
 * leaving the page unmounts this list while the backend keeps going, and the
 * list that mounts next (here or in Settings) picks the progress back up.
 */
let running: {
  id: string;
  job: Job;
  log: string[];
  /** Where the job has got to, in the backend's words ("Downloading Node.js… 40% of 51 MB"). */
  stage: string;
} | null = null;
const jobSubscribers = new Set<() => void>();
const setRunning = (next: typeof running) => {
  running = next;
  jobSubscribers.forEach(f => f());
};
const subscribeJob = (f: () => void) => {
  jobSubscribers.add(f);
  return () => void jobSubscribers.delete(f);
};
let jobLogListener: Promise<unknown> | null = null;
/** Mark a job started. Its output is collected whether or not a list is on screen. */
function startJob(id: string, job: Job) {
  jobLogListener ??= listen<{ agent: string; line: string; stage?: boolean }>(
    AGENT_INSTALL_EVENT,
    e => {
      if (running?.id === e.payload.agent) {
        setRunning({
          ...running,
          log: [...running.log.slice(-2), e.payload.line],
          stage: e.payload.stage ? e.payload.line : running.stage,
        });
      }
    }
  );
  setRunning({ id, job, log: [], stage: '' });
}

/** Detect coding-agent CLIs here, connect any combination, show what's connected. */
export function AgentSetup({
  compact = false,
  showRoster = true,
  framed = true,
  onStatus,
  onLoaded,
  onFeature,
}: {
  compact?: boolean;
  /** Settings hides the CLI list so Enhance/Commit stay out of Agent Mode. */
  showRoster?: boolean;
  /** False when this list is already inside a shared bordered roster. */
  framed?: boolean;
  /**
   * Every status this list comes to know: the one it opened with, a connect
   * here or on another screen, a background probe. A caller that only heard
   * about connects made on this screen showed "nothing connected" to someone
   * who arrived with everything connected already.
   */
  onStatus?: (status: AgentStatus) => void;
  /** Fires once the CLI scan finishes (success or empty result). */
  onLoaded?: (status: AgentStatus | null) => void;
  /** Settings only: which jobs the connected agents should do. */
  onFeature?: (patch: { enhanceAgent?: boolean; commitAgent?: boolean }) => void;
}) {
  // The last known status renders on the first frame; the scan below refreshes it.
  const [status, setStatus] = React.useState<AgentStatus | null>(cachedAgentStatus);
  const [busy, setBusy] = React.useState('');
  const [error, setError] = React.useState('');
  /** Onboarding's stand-in for an error: a quiet line on the row that failed. */
  const [note, setNote] = React.useState<{ id: string; text: string } | null>(null);
  /**
   * The command to paste in a terminal after an install or uninstall failed
   * here, on the row it failed for. Installing from inside the app is refused
   * now and then (the OS, a file in use) where the same line in the user's own
   * terminal goes through, so a failure must leave them that line, not only
   * "try again later".
   */
  const [manual, setManual] = React.useState<{ id: string; cmd: string; job: Job } | null>(null);
  /** The agent waiting on permission, if Connect was pressed without one. */
  const [asking, setAsking] = React.useState<{ id: string; label: string } | null>(null);
  const [granted, setGranted] = React.useState<Record<string, unknown>>({});
  /** The install / uninstall running, even if it started on another screen. */
  const job = React.useSyncExternalStore(subscribeJob, () => running);
  // A job outlives the screen that started it; its error then goes to a toast.
  const mounted = React.useRef(true);
  React.useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  /** The row whose Uninstall is waiting on confirmation. */
  const [removing, setRemoving] = React.useState<AgentRow | null>(null);
  /** The row whose CLI sign-in is open in a terminal. */
  const [signingIn, setSigningIn] = React.useState<AgentRow | null>(null);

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
        fail(e);
        onLoaded?.(null);
      });
    return () => {
      window.removeEventListener(AGENT_STATUS_CHANGED, onStatus);
      void unlisten.then(f => f());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // The newest handler, so reporting a status never re-runs on a new closure.
  const reportStatus = React.useRef(onStatus);
  React.useEffect(() => {
    reportStatus.current = onStatus;
  });
  React.useEffect(() => {
    if (status) reportStatus.current?.(status);
  }, [status]);

  /**
   * Back from a terminal or a browser with something still missing here: look
   * again, so a CLI (or Node.js) installed over there is on the list without
   * anyone finding the Refresh button. It only looks - no CLI is started.
   */
  const missing = !!status?.agents.some(a => !a.connected && a.setup);
  React.useEffect(() => {
    if (!showRoster || !missing) return;
    let last = Date.now();
    const onFocus = () => {
      if (running || Date.now() - last < 10_000) return;
      last = Date.now();
      void rescanAgents().catch(() => {});
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [showRoster, missing]);

  /**
   * Settings shows the headline; onboarding a quiet note on the row, since a
   * first-run screen full of errors reads as a broken app. The note is the
   * backend's first line ("Codex needs an update to connect."), which is plain
   * words and says what the row's button is now for - "try again later in
   * Settings" sent people to the same failure there.
   */
  const fail = (e: unknown, id?: string) => {
    console.error(e);
    const headline = String(e).split('\n\n')[0];
    if (!mounted.current) toast.error(headline);
    else if (compact && id) setNote({ id, text: headline });
    else setError(String(e));
  };

  /**
   * An install, update or uninstall that failed. Unlike `fail`, onboarding
   * gets the reason too - the backend's first line is already plain words -
   * and both modes keep the command the error names for the row to show,
   * since running it by hand is the one thing left to do.
   */
  const failJob = (e: unknown, agent: AgentRow, job: Job) => {
    console.error(e);
    const raw = String(e);
    const headline = raw.split('\n\n')[0];
    // Removing by hand is a command only when the error spells one out.
    const cmd = manualCommand(raw) ?? (job === 'uninstall' ? null : agent.install || null);
    if (!mounted.current) {
      toast.error(headline, cmd ? { description: `To do it by hand, run: ${cmd}` } : undefined);
      return;
    }
    if (cmd) setManual({ id: agent.id, cmd, job });
    if (compact) setNote({ id: agent.id, text: headline });
    else setError(raw);
  };

  /** The command did its job: the CLI is there now - or, after an uninstall, gone. */
  const manualDone = (m: { id: string; job: Job }, rows: AgentRow[]) => {
    const row = rows.find(a => a.id === m.id);
    return !!row && (m.job === 'uninstall' ? !row.cliFound : !!row.command);
  };

  /** The command row `a` should offer for a terminal, until it is seen to have worked. */
  const manualFor = (a: AgentRow) =>
    manual?.id === a.id && !manualDone(manual, [a]) ? manual.cmd : '';

  const [scanning, setScanning] = React.useState(false);
  /** Re-scan the machine: what the install block means by "press Refresh". */
  const rescan = async () => {
    if (scanning) return;
    setScanning(true);
    setError('');
    // A fresh look: a row's last failure (an install refused here, say) is
    // not news once what it was about has been done by hand.
    setNote(null);
    try {
      const next = await agentStatus(true);
      setStatus(next);
      // Seen to have worked: a later scan finding the CLI gone again should
      // not bring the old line back as if the install had just failed.
      setManual(m => (m && manualDone(m, next.agents) ? null : m));
      onLoaded?.(next);
      const ready = next.agents.filter(a => a.command && !a.connected);
      toast(
        ready.length
          ? `Ready to connect: ${ready.map(a => a.label).join(', ')}`
          : 'No new CLIs found'
      );
    } catch (e) {
      fail(e);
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

  /**
   * Connect one agent, fetching its adapter first when that is all it lacks.
   *
   * Claude and Codex are driven through an adapter package. On a machine that
   * already had it, Connect was one click; on every other machine the row said
   * "Installed" next to an Install button, and connecting took finding out that
   * a second install was meant. It is one step now, whichever machine it is.
   */
  const connect = async (id: string) => {
    // The newest answer, not this render's: Install hands over to here.
    const row = (cachedAgentStatus() ?? status)?.agents.find(a => a.id === id);
    if (row && adapterOnly(row) && !(await install(row, false, true))) return;
    setBusy(id);
    setError('');
    setNote(null);
    try {
      const next = await connectAgent(id);
      setStatus(next);
      const row = next.agents.find(a => a.id === id);
      // Nobody signed in to it yet: that is the next step, so go straight there.
      if (row?.binding?.authError) setSigningIn(row);
      else toast(`${row?.label ?? id} connected`);
    } catch (e) {
      fail(e, id);
      // Refresh so "not installed" / path details stay accurate after a failed try.
      try {
        setStatus(await agentStatus());
      } catch {
        /* keep prior */
      }
    } finally {
      setBusy('');
    }
  };

  /**
   * Run the row's install command here (again, for `update`). True when it
   * worked. `quiet` is the adapter fetched on the way to a connect: one action
   * to the user, so it ends in one toast - the connect's.
   */
  const install = async (agent: AgentRow, update = false, quiet = false) => {
    if (running) return false;
    const job: Job = update ? 'update' : 'install';
    startJob(agent.id, job);
    setError('');
    setNote(null);
    setManual(null);
    try {
      const next = await installAgent(agent.id, update);
      setStatus(next);
      if (!quiet) toast(`${agent.label} ${update ? 'updated' : 'installed'}`);
      return true;
    } catch (e) {
      failJob(e, agent, job);
      return false;
    } finally {
      setRunning(null);
    }
  };

  /**
   * Install (or update), then carry straight on to connecting it - which is
   * what pressing Install on a "connect your agents" list is for. Only while
   * this list is still on screen: a job that outlived it ends in its toast.
   */
  const installThenConnect = async (agent: AgentRow, update = false) => {
    if (!(await install(agent, update)) || !mounted.current) return;
    const row = cachedAgentStatus()?.agents.find(a => a.id === agent.id);
    if (row?.command && !row.connected && !row.blocked) requestConnect(agent.id, agent.label);
  };

  /** Remove the CLI from this machine (Settings only, after confirming). */
  const uninstall = async (agent: AgentRow) => {
    setRemoving(null);
    if (running) return;
    startJob(agent.id, 'uninstall');
    setError('');
    setManual(null);
    try {
      const next = await uninstallAgent(agent.id);
      setStatus(next);
      toast(
        `${agent.label} uninstalled`,
        next.stillAt ? { description: `Another copy is still at ${next.stillAt}` } : undefined
      );
    } catch (e) {
      failJob(e, agent, 'uninstall');
      // It was disconnected before the removal failed; show that.
      void agentStatus().then(setStatus, () => {});
    } finally {
      setRunning(null);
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
  const refresh = async (id: string, done = 'refreshed') => {
    setBusy(id);
    setError('');
    setNote(null);
    try {
      const next = await refreshAgent(id);
      setStatus(next);
      const row = next.agents.find(a => a.id === id);
      const label = row?.label ?? id;
      if (row?.binding?.authError) {
        toast.error(`${label} still isn't signed in`, {
          description: `Press Sign in, or run ${signInCommand(id, row.cli)} in a terminal.`,
        });
        return false;
      }
      toast(`${label} ${done}`);
      return true;
    } catch (e) {
      fail(e, id);
      return false;
    } finally {
      setBusy('');
    }
  };

  const pickModel = async (id: string, model: string) => {
    try {
      setStatus(await setAgentModel(id, model));
    } catch (e) {
      toast.error(String(e));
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

  // Just the headline; the CLI's own output after it goes to the console.
  const errorSummary = error.split('\n\n')[0];

  const rows: AgentRow[] = compact
    ? KNOWN_CLIS.map(k => status?.agents.find(a => a.id === k.id) ?? placeholderRow(k))
    : (status?.agents ?? KNOWN_CLIS.map(placeholderRow));

  /**
   * Onboarding sorts the list by what is already on this machine, so a new user
   * sees what they have first. Until the scan lands nothing is known either way,
   * and calling everything "not installed" would be wrong for a moment.
   */
  const groups: { title: string; rows: AgentRow[]; empty?: string }[] = !compact
    ? [{ title: '', rows }]
    : !status
      ? [{ title: 'Checking this computer…', rows }]
      : [
          {
            title: 'Installed on this computer',
            rows: rows.filter(onThisMachine),
            empty: 'None found yet. Install one below.',
          },
          { title: 'Available to install', rows: rows.filter(a => !onThisMachine(a)) },
        ].filter(g => g.rows.length || g.empty);

  return (
    <div className={framed ? 'min-w-0 space-y-3' : 'contents'}>
      {showRoster && framed && (
        <div className="flex items-center gap-2">
          <p className="min-w-0 flex-1 text-sm text-muted-foreground">
            Installed one in a terminal? Refresh finds it.
          </p>
          {/* Labelled: every "…then press Refresh" on this list points here. */}
          <Button
            variant="ghost"
            size="sm"
            className="shrink-0 text-muted-foreground"
            disabled={scanning}
            title="Look for the CLIs on this computer again"
            onClick={() => void rescan()}
          >
            <RefreshCwIcon className={cn('size-3.5', scanning && 'animate-spin')} />
            {scanning ? 'Checking…' : 'Refresh'}
          </Button>
        </div>
      )}
      {showRoster &&
        groups.map(g => (
          <div key={g.title} className={framed ? 'min-w-0 space-y-1.5' : 'contents'}>
            {g.title && (
              <p className="text-xs font-medium text-muted-foreground">
                {g.title}
                {g.rows.length > 0 && status ? ` · ${g.rows.length}` : ''}
              </p>
            )}
            {g.rows.length === 0 ? (
              <p className="rounded-lg border border-dashed border-border/70 px-3 py-2.5 text-sm text-muted-foreground">
                {g.empty}
              </p>
            ) : (
              <div
                className={
                  framed
                    ? 'min-w-0 divide-y overflow-hidden rounded-lg border border-border/70'
                    : 'contents'
                }
              >
                {g.rows.map(a => (
                  <AgentLine
                    key={a.id}
                    agent={a}
                    pending={!status}
                    busy={busy || job?.id || ''}
                    compact={compact}
                    padded={framed}
                    note={note?.id === a.id ? note.text : ''}
                    manual={manualFor(a)}
                    job={job?.id === a.id ? job.job : ''}
                    installLog={job?.id === a.id ? job.log : []}
                    jobStage={job?.id === a.id ? job.stage : ''}
                    onInstall={() => void installThenConnect(a, !!a.outdated)}
                    onUninstall={() => setRemoving(a)}
                    onConnect={() => requestConnect(a.id, a.label)}
                    onRefresh={() => void refresh(a.id)}
                    onSignIn={() => setSigningIn(a)}
                    onDisconnect={() => void disconnect(a.id)}
                    onModel={m => void pickModel(a.id, m)}
                  />
                ))}
              </div>
            )}
          </div>
        ))}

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

      {signingIn && (
        <SignInDialog
          agent={signingIn}
          // The CLI's sign-in ended: done if it took, else it stays up to retry.
          onExit={() =>
            void refresh(signingIn.id, 'signed in').then(ok => ok && setSigningIn(null))
          }
          onClose={() => {
            setSigningIn(null);
            void refresh(signingIn.id, 'signed in');
          }}
        />
      )}

      {removing && (
        <AlertDialog open onOpenChange={open => !open && setRemoving(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Uninstall {removing.label}?</AlertDialogTitle>
              <AlertDialogDescription className="break-words">
                This disconnects it and removes {removing.cliPath ?? removing.cli} from this
                computer. Your sign-in and settings for it aren't touched.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>Cancel</AlertDialogCancel>
              <AlertDialogAction variant="destructive" onClick={() => void uninstall(removing)}>
                Uninstall
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}

      {error && !compact && (
        <p className="rounded-lg border border-destructive/30 bg-destructive/5 px-3 py-2 text-sm text-destructive">
          {errorSummary}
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
  label,
}: {
  id: string;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  /** Its name for a screen reader, where no `<Label>` points at it. */
  label?: string;
  /** For menu rows, where the settings-page size crowds the line. */
  small?: boolean;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-label={label}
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

/**
 * The CLI's own sign-in, in a terminal. It opens the vendor's page, which
 * creates an account too, so there is no sign-up step of ours. When it ends,
 * or the dialog closes, the CLI is asked again and the row turns green by itself.
 */
function SignInDialog({
  agent,
  onExit,
  onClose,
}: {
  agent: AgentRow;
  onExit: () => void;
  onClose: () => void;
}) {
  // The newest handler, without restarting the terminal on every render.
  const exit = React.useRef(onExit);
  React.useEffect(() => {
    exit.current = onExit;
  });
  const host = React.useCallback(
    (el: HTMLDivElement | null) =>
      el ? signInTerminal(agent.id, agent.label, el, () => exit.current()) : undefined,
    [agent.id, agent.label]
  );
  return (
    <Dialog open onOpenChange={open => !open && onClose()}>
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>Sign in to {agent.label}</DialogTitle>
          <DialogDescription>
            Finish in the browser page that opens. No account yet? You can create one there.
          </DialogDescription>
        </DialogHeader>
        <div ref={host} className="relative h-64 overflow-hidden rounded-lg border bg-background" />
        <DialogFooter className="sm:items-center sm:justify-between">
          <p className="text-xs text-muted-foreground">
            Or run <code className="font-mono">{signInCommand(agent.id, agent.cli)}</code> in your
            own terminal.
          </p>
          <Button onClick={onClose}>Done</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function AgentLine({
  agent,
  pending,
  busy,
  compact,
  padded,
  note,
  manual,
  job,
  installLog,
  jobStage,
  onInstall,
  onUninstall,
  onConnect,
  onRefresh,
  onSignIn,
  onDisconnect,
  onModel,
}: {
  agent: AgentRow;
  /** The first scan has not answered: nothing is known about this row yet. */
  pending: boolean;
  busy: string;
  compact: boolean;
  padded: boolean;
  /** Onboarding's quiet line for this row's last failure. */
  note: string;
  /** After a failed install or uninstall here: the command for a terminal, to copy. */
  manual: string;
  /** The shell job running on this row, if any. */
  job: '' | 'install' | 'update' | 'uninstall';
  /** Output of that job while it runs. */
  installLog: string[];
  /** Where that job has got to, when the backend has said. */
  jobStage: string;
  onInstall: () => void;
  onUninstall: () => void;
  onConnect: () => void;
  /** Re-run the handshake for a connected agent — after signing its CLI in. */
  onRefresh: () => void;
  /** Open the CLI's own sign-in, for a row that is connected but signed out. */
  onSignIn: () => void;
  onDisconnect: () => void;
  onModel: (model: string) => void;
}) {
  // Connecting or refreshing; a shell job says so through `job` instead.
  const working = busy === agent.id && !job;
  const binding = agent.connected ? agent.binding : undefined;
  const rules = useTeamRules();
  // The team rules out this agent, or connecting (and model changes) altogether.
  const blocked = agent.blocked === true || !rules.agentAllowed(agent.id);
  const connectLocked = blocked || !rules.can('connectAgents');
  /**
   * Connected, but the CLI told us it has no account behind it. The handshake
   * only proves the program starts — every prompt fails until this is dealt
   * with, so it must not read as a working connection.
   */
  const needsSignIn = !!binding?.authError;
  /** It's here, but refused to connect - an old version, or another program by that name. */
  const outdated = !binding && !!agent.outdated && !!agent.command;
  /** The CLI is here; Connect fetches the adapter that drives it, then connects. */
  const needsAdapter = adapterOnly(agent);
  /** The next step needs Node.js and OpenPrompt can't fetch one for this computer. */
  const needsNode = !binding && !!agent.needsNode;
  /** Not on this machine yet, and the scan knows what installs it. */
  const installable = !binding && !agent.command && !needsAdapter && !!agent.install;

  /** Install / Connect will first fetch OpenPrompt's own Node.js: this machine has none new enough. */
  const fetchesNode = !binding && !!agent.fetchesNode;

  const jobText =
    job === 'uninstall'
      ? 'Removing…'
      : // Onboarding has one line for a running job, so it carries the step the
        // backend is on. Settings shows the output itself, just below.
        (compact && jobStage) ||
        (job === 'update'
          ? 'Updating…'
          : needsAdapter
            ? `Downloading ${agent.label}'s connector…`
            : 'Downloading and installing…');

  /**
   * The row in one word and one line. The word is the same on every screen
   * (and in the top bar's menu); the line says what the button will do, so
   * "Installed" never sits unexplained next to a button that downloads.
   */
  const state = ((): { tone: BadgeTone; label: string; detail: string } => {
    if (pending) return { tone: 'idle', label: '', detail: 'Checking…' };
    if (blocked)
      return { tone: 'off', label: 'Not allowed', detail: "Your team doesn't allow this agent." };
    if (needsSignIn)
      return {
        tone: 'warn',
        label: 'Needs sign-in',
        detail: 'Connected, but nobody is signed in to it yet.',
      };
    if (binding?.problem)
      return {
        tone: 'warn',
        label: 'Not answering',
        detail: 'Connected, but it did not answer the last check.',
      };
    if (binding)
      return {
        tone: 'ok',
        label: 'Connected',
        detail:
          [binding.agent, binding.agentVersion].filter(Boolean).join(' ') ||
          agent.cliVersion ||
          'Ready in the OpenPrompt chat',
      };
    if (outdated)
      return {
        tone: 'warn',
        label: 'Needs update',
        detail: "This version can't connect. Update it to continue.",
      };
    if (needsNode)
      return {
        tone: 'warn',
        label: 'Needs Node.js',
        detail: agent.cliFound
          ? 'Installed. Connecting it needs Node.js - install that, then come back.'
          : 'Installing it needs Node.js - install that, then come back.',
      };
    if (needsAdapter)
      return {
        tone: 'idle',
        label: 'Installed',
        detail: fetchesNode
          ? 'Connecting downloads a small connector and Node.js for OpenPrompt, one time.'
          : 'Connecting downloads a small connector, one time.',
      };
    if (agent.command || agent.cliFound)
      return { tone: 'idle', label: 'Installed', detail: agent.cliVersion || 'Ready to connect' };
    return {
      tone: 'off',
      label: 'Not installed',
      detail: fetchesNode
        ? `Installs the ${agent.cli} CLI, and Node.js for OpenPrompt to run it.`
        : `Installs the ${agent.cli} CLI on this computer.`,
    };
  })();
  // A running job, then this row's last failure, speak in place of the line.
  const detail = job ? jobText : note || state.detail;

  // Models from connect-time; onboarding hides the picker (choice is in Settings).
  const models = compact ? [] : (binding?.models ?? []);

  return (
    <div
      className={cn(
        'flex flex-wrap gap-x-3 gap-y-2 py-3',
        // A row grown tall by the command box keeps its mark and button on the name's line.
        manual && !job && !binding ? 'items-start' : 'items-center',
        padded && 'px-3'
      )}
    >
      <span
        className={cn(
          'grid size-8 shrink-0 place-items-center rounded-lg border bg-background',
          // Not here yet: the mark recedes, so what is installed reads first.
          !pending && !binding && !onThisMachine(agent) && 'opacity-60'
        )}
      >
        <AgentLogo id={agent.id} className="size-[1.125rem]" />
      </span>
      <div className="min-w-[9rem] flex-1">
        <div className="flex items-center gap-2">
          <p className="truncate text-sm font-medium leading-relaxed">{agent.label}</p>
          {/* Onboarding groups the rows under "Installed" / "Available to
              install", so a badge saying the same again is only noise there. */}
          {state.label && !(compact && state.tone !== 'ok' && state.tone !== 'warn') && (
            <StatusBadge tone={state.tone}>{state.label}</StatusBadge>
          )}
        </div>
        <p
          className={cn(
            'text-xs leading-relaxed text-pretty text-muted-foreground',
            note && !job && 'text-amber-700 dark:text-amber-400'
          )}
          // The probe's own words, where it is why the row is in trouble.
          title={binding?.problem ?? undefined}
        >
          {detail}
        </p>
        {/* Live progress while a job runs: a bar in onboarding, the output in Settings. */}
        {job && compact ? (
          <div
            className="mt-2 h-1 overflow-hidden rounded-full bg-muted"
            role="progressbar"
            aria-label={`Installing ${agent.label}`}
          >
            <div className="h-full w-2/5 rounded-full bg-primary animate-[indeterminate_1.4s_ease-in-out_infinite] motion-reduce:animate-none" />
          </div>
        ) : job ? (
          <div className="mt-1.5 rounded-md border bg-muted/40 p-2 font-mono text-xs leading-relaxed text-muted-foreground">
            {(installLog.length ? installLog : [jobText]).map((line, i) => (
              <p key={i} className="truncate">
                {line}
              </p>
            ))}
          </div>
        ) : null}
        {/* The job failed here. The same line in the user's own terminal is the
            way past whatever refused it - in onboarding too, where the row
            otherwise left nothing to do but come back later. */}
        {manual && !job && !binding && (
          <div className="mt-1.5 rounded-md border bg-muted/40 p-2 text-xs leading-relaxed text-muted-foreground">
            <p>Run this in a terminal, then press Refresh:</p>
            <div className="mt-1 flex items-center gap-1.5">
              <code className="min-w-0 flex-1 select-all rounded bg-background px-1.5 py-1 font-mono break-words text-foreground">
                {manual}
              </code>
              <Button
                variant="outline"
                size="icon-sm"
                className="shrink-0"
                title="Copy command"
                aria-label="Copy command"
                onClick={() =>
                  void navigator.clipboard
                    .writeText(manual)
                    .then(() => toast('Command copied'))
                    .catch(() => toast.error("Couldn't copy - select the command and copy it"))
                }
              >
                <CopyIcon className="size-3.5" />
              </Button>
            </div>
          </div>
        )}
        {/* Settings: what to do, in one line. The CLI's own words are the tooltip. */}
        {needsSignIn && !compact && (
          <p
            className="mt-1 rounded-md bg-amber-500/10 px-2 py-1 text-xs leading-relaxed text-amber-700 dark:text-amber-400"
            title={binding?.authError ?? undefined}
          >
            Press Sign in, or run{' '}
            <code className="font-mono">{signInCommand(agent.id, agent.cli)}</code> in a terminal
            and press Refresh.
          </p>
        )}
        {/* Connected, but its usage needs the user: Antigravity's is read from
            the running app. Asked again once the app has had time to start. */}
        {binding && !needsSignIn && agent.usageHint && (
          <p className="text-xs leading-relaxed text-muted-foreground">
            {agent.usageHint}{' '}
            <button
              type="button"
              className="underline underline-offset-4 hover:text-foreground"
              onClick={() =>
                void openEditor(agent.id)
                  .then(() => setTimeout(() => void agentStatus().catch(() => {}), 10_000))
                  .catch(e => toast.error(String(e)))
              }
            >
              Open {agent.label}
            </button>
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
          {/* Signed out: the one step left, so it is the row's main button. */}
          {needsSignIn && (
            <Button
              size="sm"
              disabled={!!busy || connectLocked}
              title={connectLocked ? LOCKED_BY_TEAM : `Sign in to ${agent.label}, or sign up`}
              onClick={onSignIn}
            >
              {working ? (
                <Loader2Icon className="size-3.5 animate-spin" />
              ) : (
                <LogInIcon className="size-3.5" />
              )}
              Sign in
            </Button>
          )}
          <Button variant="ghost" size="sm" disabled={!!busy} onClick={onDisconnect}>
            Disconnect
          </Button>
        </div>
      ) : needsNode && !outdated ? (
        // Install or Connect would only fail here. The one useful step is
        // getting Node.js; coming back to this window looks for it again.
        <Button
          variant="outline"
          size="sm"
          className="shrink-0"
          title="Opens nodejs.org. Install Node.js, then come back - this list checks again."
          onClick={() => void openUrl(NODE_DOWNLOAD_URL).catch(e => toast.error(String(e)))}
        >
          <ExternalLinkIcon className="size-3.5" />
          Get Node.js
        </Button>
      ) : installable || outdated ? (
        <Button
          size="sm"
          variant={outdated ? 'default' : 'outline'}
          className="shrink-0"
          disabled={!!busy || connectLocked}
          title={connectLocked ? LOCKED_BY_TEAM : `Runs ${agent.install}, then connects it`}
          onClick={onInstall}
        >
          {job === 'install' || job === 'update' ? (
            <Loader2Icon className="size-3.5 animate-spin" />
          ) : (
            <DownloadIcon className="size-3.5" />
          )}
          {outdated
            ? job === 'update'
              ? 'Updating…'
              : 'Update'
            : job === 'install'
              ? 'Installing…'
              : 'Install'}
        </Button>
      ) : (
        <Button
          className="relative shrink-0 overflow-hidden transition-colors"
          size="sm"
          // The CLI has to be on this machine; its adapter Connect can fetch.
          disabled={!!busy || !(agent.command || needsAdapter) || connectLocked}
          title={
            connectLocked
              ? LOCKED_BY_TEAM
              : needsAdapter
                ? `Use ${agent.label} in the OpenPrompt chat. Downloads what links it to OpenPrompt first - one time.`
                : agent.command
                  ? `Use ${agent.label} in the OpenPrompt chat. Nothing is downloaded.`
                  : 'Waiting for the scan'
          }
          onClick={onConnect}
        >
          {/* Names what it connects to: an installed CLI reads a bare "Connect" as a download. */}
          <span className="invisible" aria-hidden>
            Connect to OpenPrompt
          </span>
          <span className="absolute inset-0 grid place-items-center">
            {job === 'install' ? 'Setting up…' : working ? 'Connecting…' : 'Connect to OpenPrompt'}
          </span>
        </Button>
      )}
      {/* Settings only: refresh sits with uninstall, after Connect / Disconnect. */}
      {!compact && (binding || agent.cliFound) && (
        <div className="flex shrink-0 items-center">
          {binding && (
            <Button
              variant="ghost"
              size="icon-sm"
              className="shrink-0 text-muted-foreground"
              disabled={!!busy || connectLocked}
              title={
                connectLocked
                  ? LOCKED_BY_TEAM
                  : working
                    ? 'Refreshing…'
                    : 'Re-run the handshake — use this after signing the CLI in'
              }
              aria-label={working ? 'Refreshing…' : 'Refresh'}
              onClick={onRefresh}
            >
              <RefreshCwIcon className={cn('size-3.5', working && 'animate-spin')} />
            </Button>
          )}
          {agent.cliFound && (
            <Button
              variant="ghost"
              size="icon-sm"
              className="shrink-0 text-muted-foreground hover:text-destructive"
              disabled={!!busy}
              title={`Uninstall ${agent.label} from this computer`}
              aria-label={`Uninstall ${agent.label}`}
              onClick={onUninstall}
            >
              {job === 'uninstall' ? (
                <Loader2Icon className="size-3.5 animate-spin" />
              ) : (
                <Trash2Icon className="size-3.5" />
              )}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}
