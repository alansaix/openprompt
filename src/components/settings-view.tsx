import { useEffect, useState, type ReactNode } from 'react';
import { useTheme } from 'next-themes';
import { CheckIcon, MonitorIcon, MoonIcon, SunIcon } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';

import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { getVersion } from '@tauri-apps/api/app';

import { AgentSetup } from '@/components/agent-setup';
import { GithubCard } from '@/components/github-card';
import { LegalView } from '@/components/legal-view';
import { PermissionsCard } from '@/components/permissions-card';
import { PlanCard } from '@/components/plan-card';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import { cn } from '@/lib/utils';
import {
  settingsBodyTextClass,
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsFieldLabelClass,
  settingsPageClass,
} from '@/components/workspace/shared';
import { getStore, saveSettings, type Settings, type Store } from '@/store';

/** The Settings page: appearance, Enhance/Commit, GitHub, capture, app behaviour. */
const CAPTURE_SOURCES = [
  ['claude', 'Claude Desktop'],
  ['cursor', 'Cursor'],
  ['antigravity', 'Antigravity'],
  ['codex', 'Codex'],
] as const;

export function SettingsView({
  settings,
  onSaved,
}: {
  settings?: Settings;
  onSaved: (s: Store) => void;
}) {
  const s: Settings = settings ?? { autostart: false, background: true };
  const { theme, setTheme } = useTheme();
  const [mounted, setMounted] = useState(false);
  // Stored settings can predate either key (onboarding writes only `sources`),
  // so the displayed value falls back to the same defaults the backend uses.
  const autostartOn = s.autostart === true;
  const backgroundOn = s.background !== false;
  const [platform, setPlatform] = useState('');
  useEffect(() => {
    setMounted(true);
    invoke<string>('platform')
      .then(setPlatform)
      .catch(() => {});
  }, []);
  const save = async (patch: Partial<Settings>) => {
    try {
      onSaved(await saveSettings(patch));
      toast('Settings saved');
    } catch (e) {
      toast.error(String(e));
      // the write may have landed before a later step failed - show what's on disk
      getStore()
        .then(onSaved)
        .catch(() => {});
    }
  };

  return (
    <div className={settingsPageClass}>
      <PlanCard />

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Appearance</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Light, dark, or match the system.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
            <ThemeOption
              active={mounted && theme === 'light'}
              icon={<SunIcon className="size-4 text-amber-500" />}
              title="Light"
              description="Bright."
              onClick={() => setTheme('light')}
            />
            <ThemeOption
              active={mounted && theme === 'dark'}
              icon={<MoonIcon className="size-4 text-sky-400" />}
              title="Dark"
              description="Dim."
              onClick={() => setTheme('dark')}
            />
            <ThemeOption
              active={mounted && theme === 'system'}
              icon={<MonitorIcon className="size-4 text-emerald-500" />}
              title="System"
              description="Follow the OS."
              onClick={() => setTheme('system')}
            />
          </div>
        </CardContent>
      </Card>
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Enhance &amp; Commit</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Use a connected CLI, or the OpenPrompt API.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <AgentSetup showRoster={false} onFeature={patch => void save(patch)} />
        </CardContent>
      </Card>

      <UpdatesCard />

      <GithubCard />

      <PermissionsCard
        kinds={['ide', 'cli']}
        description="Connected CLIs and IDE file monitoring. Revoking takes effect immediately — OpenPrompt will ask again when it needs this."
      />

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>App behavior</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Startup and closing the window.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="autostart"
              checked={autostartOn}
              onCheckedChange={v => save({ autostart: v === true })}
            />
            <div className="space-y-1">
              <Label htmlFor="autostart" className={settingsFieldLabelClass}>
                Run on boot
              </Label>
              <p className={settingsBodyTextClass}>Launch at login.</p>
            </div>
          </div>
          <div className="flex items-start gap-3">
            <Checkbox
              id="background"
              checked={backgroundOn}
              onCheckedChange={v => save({ background: v === true })}
            />
            <div className="space-y-1">
              <Label htmlFor="background" className={settingsFieldLabelClass}>
                Keep running in background
              </Label>
              <p className={settingsBodyTextClass}>Stay in the menu bar when this window closes.</p>
            </div>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Capture engines</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            How prompts are saved from your IDEs.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="engine-disk"
              checked={s.engines?.disk !== false}
              onCheckedChange={v => save({ engines: { ...s.engines, disk: v === true } })}
            />
            <div className="space-y-1">
              <Label htmlFor="engine-disk" className={settingsFieldLabelClass}>
                IDE transcripts
              </Label>
              <p className={settingsBodyTextClass}>Watch on-disk chat logs.</p>
            </div>
          </div>
          <div className="flex items-start gap-3">
            <Checkbox
              id="engine-ax"
              checked={s.engines?.ax !== false}
              onCheckedChange={v => save({ engines: { ...s.engines, ax: v === true } })}
            />
            <div className="space-y-1">
              <Label htmlFor="engine-ax" className={settingsFieldLabelClass}>
                Enhance (accessibility)
              </Label>
              <p className={settingsBodyTextClass}>
                Tray Enhance only.
                {platform === 'macos' && ' Needs Accessibility on this Mac.'}
                {platform === 'linux' && ' Needs python3-gi and AT-SPI.'}
              </p>
            </div>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Capture sources</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Which apps save prompts to the active project.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-3 pt-(--card-spacing)">
          {CAPTURE_SOURCES.map(([key, label]) => (
            <div key={key} className="flex items-center gap-3">
              <Checkbox
                id={`src-${key}`}
                checked={s.sources?.[key] !== false}
                onCheckedChange={v => save({ sources: { ...s.sources, [key]: v === true } })}
              />
              <Label htmlFor={`src-${key}`} className={settingsFieldLabelClass}>
                {label}
              </Label>
            </div>
          ))}
        </CardContent>
      </Card>

      <LegalView />
    </div>
  );
}

/**
 * Manual update check. Deliberately a button rather than a check on launch:
 * an update that fails silently at startup is painful to diagnose.
 */
function UpdatesCard() {
  const [version, setVersion] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => {});
  }, []);
  const run = async () => {
    setBusy(true);
    try {
      const update = await check();
      if (!update) {
        toast('You are on the latest version');
        return;
      }
      toast(`Installing ${update.version}...`);
      await update.downloadAndInstall();
      await relaunch();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>Updates</CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          {version ? `Version ${version}.` : 'Check for a newer version.'}
        </CardDescription>
      </CardHeader>
      <CardContent className="pt-(--card-spacing)">
        <Button variant="outline" size="sm" disabled={busy} onClick={() => void run()}>
          {busy ? 'Checking...' : 'Check for updates'}
        </Button>
      </CardContent>
    </Card>
  );
}

function ThemeOption({
  active,
  icon,
  title,
  description,
  onClick,
}: {
  active: boolean;
  icon: ReactNode;
  title: string;
  description: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={cn(
        'flex flex-col justify-between rounded-xl p-3 text-left transition-all outline-none ring-1 ring-foreground/10 hover:bg-muted/50 focus-visible:ring-ring/50',
        active && 'bg-muted/40 ring-primary/40'
      )}
    >
      <div className="flex w-full items-center justify-between">
        <div className="flex items-center gap-2 text-sm font-normal">
          {icon}
          {title}
        </div>
        {active && <CheckIcon className="size-4 text-primary" aria-hidden />}
      </div>
      <p className="mt-2 text-sm leading-relaxed text-muted-foreground">{description}</p>
    </button>
  );
}
