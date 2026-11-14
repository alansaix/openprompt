// What is watching the open project: the IDEs and CLI tools capture reads.
// The sidebar lists All, then each tool, with what each has captured here.
// The bar's menu switches them on and off.

import * as React from 'react';
import { toast } from 'sonner';
import { ChevronDownIcon, LayersIcon, TriangleAlertIcon } from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { SwitchToggle } from '@/components/ui/switch';
import { PermissionDialog } from '@/components/permission-dialog';
import { ToolbarSegment, topBarCellClass } from '@/components/project-picker';
import {
  sidebarItemClass,
  SourceLogo,
  sourceMeta,
  type SourceFilter,
} from '@/components/workspace/shared';
import { permissionKey } from '@/lib/legal';
import { fmtAgo, fmtInt } from '@/lib/usage';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { cn } from '@/lib/utils';
import {
  CAPTURE_CHANGED,
  monitoredTools,
  revokePermission,
  saveSettings,
  type MonitoredTool,
  type Monitoring,
} from '@/store';

/**
 * The tools monitored for a project. `stamp` is anything that changes when the
 * project's prompts do, so the counts follow new captures.
 */
export function useMonitoring(projectId: string, stamp: unknown): Monitoring | null {
  const [held, setHeld] = React.useState<{ projectId: string; data: Monitoring } | null>(null);
  const asked = React.useRef(0);
  const load = React.useCallback(() => {
    // Only the newest answer lands, so a slow one for the last project cannot.
    const mine = ++asked.current;
    monitoredTools(projectId)
      .then(data => {
        if (mine === asked.current) setHeld({ projectId, data });
      })
      .catch(() => {});
  }, [projectId]);
  React.useEffect(load, [load, stamp]);
  React.useEffect(() => {
    // A switch flipped anywhere in the app, or a tool installed while away.
    window.addEventListener(CAPTURE_CHANGED, load);
    window.addEventListener('focus', load);
    return () => {
      window.removeEventListener(CAPTURE_CHANGED, load);
      window.removeEventListener('focus', load);
    };
  }, [load]);
  // Another project's counts are never shown under this one's name.
  return held?.projectId === projectId ? held.data : null;
}

/** Nothing is read at all unless both hold, whatever each tool's switch says. */
const reading = (m: Monitoring) => m.granted && m.engine;
/** Capture is reading this tool on this machine right now. */
const watched = (m: Monitoring, t: MonitoredTool) => reading(m) && t.on && t.found;

const Dot = ({ on, warn }: { on: boolean; warn?: boolean }) => (
  <span
    aria-hidden
    className={cn(
      'size-1.5 shrink-0 rounded-full',
      warn ? 'bg-amber-500' : on ? 'bg-emerald-500' : 'bg-muted-foreground/40'
    )}
  />
);

/**
 * The switch shows the state; the menu row around it takes the click, so the two
 * cannot both fire on one press.
 */
const Inert = ({ children }: { children: React.ReactNode }) => (
  <span className="pointer-events-none shrink-0" aria-hidden>
    {children}
  </span>
);

/** The prompt that grants monitoring, and what opens it. */
function useAllowMonitoring(): [() => void, React.ReactNode] {
  const [open, setOpen] = React.useState(false);
  const dialog = open ? (
    <PermissionDialog
      open
      kind="ide"
      onOpenChange={next => !next && setOpen(false)}
      onGranted={() => {
        setOpen(false);
        toast('Monitoring on - prompts are captured from your next one');
      }}
    />
  ) : null;
  return [() => setOpen(true), dialog];
}

/** In the bar: how many tools are monitored, and the switches for each. */
export function MonitoringMenu({
  monitoring: m,
  paused,
  onOpenSettings,
  onOpenProject,
}: {
  monitoring: Monitoring | null;
  /** Monitoring is paused for this one project. */
  paused: boolean;
  /** Opens Settings on its Capture section. */
  onOpenSettings: () => void;
  /** Opens this project's settings, where it is paused and resumed. */
  onOpenProject: () => void;
}) {
  // A team can keep capture on: switches that are on stay on.
  const captureLocked = !useTeamRules().can('changeCapture');
  const [allow, allowDialog] = useAllowMonitoring();
  const tools = m?.tools ?? [];
  const granted = m?.granted ?? true;
  // What is read for this project: none of it while the project is paused.
  const count = m && !paused ? tools.filter(t => watched(m, t)).length : 0;
  const warn = !m
    ? ''
    : !m.granted
      ? 'Monitoring is not allowed - nothing is being captured'
      : !m.engine
        ? 'Reading session files is off - nothing is being captured'
        : paused
          ? 'Monitoring is paused for this project - nothing is being captured here'
          : '';

  const toggle = async (id: string, on: boolean) => {
    try {
      // The group is replaced whole, so every switch goes with the one that moved.
      await saveSettings({
        sources: Object.fromEntries(tools.map(t => [t.id, t.id === id ? on : t.on])),
      });
    } catch (e) {
      toast.error(String(e));
    }
  };

  const stop = async () => {
    try {
      await revokePermission(permissionKey('ide'));
      toast('Monitoring off');
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger
          render={
            <button
              type="button"
              className={topBarCellClass}
              title={warn || `${count} of ${tools.length} tools monitored`}
            />
          }
        >
          <ToolbarSegment compact label="Monitoring" className="pointer-events-none">
            {/* One slot for either mark, so the bar does not shift when the state does. */}
            <span className="flex size-4 shrink-0 items-center justify-center">
              {warn ? (
                <TriangleAlertIcon className="size-4 text-amber-500" />
              ) : (
                <Dot on={count > 0} />
              )}
            </span>
            <span className="min-w-0 truncate">Monitoring ({count})</span>
            <ChevronDownIcon className="size-4 shrink-0 opacity-50" />
          </ToolbarSegment>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start" className="w-72">
          <DropdownMenuGroup>
            <DropdownMenuLabel>Capture</DropdownMenuLabel>
            {/* The master switch: without this grant nothing is read, whatever
                the switches below say. */}
            <DropdownMenuItem
              // Revoking leaves the menu up to show the result; asking for the
              // grant opens a dialog, so the menu gets out of its way.
              closeOnClick={!granted}
              disabled={granted && captureLocked}
              title={granted && captureLocked ? LOCKED_BY_TEAM : undefined}
              onClick={() => (granted ? void stop() : allow())}
            >
              <Dot on={granted} warn={!granted} />
              <span className="min-w-0 flex-1 truncate">Monitor my AI tools</span>
              <Inert>
                <SwitchToggle id="monitoring" checked={granted} onCheckedChange={() => {}} small />
              </Inert>
            </DropdownMenuItem>
            {!granted ? (
              <p className="px-2 py-1.5 text-xs leading-relaxed text-muted-foreground">
                Prompts you type in your IDEs and CLI tools are not being captured. Allow monitoring
                to start.
              </p>
            ) : m && !m.engine ? (
              <DropdownMenuItem onClick={onOpenSettings}>
                <TriangleAlertIcon className="text-amber-500" />
                <span className="min-w-0 flex-1 whitespace-normal text-xs leading-relaxed">
                  Reading session files is off, so nothing is captured. Open Settings to turn it on.
                </span>
              </DropdownMenuItem>
            ) : paused ? (
              <DropdownMenuItem onClick={onOpenProject}>
                <TriangleAlertIcon className="text-amber-500" />
                <span className="min-w-0 flex-1 whitespace-normal text-xs leading-relaxed">
                  Monitoring is paused for this project. Open its settings to resume.
                </span>
              </DropdownMenuItem>
            ) : null}
          </DropdownMenuGroup>
          <DropdownMenuSeparator />
          <DropdownMenuGroup>
            <DropdownMenuLabel>IDEs and CLI tools</DropdownMenuLabel>
            {tools.map(t => (
              <DropdownMenuItem
                key={t.id}
                disabled={!granted || (t.on && captureLocked)}
                title={t.on && captureLocked ? LOCKED_BY_TEAM : undefined}
                closeOnClick={false}
                onClick={() => void toggle(t.id, !t.on)}
              >
                <SourceLogo source={t.id} />
                <span className="min-w-0 flex-1 truncate">{sourceMeta(t.id).label}</span>
                {!t.found && (
                  <span className="shrink-0 text-xs text-muted-foreground">Not installed</span>
                )}
                <Inert>
                  <SwitchToggle
                    id={`capture-${t.id}`}
                    checked={t.on}
                    onCheckedChange={() => {}}
                    disabled={!granted}
                    small
                  />
                </Inert>
              </DropdownMenuItem>
            ))}
          </DropdownMenuGroup>
        </DropdownMenuContent>
      </DropdownMenu>
      {allowDialog}
    </>
  );
}

/** One tool's state in a few words, as the sidebar says it. */
function toolState(m: Monitoring, t: MonitoredTool, now: number): string {
  if (t.prompts > 0 && t.lastAt != null) return `${fmtInt(t.prompts)} · ${fmtAgo(t.lastAt, now)}`;
  if (!t.on) return 'Off';
  if (!t.found) return 'Not installed';
  return reading(m) ? 'No prompts yet' : 'Not monitored';
}

/** Every provider together: the total captured here, and the way back to it. */
function AllRow({
  total,
  lastAt,
  now,
  on,
  pressed,
  onPick,
}: {
  total: number;
  lastAt: number;
  now: number;
  on: boolean;
  pressed: boolean;
  onPick: () => void;
}) {
  const state =
    total > 0 && lastAt > 0 ? `${fmtInt(total)} · ${fmtAgo(lastAt, now)}` : 'No prompts yet';
  return (
    <button
      type="button"
      aria-pressed={pressed}
      disabled={total === 0}
      title={total > 0 ? `All: ${state}. Show prompts from every tool` : `All: ${state}`}
      className={cn(
        sidebarItemClass,
        'disabled:hover:bg-transparent',
        pressed && 'bg-sidebar-accent hover:bg-sidebar-accent'
      )}
      onClick={onPick}
    >
      <LayersIcon className={cn('size-4 shrink-0', on ? 'opacity-70' : 'opacity-40')} />
      <span className={cn('min-w-0 flex-1 truncate', !on && 'text-muted-foreground')}>All</span>
      <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{state}</span>
      <Dot on={on} />
    </button>
  );
}

/**
 * In the sidebar: every tool, whether it is monitored, and what it has captured
 * for this project. All shows every provider's prompts; a tool filters Captures
 * to that one.
 */
export function MonitoringList({
  monitoring: m,
  paused,
  collapsed,
  active,
  onPick,
  onOpenSettings,
  onOpenProject,
}: {
  monitoring: Monitoring | null;
  /** Monitoring is paused for this one project. */
  paused: boolean;
  /** The sidebar is down to icons. */
  collapsed: boolean;
  /** The Captures filter while that pane is open: `all` or one tool. */
  active: SourceFilter | null;
  onPick: (id: SourceFilter) => void;
  /** Opens Settings on its Capture section. */
  onOpenSettings: () => void;
  /** Opens this project's settings, where it is paused and resumed. */
  onOpenProject: () => void;
}) {
  const [allow, allowDialog] = useAllowMonitoring();
  if (!m) return null;
  const now = Date.now();
  /** Why nothing is being captured here, and the way out of it. */
  const blocked = !m.granted
    ? { why: 'Monitoring is off. Nothing is being captured.', fix: 'Turn on', run: allow }
    : !m.engine
      ? { why: 'Reading session files is off in Settings.', fix: 'Open', run: onOpenSettings }
      : paused
        ? { why: 'Monitoring is paused for this project.', fix: 'Resume', run: onOpenProject }
        : null;

  return (
    <div className="mt-4 flex shrink-0 flex-col gap-1">
      {!collapsed && (
        <p
          className="px-2 text-xs font-medium text-muted-foreground"
          title="The IDEs and CLI tools OpenPrompt captures prompts from, and what each has sent in this project"
        >
          Monitoring
        </p>
      )}
      {blocked && !collapsed && (
        <div className="mx-2 flex items-start gap-2 rounded-md border border-amber-500/40 bg-amber-500/5 px-2 py-1.5 text-xs leading-relaxed">
          <p className="min-w-0 flex-1 text-amber-700 dark:text-amber-400">{blocked.why}</p>
          <button
            type="button"
            className="shrink-0 font-medium underline underline-offset-2 hover:text-foreground"
            onClick={blocked.run}
          >
            {blocked.fix}
          </button>
        </div>
      )}
      <AllRow
        total={m.tools.reduce((n, t) => n + t.prompts, 0)}
        lastAt={m.tools.reduce((latest, t) => Math.max(latest, t.lastAt ?? 0), 0)}
        now={now}
        on={!blocked && m.tools.some(t => watched(m, t))}
        pressed={active === 'all'}
        onPick={() => onPick('all')}
      />
      {m.tools.map(t => {
        const label = sourceMeta(t.id).label;
        const on = !blocked && watched(m, t);
        const state = toolState(m, t, now);
        const id = t.id as SourceFilter;
        return (
          <button
            key={t.id}
            type="button"
            aria-pressed={active === id}
            // Nothing captured here: there is nothing to filter to.
            disabled={t.prompts === 0}
            title={
              t.prompts > 0 ? `${label}: ${state}. Show only these prompts` : `${label}: ${state}`
            }
            className={cn(
              sidebarItemClass,
              'disabled:hover:bg-transparent',
              active === id && 'bg-sidebar-accent hover:bg-sidebar-accent'
            )}
            onClick={() => onPick(id)}
          >
            <SourceLogo source={t.id} className={cn(!on && 'opacity-40 grayscale')} />
            <span className={cn('min-w-0 flex-1 truncate', !on && 'text-muted-foreground')}>
              {label}
            </span>
            <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{state}</span>
            <Dot on={on} />
          </button>
        );
      })}
      {allowDialog}
    </div>
  );
}
