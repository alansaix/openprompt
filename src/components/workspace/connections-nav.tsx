import * as React from 'react';
import { toast } from 'sonner';
import { ChevronDownIcon, TerminalIcon, TriangleAlertIcon } from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { SwitchToggle } from '@/components/agent-setup';
import { Badge } from '@/components/ui/badge';
import { buttonVariants } from '@/components/ui/button';
import { ToolbarSegment, topBarCellClass } from '@/components/project-picker';
import { sourceMeta } from '@/components/workspace/shared';
import { PermissionDialog } from '@/components/permission-dialog';
import { permissionKey } from '@/lib/legal';
import { useAgentStatus } from '@/lib/use-agent-status';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { cn } from '@/lib/utils';
import {
  agentStatus,
  getStore,
  permissionStatus,
  revokePermission,
  saveSettings,
  type AgentRow,
  type Settings,
} from '@/store';

/** IDEs OpenPrompt can capture prompts from. Mirrors Settings → Capture sources. */
const CAPTURE_SOURCES = ['claude', 'cursor', 'antigravity', 'codex', 'vscode'] as const;

const Dot = ({ on, warn }: { on: boolean; warn?: boolean }) => (
  <span
    aria-hidden
    className={
      'size-1.5 shrink-0 rounded-full ' +
      (warn ? 'bg-amber-500' : on ? 'bg-emerald-500' : 'bg-muted-foreground/40')
    }
  />
);

const BADGE_TONES = {
  ok: 'border-emerald-500/30 bg-emerald-500/10 text-emerald-700! dark:text-emerald-400!',
  warn: 'border-amber-500/30 bg-amber-500/10 text-amber-700! dark:text-amber-400!',
  idle: 'text-muted-foreground!',
  off: 'border-dashed text-muted-foreground!',
};

/**
 * An agent's state in the menu. The `!` holds each colour when the row is
 * hovered, which otherwise repaints everything inside it in one colour.
 */
const StatusBadge = ({
  tone,
  children,
}: {
  tone: keyof typeof BADGE_TONES;
  children: React.ReactNode;
}) => (
  <Badge variant="outline" className={cn('h-5 px-1.5 font-normal', BADGE_TONES[tone])}>
    {children}
  </Badge>
);

/** Why a connected agent would fail every prompt, in a few words; '' when nothing says so. */
const agentIssue = (a: AgentRow) =>
  a.binding?.authError ? 'Needs sign-in' : a.binding?.problem ? 'Not answering' : '';

/**
 * The switch shows the state; the menu row around it takes the click, so the two
 * cannot both fire on one press.
 */
const Inert = ({ children }: { children: React.ReactNode }) => (
  <span className="pointer-events-none shrink-0" aria-hidden>
    {children}
  </span>
);

/**
 * What is connected, in the bar: which agent CLIs can run work, and which IDEs
 * are captured from. Both were previously only legible from Settings.
 */
export function ConnectionsNav({
  onOpenSettings,
  showAgents = true,
  showIdes = true,
}: {
  onOpenSettings: () => void;
  showAgents?: boolean;
  showIdes?: boolean;
}) {
  const status = useAgentStatus();
  const agents = status?.agents ?? [];
  // A team can keep capture on: switches that are on stay on.
  const captureLocked = !useTeamRules().can('changeCapture');
  const [sources, setSources] = React.useState<Settings['sources']>(undefined);
  /** Capture reads nothing without this grant, however the per-IDE toggles look. */
  const [ideGranted, setIdeGranted] = React.useState(true);
  const [askIde, setAskIde] = React.useState(false);

  const load = React.useCallback(() => {
    // Opening the menu asks again; until the answer it shows what was last known.
    void agentStatus().catch(() => {});
    getStore()
      .then(s => setSources(s.settings?.sources))
      .catch(() => {});
    permissionStatus()
      .then(p => setIdeGranted((p.granted?.[permissionKey('ide')]?.grantedAt ?? 0) > 0))
      .catch(() => {});
  }, []);

  React.useEffect(() => load(), [load]);

  const connected = agents.filter(a => a.connected);
  /**
   * Like the IDEs' warning: the chat cannot run as things stand. Nothing is
   * connected, or something connected would fail every prompt sent to it. Not
   * for agents left unconnected - most people connect one or two of them.
   */
  const troubled = connected.filter(a => agentIssue(a));
  const agentWarn = !status
    ? ''
    : connected.length === 0
      ? 'No agent connected - the chat has nothing to run on'
      : troubled.length > 0
        ? `${troubled.map(a => a.label).join(', ')} can't run right now`
        : '';
  const captureOn = CAPTURE_SOURCES.filter(k => sources?.[k] !== false);

  const toggleSource = async (key: string, on: boolean) => {
    try {
      const next = await saveSettings({ sources: { ...sources, [key]: on } });
      setSources(next.settings?.sources);
    } catch (e) {
      toast.error(String(e));
    }
  };

  const stopCapture = async () => {
    try {
      await revokePermission(permissionKey('ide'));
      setIdeGranted(false);
      toast('IDE capture off');
    } catch (e) {
      toast.error(String(e));
    }
  };

  /** `warn` is what is wrong, for the tooltip; '' when nothing is. */
  const cell = (label: string, count: number, total: number, warn = '') => (
    <button
      type="button"
      className={topBarCellClass}
      title={warn || `${count} of ${total} connected`}
    >
      <ToolbarSegment compact label={label} className="pointer-events-none">
        {warn ? (
          <TriangleAlertIcon className="size-4 shrink-0 text-amber-500" />
        ) : (
          <Dot on={count > 0} />
        )}
        <span className="min-w-0 truncate">
          {label} ({count})
        </span>
        <ChevronDownIcon className="size-4 shrink-0 opacity-50" />
      </ToolbarSegment>
    </button>
  );

  return (
    <div className="contents">
      {showAgents && (
        <DropdownMenu onOpenChange={o => o && load()}>
          <DropdownMenuTrigger
            render={cell('Agents', connected.length, agents.length, agentWarn)}
          />
          <DropdownMenuContent align="start" className="w-64">
            <DropdownMenuGroup>
              <DropdownMenuLabel>Agent CLIs</DropdownMenuLabel>
              {agents.length === 0 ? (
                <DropdownMenuItem disabled>No agent CLIs found</DropdownMenuItem>
              ) : (
                agents.map(a => {
                  const issue = a.connected ? agentIssue(a) : '';
                  return (
                    <DropdownMenuItem key={a.id} onClick={onOpenSettings}>
                      <span className="min-w-0 flex-1 truncate">{a.label}</span>
                      <StatusBadge
                        tone={issue ? 'warn' : a.connected ? 'ok' : a.cliFound ? 'idle' : 'off'}
                      >
                        {issue ||
                          (a.connected
                            ? 'Connected'
                            : a.cliFound
                              ? 'Not connected'
                              : 'Not installed')}
                      </StatusBadge>
                    </DropdownMenuItem>
                  );
                })
              )}
              {agentWarn && (
                <p className="px-2 py-1.5 text-xs leading-relaxed text-muted-foreground">
                  {connected.length === 0
                    ? 'The chat runs on the agents you connect. Connect one to start.'
                    : `Prompts sent to ${troubled.length > 1 ? 'them' : 'it'} fail until this is fixed. Open Settings to sign in or refresh.`}
                </p>
              )}
            </DropdownMenuGroup>
            <DropdownMenuSeparator />
            {/* A menu item still, so arrow keys reach it; it only looks like a button. */}
            <DropdownMenuItem
              onClick={onOpenSettings}
              className={cn(
                buttonVariants({ size: 'sm' }),
                'm-1 flex justify-center focus:bg-primary/80 focus:text-primary-foreground not-data-[variant=destructive]:focus:**:text-primary-foreground'
              )}
            >
              <TerminalIcon className="size-3.5 shrink-0" />
              Connect to OpenPrompt
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      )}

      {showIdes && (
        <DropdownMenu onOpenChange={o => o && load()}>
          <DropdownMenuTrigger
            render={cell(
              'IDEs',
              captureOn.length,
              CAPTURE_SOURCES.length,
              ideGranted ? '' : 'IDE monitoring is not allowed - nothing is being captured'
            )}
          />
          <DropdownMenuContent align="start" className="w-64">
            <DropdownMenuGroup>
              <DropdownMenuLabel>IDE capture</DropdownMenuLabel>
              {/* The master switch: without this grant the watcher reads nothing,
                whatever the per-IDE toggles below say. */}
              <DropdownMenuItem
                // Revoking leaves the menu up to show the result; asking for the
                // grant opens a dialog, so the menu gets out of its way.
                closeOnClick={!ideGranted}
                disabled={ideGranted && captureLocked}
                title={ideGranted && captureLocked ? LOCKED_BY_TEAM : undefined}
                onClick={() => (ideGranted ? void stopCapture() : setAskIde(true))}
              >
                <Dot on={ideGranted} warn={!ideGranted} />
                <span className="min-w-0 flex-1 truncate">Monitor my IDEs</span>
                <Inert>
                  <SwitchToggle
                    id="ide-capture"
                    checked={ideGranted}
                    onCheckedChange={() => {}}
                    small
                  />
                </Inert>
              </DropdownMenuItem>
              {!ideGranted && (
                <p className="px-2 py-1.5 text-xs leading-relaxed text-muted-foreground">
                  Prompts you type in your IDEs are not being captured. Allow monitoring to start.
                </p>
              )}
            </DropdownMenuGroup>
            <DropdownMenuSeparator />
            <DropdownMenuGroup>
              <DropdownMenuLabel>Captured for prompts</DropdownMenuLabel>
              {CAPTURE_SOURCES.map(key => {
                const on = sources?.[key] !== false;
                return (
                  <DropdownMenuItem
                    key={key}
                    disabled={!ideGranted || (on && captureLocked)}
                    title={on && captureLocked ? LOCKED_BY_TEAM : undefined}
                    closeOnClick={false}
                    onClick={() => void toggleSource(key, !on)}
                  >
                    <Dot on={on && ideGranted} />
                    <span className="min-w-0 flex-1 truncate">{sourceMeta(key).label}</span>
                    <Inert>
                      <SwitchToggle
                        id={`capture-${key}`}
                        checked={on}
                        onCheckedChange={() => {}}
                        disabled={!ideGranted}
                        small
                      />
                    </Inert>
                  </DropdownMenuItem>
                );
              })}
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      )}

      {askIde && (
        <PermissionDialog
          open
          kind="ide"
          onOpenChange={open => !open && setAskIde(false)}
          onGranted={() => {
            setAskIde(false);
            setIdeGranted(true);
            toast('IDE capture on - prompts are captured from your next one');
          }}
        />
      )}
    </div>
  );
}
