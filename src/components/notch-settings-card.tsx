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

import { cn } from '@/lib/utils';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
  SettingsChoiceTile,
  SettingsSection,
  settingsBodyTextClass,
  settingsChoiceRowClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import {
  NOTCH_EVENT,
  notchState,
  refreshNotch,
  setNotchConfig,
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

  React.useEffect(() => {
    let alive = true;
    notchState()
      .then(s => alive && setSnap(s))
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
      <SettingsSection
        title="Usage notch"
        description="A pill on the screen edge showing each AI tool's usage."
      >
        <p className={settingsBodyTextClass}>Loading...</p>
      </SettingsSection>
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

  // An empty list shows every tool, so the first untick starts from all of them.
  const shown = (id: string) => cfg.agents.length === 0 || cfg.agents.includes(id);
  const toggleTool = (id: string, on: boolean) => {
    const current = cfg.agents.length ? cfg.agents : snap.roster.map(a => a.id);
    const next = on ? [...new Set([...current, id])] : current.filter(a => a !== id);
    if (next.length === 0) {
      toast('Keep at least one tool on the notch.');
      return;
    }
    const all = snap.roster.every(a => next.includes(a.id));
    void save({ agents: all ? [] : next });
  };

  const snoozed = cfg.visible && cfg.snoozedUntil > Date.now();

  const edge = cfg.edge === 'left' ? 'left' : 'right';

  return (
    <>
      <SettingsSection
        title="Usage notch"
        description="A pill on the screen edge showing each AI tool's usage."
      >
        <div className="space-y-4">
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
              <p className={settingsBodyTextClass}>Hover, click, or drag a ring.</p>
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

          {!snap.monitoring && (
            <p className={settingsBodyTextClass}>
              Working state needs IDE monitoring in Permissions.
            </p>
          )}
        </div>
      </SettingsSection>

      <SettingsSection
        title="Display"
        description="Size, which edge, and the weekly ring. Drag still moves the pill up or down."
      >
        <div className="space-y-4">
          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>Size</p>
            <div className={cn(settingsChoiceRowClass, 'sm:grid-cols-3')}>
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
            <div className={cn(settingsChoiceRowClass, 'sm:grid-cols-2')}>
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
              <p className={settingsBodyTextClass}>On Wayland, Left and Right may not apply.</p>
            )}
          </div>

          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>Weekly limit ring</p>
            <div className={cn(settingsChoiceRowClass, 'sm:grid-cols-3')}>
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
        </div>
      </SettingsSection>

      <SettingsSection title="Tools on the notch" description="Which AI tools get a ring.">
        <div className="space-y-3">
          {snap.roster.length === 0 ? (
            <p className={settingsBodyTextClass}>
              A tool gets a ring once it is set up on this machine: Claude, Codex, Cursor,
              Antigravity or Copilot.
            </p>
          ) : (
            snap.roster.map(a => (
              <div key={a.id} className="flex items-center gap-3">
                <Checkbox
                  id={`notch-tool-${a.id}`}
                  checked={shown(a.id)}
                  disabled={busy}
                  onCheckedChange={v => toggleTool(a.id, v === true)}
                />
                <Label htmlFor={`notch-tool-${a.id}`} className={settingsFieldLabelClass}>
                  {a.label}
                </Label>
              </div>
            ))
          )}
        </div>
      </SettingsSection>

      <SettingsSection
        title="Position & usage"
        description="Put the pill back in the middle, or fetch the latest limits."
      >
        <div className="flex flex-wrap gap-2">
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
        </div>
      </SettingsSection>
    </>
  );
}
