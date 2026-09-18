// Settings › Notch: the usage notch pinned to the screen edge.

import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import {
  CircleDotIcon,
  CircleIcon,
  CircleOffIcon,
  Maximize2Icon,
  Minimize2Icon,
  PanelLeftIcon,
  PanelRightIcon,
} from 'lucide-react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
  SettingsChoiceTile,
  settingsBodyTextClass,
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import {
  NOTCH_EVENT,
  notchHooksInstalled,
  notchState,
  refreshNotch,
  setNotchConfig,
  setNotchHooks,
  type NotchConfig,
  type NotchEdge,
  type NotchSize,
  type NotchSnapshot,
  type NotchWeeklyRing,
} from '@/store';

const SIZES: {
  id: NotchSize;
  title: string;
  description: string;
  icon: React.ReactNode;
}[] = [
  {
    id: 'small',
    title: 'Small',
    description: 'More compact rings.',
    icon: <Minimize2Icon className="size-4 text-primary" />,
  },
  {
    id: 'medium',
    title: 'Medium',
    description: 'Default size.',
    icon: <CircleIcon className="size-4 text-primary" />,
  },
  {
    id: 'large',
    title: 'Large',
    description: 'Easier to read.',
    icon: <Maximize2Icon className="size-4 text-primary" />,
  },
];

const EDGES: {
  id: NotchEdge;
  title: string;
  description: string;
  icon: React.ReactNode;
}[] = [
  {
    id: 'left',
    title: 'Left',
    description: 'Pin to the left of the screen.',
    icon: <PanelLeftIcon className="size-4 text-primary" />,
  },
  {
    id: 'right',
    title: 'Right',
    description: 'Pin to the right of the screen.',
    icon: <PanelRightIcon className="size-4 text-primary" />,
  },
];

const WEEKLY: {
  id: NotchWeeklyRing;
  title: string;
  description: string;
  icon: React.ReactNode;
}[] = [
  {
    id: 'off',
    title: 'Off',
    description: 'Only the main limit.',
    icon: <CircleOffIcon className="size-4 text-primary" />,
  },
  {
    id: 'inside',
    title: 'Inside',
    description: 'A thin inner ring.',
    icon: <CircleDotIcon className="size-4 text-primary" />,
  },
  {
    id: 'outside',
    title: 'Outside',
    description: 'A thin outer ring.',
    icon: <CircleIcon className="size-4 text-primary" />,
  },
];

export function NotchSettingsCard({ platform }: { platform: string }) {
  const [snap, setSnap] = React.useState<NotchSnapshot | null>(null);
  const [busy, setBusy] = React.useState(false);
  /** null until read from ~/.claude/settings.json. */
  const [hooks, setHooks] = React.useState<boolean | null>(null);

  React.useEffect(() => {
    let alive = true;
    notchState()
      .then(s => alive && setSnap(s))
      .catch(() => {});
    notchHooksInstalled()
      .then(on => alive && setHooks(on))
      .catch(() => {});
    // Changes made from the notch itself (hide, drag) show up here too.
    const un = listen<NotchSnapshot>(NOTCH_EVENT, e => setSnap(e.payload));
    return () => {
      alive = false;
      void un.then(f => f());
    };
  }, []);

  if (!snap) {
    return (
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Usage notch</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            A small pill on the left or right edge of your screen: how much of each agent&apos;s
            limit is used, and whether it is working, done, or waiting on you.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <p className={settingsBodyTextClass}>Loading...</p>
        </CardContent>
      </Card>
    );
  }

  const cfg = snap.config;

  const save = async (patch: Partial<NotchConfig>) => {
    setBusy(true);
    try {
      const config = await setNotchConfig({ ...cfg, ...patch });
      setSnap(prev => (prev ? { ...prev, config } : prev));
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  // An empty list shows every agent, so the first untick starts from all of them.
  const shown = (id: string) => cfg.agents.length === 0 || cfg.agents.includes(id);
  const toggleAgent = (id: string, on: boolean) => {
    const current = cfg.agents.length ? cfg.agents : snap.roster.map(a => a.id);
    const next = on ? [...new Set([...current, id])] : current.filter(a => a !== id);
    if (next.length === 0) {
      toast('Keep at least one agent on the notch.');
      return;
    }
    const all = snap.roster.every(a => next.includes(a.id));
    void save({ agents: all ? [] : next });
  };

  const snoozed = cfg.visible && cfg.snoozedUntil > Date.now();

  const toggleHooks = async (on: boolean) => {
    setBusy(true);
    try {
      setHooks(await setNotchHooks(on));
      toast(on ? 'Claude Code hooks installed' : 'Claude Code hooks removed');
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const edge = cfg.edge === 'left' ? 'left' : 'right';

  return (
    <>
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Usage notch</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            A small pill on the left or right edge of your screen: how much of each agent&apos;s
            limit is used, and whether it is working, done, or waiting on you.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="notch-visible"
              checked={cfg.visible}
              disabled={busy}
              onCheckedChange={v => void save({ visible: v === true })}
            />
            <div className="space-y-1">
              <Label htmlFor="notch-visible" className={settingsFieldLabelClass}>
                Show the notch
              </Label>
              <p className={settingsBodyTextClass}>
                Hover a ring for its limits and sessions, click it for the provider&apos;s usage
                page, drag it up or down, right-click for more.
              </p>
              {snoozed && (
                <p className={settingsBodyTextClass}>
                  Hidden until{' '}
                  {new Date(cfg.snoozedUntil).toLocaleTimeString(undefined, {
                    hour: 'numeric',
                    minute: '2-digit',
                  })}
                  .{' '}
                  <button
                    type="button"
                    className="text-foreground underline underline-offset-2"
                    onClick={() => void save({ snoozedUntil: 0 })}
                  >
                    Show now
                  </button>
                </p>
              )}
            </div>
          </div>

          <div className="flex items-start gap-3">
            <Checkbox
              id="notch-hooks"
              checked={hooks === true}
              disabled={busy || hooks === null}
              onCheckedChange={v => void toggleHooks(v === true)}
            />
            <div className="space-y-1">
              <Label htmlFor="notch-hooks" className={settingsFieldLabelClass}>
                Claude Code hooks
              </Label>
              <p className={settingsBodyTextClass}>
                Claude Code reports its own state, so waiting for your approval shows exactly when
                it happens. Adds OpenPrompt&apos;s hooks to ~/.claude/settings.json next to yours,
                after a backup; new Claude sessions pick them up.
              </p>
            </div>
          </div>

          {!snap.monitoring && (
            <p className={settingsBodyTextClass}>
              Working and waiting states come from your IDEs&apos; chat logs, which needs IDE
              monitoring in Settings › Permissions. Usage rings work without it.
            </p>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Display</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Size, which edge, and the weekly ring. Drag still moves the pill up or down.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>Size</p>
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
              {SIZES.map(o => (
                <SettingsChoiceTile
                  key={o.id}
                  active={cfg.size === o.id}
                  icon={o.icon}
                  title={o.title}
                  description={o.description}
                  disabled={busy}
                  onClick={() => void save({ size: o.id })}
                />
              ))}
            </div>
          </div>

          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>Screen edge</p>
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              {EDGES.map(o => (
                <SettingsChoiceTile
                  key={o.id}
                  active={edge === o.id}
                  icon={o.icon}
                  title={o.title}
                  description={o.description}
                  disabled={busy}
                  onClick={() => void save({ edge: o.id })}
                />
              ))}
            </div>
            {platform === 'linux' && (
              <p className={settingsBodyTextClass}>
                On Wayland the compositor decides where the notch sits, so Left and Right may not
                apply, and a desktop without a compositor draws its transparent area black.
              </p>
            )}
          </div>

          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>Weekly limit ring</p>
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
              {WEEKLY.map(o => (
                <SettingsChoiceTile
                  key={o.id}
                  active={cfg.weeklyRing === o.id}
                  icon={o.icon}
                  title={o.title}
                  description={o.description}
                  disabled={busy}
                  onClick={() => void save({ weeklyRing: o.id })}
                />
              ))}
            </div>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Agents on the notch</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Which agents get a ring.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-3 pt-(--card-spacing)">
          {snap.roster.length === 0 ? (
            <p className={settingsBodyTextClass}>
              Connect an agent CLI in Settings › Agents to give it a ring.
            </p>
          ) : (
            snap.roster.map(a => (
              <div key={a.id} className="flex items-center gap-3">
                <Checkbox
                  id={`notch-agent-${a.id}`}
                  checked={shown(a.id)}
                  disabled={busy}
                  onCheckedChange={v => toggleAgent(a.id, v === true)}
                />
                <Label htmlFor={`notch-agent-${a.id}`} className={settingsFieldLabelClass}>
                  {a.label}
                </Label>
              </div>
            ))
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Position &amp; usage</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Put the pill back in the middle, or fetch the latest limits.
          </CardDescription>
        </CardHeader>
        <CardContent className="flex flex-wrap gap-2 pt-(--card-spacing)">
          <Button
            variant="outline"
            size="sm"
            disabled={busy || !cfg.visible}
            onClick={() => void save({ y: 0.5 })}
          >
            Reset position
          </Button>
          <Button
            variant="outline"
            size="sm"
            disabled={busy || !cfg.visible}
            onClick={() => void refreshNotch().catch(e => toast.error(String(e)))}
          >
            Refresh usage now
          </Button>
        </CardContent>
      </Card>
    </>
  );
}
