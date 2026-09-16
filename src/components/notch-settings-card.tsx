// Settings › Notch: the usage notch pinned to the screen edge.

import * as React from 'react';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { ButtonGroup } from '@/components/ui/button-group';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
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
  type NotchSize,
  type NotchSnapshot,
  type NotchWeeklyRing,
} from '@/store';

const SIZES: { id: NotchSize; label: string }[] = [
  { id: 'small', label: 'Small' },
  { id: 'medium', label: 'Medium' },
  { id: 'large', label: 'Large' },
];

const WEEKLY: { id: NotchWeeklyRing; label: string }[] = [
  { id: 'off', label: 'Off' },
  { id: 'inside', label: 'Inside' },
  { id: 'outside', label: 'Outside' },
];

function Choice<T extends string>({
  options,
  value,
  onChange,
  disabled,
}: {
  options: { id: T; label: string }[];
  value: T;
  onChange: (v: T) => void;
  disabled?: boolean;
}) {
  return (
    <ButtonGroup>
      {options.map(o => (
        <Button
          key={o.id}
          size="sm"
          variant={o.id === value ? 'secondary' : 'outline'}
          aria-pressed={o.id === value}
          disabled={disabled}
          onClick={() => onChange(o.id)}
        >
          {o.label}
        </Button>
      ))}
    </ButtonGroup>
  );
}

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

  if (!snap) return null;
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

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>Usage notch</CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          A small pill on the right edge of your screen: how much of each agent&apos;s limit is
          used, and whether it is working, done, or waiting on you.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-5 pt-(--card-spacing)">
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
              Hover a ring for its limits and sessions, click it for the provider&apos;s usage page,
              drag it up or down, right-click for more.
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
              Claude Code reports its own state, so waiting for your approval shows exactly when it
              happens. Adds OpenPrompt&apos;s hooks to ~/.claude/settings.json next to yours, after
              a backup; new Claude sessions pick them up.
            </p>
          </div>
        </div>

        <div className="space-y-2">
          <p className={settingsFieldLabelClass}>Size</p>
          <Choice
            options={SIZES}
            value={cfg.size}
            disabled={busy}
            onChange={size => void save({ size })}
          />
        </div>

        <div className="space-y-2">
          <p className={settingsFieldLabelClass}>Weekly limit ring</p>
          <Choice
            options={WEEKLY}
            value={cfg.weeklyRing}
            disabled={busy}
            onChange={weeklyRing => void save({ weeklyRing })}
          />
          <p className={settingsBodyTextClass}>
            A thin second ring for the weekly window, where the agent has one.
          </p>
        </div>

        <div className="space-y-2">
          <p className={settingsFieldLabelClass}>Agents on the notch</p>
          {snap.roster.length === 0 ? (
            <p className={settingsBodyTextClass}>
              Connect an agent CLI in Settings › Agents to give it a ring.
            </p>
          ) : (
            <div className="space-y-2">
              {snap.roster.map(a => (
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
              ))}
            </div>
          )}
        </div>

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

        {!snap.monitoring && (
          <p className={settingsBodyTextClass}>
            Working and waiting states come from your IDEs&apos; chat logs, which needs IDE
            monitoring in Settings › Permissions. Usage rings work without it.
          </p>
        )}
        {platform === 'linux' && (
          <p className={settingsBodyTextClass}>
            On Wayland the compositor decides where the notch sits, and a desktop without a
            compositor draws its transparent area black.
          </p>
        )}
      </CardContent>
    </Card>
  );
}
