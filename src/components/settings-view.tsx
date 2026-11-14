import { useEffect, useState } from 'react';
import { useTheme } from 'next-themes';
import {
  AppWindowIcon,
  CreditCardIcon,
  GitBranchIcon,
  MonitorIcon,
  MoonIcon,
  PanelRightIcon,
  ScaleIcon,
  ScanTextIcon,
  ShieldIcon,
  SunIcon,
  type LucideIcon,
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';

import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { getVersion } from '@tauri-apps/api/app';

import { GithubCard } from '@/components/github-card';
import { IdeIndexCard } from '@/components/ide-index-card';
import { LegalView } from '@/components/legal-view';
import { NotchSettingsCard } from '@/components/notch-settings-card';
import { PermissionsCard } from '@/components/permissions-card';
import { PlanCard } from '@/components/plan-card';
import { UsageSyncCard } from '@/components/usage-sync-card';
import { TeamRulesCard } from '@/components/team-rules-card';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
  Sidebar,
  SidebarContent,
  SidebarGroup,
  SidebarGroupContent,
  SidebarInset,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
} from '@/components/ui/sidebar';
import {
  CAPTURE_SOURCES,
  SettingsChoiceTile,
  SettingsSection,
  SourceLogo,
  settingsBodyTextClass,
  settingsChoiceRowClass,
  settingsFieldLabelClass,
  settingsPageClass,
  sourceMeta,
} from '@/components/workspace/shared';
import { cn } from '@/lib/utils';
import { getStore, saveSettings, type Settings, type Store } from '@/store';

export type SettingsNavId =
  'plan' | 'capture' | 'notch' | 'appearance' | 'app' | 'github' | 'permissions' | 'privacy';

const SETTINGS_NAV: { id: SettingsNavId; label: string; icon: LucideIcon }[] = [
  { id: 'plan', label: 'Plan', icon: CreditCardIcon },
  { id: 'capture', label: 'Capture', icon: ScanTextIcon },
  { id: 'notch', label: 'Notch', icon: PanelRightIcon },
  { id: 'appearance', label: 'Appearance', icon: SunIcon },
  { id: 'app', label: 'App', icon: AppWindowIcon },
  { id: 'github', label: 'GitHub', icon: GitBranchIcon },
  { id: 'permissions', label: 'Permissions', icon: ShieldIcon },
  { id: 'privacy', label: 'Privacy', icon: ScaleIcon },
];

/** The Settings page: plan, capture, the notch, appearance, app behaviour, GitHub. */
export function SettingsView({
  settings,
  onSaved,
  onStartTour,
  initialSection = 'plan',
}: {
  settings?: Settings;
  onSaved: (s: Store) => void;
  /** Run the welcome guide again, whatever became of it the first time. */
  onStartTour: () => void;
  /** Deep link target, e.g. the workspace's way to the capture switches. */
  initialSection?: SettingsNavId;
}) {
  const s: Settings = settings ?? { autostart: false, background: true };
  const { theme, setTheme } = useTheme();
  const [mounted, setMounted] = useState(false);
  const [section, setSection] = useState<SettingsNavId>(initialSection);
  // A deep link while Settings is already open still moves to its section.
  useEffect(() => setSection(initialSection), [initialSection]);
  // Stored settings can predate either key (onboarding writes only `sources`),
  // so the displayed value falls back to the same defaults the backend uses.
  const autostartOn = s.autostart === true;
  const backgroundOn = s.background !== false;
  // A team can keep capture on: a switch that is on cannot be turned off.
  const captureLocked = !useTeamRules().can('changeCapture');
  const [platform, setPlatform] = useState('');
  /** Which tools are on this machine; a tool is assumed present until this says otherwise. */
  const [found, setFound] = useState<Record<string, boolean>>({});
  useEffect(() => {
    setMounted(true);
    invoke<string>('platform')
      .then(setPlatform)
      .catch(() => {});
    invoke<Record<string, boolean>>('detect_ides')
      .then(setFound)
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
    <SidebarProvider
      className="h-full min-h-0 flex-1"
      style={{ '--sidebar-width': '14rem' } as React.CSSProperties}
    >
      <Sidebar collapsible="none" className="border-r" role="navigation" aria-label="Settings">
        <SidebarContent>
          <SidebarGroup>
            <SidebarGroupContent>
              <SidebarMenu>
                {SETTINGS_NAV.map(item => (
                  <SidebarMenuItem key={item.id}>
                    <SidebarMenuButton
                      isActive={section === item.id}
                      onClick={() => setSection(item.id)}
                    >
                      <item.icon />
                      <span>{item.label}</span>
                    </SidebarMenuButton>
                  </SidebarMenuItem>
                ))}
              </SidebarMenu>
            </SidebarGroupContent>
          </SidebarGroup>
        </SidebarContent>
      </Sidebar>
      <SidebarInset className="min-h-0 overflow-y-auto overscroll-none">
        <div className={settingsPageClass}>
          {section === 'plan' && (
            <>
              <PlanCard />
              <TeamRulesCard />
            </>
          )}

          {section === 'notch' && <NotchSettingsCard platform={platform} />}

          {section === 'appearance' && (
            <>
              <SettingsSection title="Appearance" description="Light, dark, or match the system.">
                <div className={cn(settingsChoiceRowClass, 'sm:grid-cols-3')}>
                  <SettingsChoiceTile
                    active={mounted && theme === 'light'}
                    icon={<SunIcon className="size-4 text-amber-500" />}
                    title="Light"
                    description="Bright."
                    onClick={() => setTheme('light')}
                  />
                  <SettingsChoiceTile
                    active={mounted && theme === 'dark'}
                    icon={<MoonIcon className="size-4 text-sky-400" />}
                    title="Dark"
                    description="Dim."
                    onClick={() => setTheme('dark')}
                  />
                  <SettingsChoiceTile
                    active={mounted && theme === 'system'}
                    icon={<MonitorIcon className="size-4 text-emerald-500" />}
                    title="System"
                    description="Follow the OS."
                    onClick={() => setTheme('system')}
                  />
                </div>
              </SettingsSection>
              <SettingsSection
                title="Tour"
                description="Walk through each tab of a project."
                action={
                  <Button variant="outline" size="sm" onClick={onStartTour}>
                    Start tour
                  </Button>
                }
              />
            </>
          )}

          {section === 'app' && (
            <>
              <SettingsSection title="App behavior" description="Startup and closing the window.">
                <div className="space-y-4">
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
                      <p className={settingsBodyTextClass}>
                        Stay in the menu bar when this window closes.
                      </p>
                    </div>
                  </div>
                </div>
              </SettingsSection>
              <UsageSyncCard />
              <UpdatesCard />
            </>
          )}

          {section === 'github' && <GithubCard />}

          {section === 'permissions' && (
            <PermissionsCard
              kinds={['ide', 'project']}
              description="Monitoring your AI tools, and each project's folders. Revoke asks again next time."
            />
          )}

          {section === 'capture' && (
            <>
              <SettingsSection
                title="Capture engines"
                description="How OpenPrompt reads what you type."
              >
                <div className="space-y-4">
                  <div className="flex items-start gap-3">
                    <Checkbox
                      id="engine-disk"
                      checked={s.engines?.disk !== false}
                      disabled={captureLocked && s.engines?.disk !== false}
                      title={captureLocked ? LOCKED_BY_TEAM : undefined}
                      onCheckedChange={v => save({ engines: { ...s.engines, disk: v === true } })}
                    />
                    <div className="space-y-1">
                      <Label htmlFor="engine-disk" className={settingsFieldLabelClass}>
                        Session files
                      </Label>
                      <p className={settingsBodyTextClass}>
                        Read the chat and session files your tools keep on this machine. Every
                        captured prompt comes from here.
                      </p>
                    </div>
                  </div>
                  <div className="flex items-start gap-3">
                    <Checkbox
                      id="engine-ax"
                      checked={s.engines?.ax !== false}
                      disabled={captureLocked && s.engines?.ax !== false}
                      title={captureLocked ? LOCKED_BY_TEAM : undefined}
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
                </div>
              </SettingsSection>
              <SettingsSection
                title="Monitored tools"
                description="The IDEs and CLI tools whose prompts are saved to your projects. A tool is captured wherever you use it, inside an editor or in your own terminal."
              >
                <div className="space-y-3">
                  {CAPTURE_SOURCES.map(key => {
                    const meta = sourceMeta(key);
                    const on = s.sources?.[key] !== false;
                    return (
                      <div key={key} className="flex items-start gap-3">
                        <Checkbox
                          id={`src-${key}`}
                          className="mt-0.5"
                          checked={on}
                          disabled={captureLocked && on}
                          title={captureLocked ? LOCKED_BY_TEAM : undefined}
                          onCheckedChange={v =>
                            save({ sources: { ...s.sources, [key]: v === true } })
                          }
                        />
                        <div className="min-w-0 space-y-1">
                          <Label htmlFor={`src-${key}`} className={settingsFieldLabelClass}>
                            <SourceLogo source={key} />
                            {meta.label}
                            {found[key] === false && (
                              <span className="text-xs text-muted-foreground">Not installed</span>
                            )}
                          </Label>
                          <p className={settingsBodyTextClass}>{meta.covers}</p>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </SettingsSection>
              <IdeIndexCard />
            </>
          )}

          {section === 'privacy' && <LegalView />}
        </div>
      </SidebarInset>
    </SidebarProvider>
  );
}

/** Manual update check — a silent check on launch is painful to diagnose. */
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
    <SettingsSection
      title="Updates"
      description={version ? `Version ${version}.` : 'Check for a newer version.'}
    >
      <Button
        variant="outline"
        size="sm"
        className="w-48 shrink-0"
        disabled={busy}
        onClick={() => void run()}
      >
        {busy ? 'Checking...' : 'Check for updates'}
      </Button>
    </SettingsSection>
  );
}
