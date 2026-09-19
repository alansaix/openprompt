import { useEffect, useState } from 'react';
import { useTheme } from 'next-themes';
import {
  AppWindowIcon,
  BotIcon,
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

import { AgentSetup } from '@/components/agent-setup';
import { GithubCard } from '@/components/github-card';
import { LegalView } from '@/components/legal-view';
import { NotchSettingsCard } from '@/components/notch-settings-card';
import { PermissionsCard } from '@/components/permissions-card';
import { PlanCard } from '@/components/plan-card';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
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
  SettingsChoiceTile,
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
  ['vscode', 'VS Code'],
] as const;

export type SettingsNavId =
  | 'plan'
  | 'agents'
  | 'notch'
  | 'appearance'
  | 'app'
  | 'github'
  | 'permissions'
  | 'capture'
  | 'privacy';

const SETTINGS_NAV: { id: SettingsNavId; label: string; icon: LucideIcon }[] = [
  { id: 'plan', label: 'Plan', icon: CreditCardIcon },
  { id: 'agents', label: 'Agents', icon: BotIcon },
  { id: 'notch', label: 'Notch', icon: PanelRightIcon },
  { id: 'appearance', label: 'Appearance', icon: SunIcon },
  { id: 'app', label: 'App', icon: AppWindowIcon },
  { id: 'github', label: 'GitHub', icon: GitBranchIcon },
  { id: 'permissions', label: 'Permissions', icon: ShieldIcon },
  { id: 'capture', label: 'Capture', icon: ScanTextIcon },
  { id: 'privacy', label: 'Privacy', icon: ScaleIcon },
];

export function SettingsView({
  settings,
  onSaved,
  initialSection = 'plan',
}: {
  settings?: Settings;
  onSaved: (s: Store) => void;
  /** Deep link target, e.g. the nav's "Connect an agent CLI". */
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
          {section === 'plan' && <PlanCard />}

          {section === 'agents' && (
            <>
              <Card>
                <CardHeader className="border-b">
                  <CardTitle className={settingsCardTitleClass}>Agent CLIs</CardTitle>
                  <CardDescription className={settingsCardDescriptionClass}>
                    Coding-agent CLIs on this machine. Connected ones run Enhance, commit messages,
                    and Agent Mode on your own account.
                  </CardDescription>
                </CardHeader>
                <CardContent className="pt-(--card-spacing)">
                  <AgentSetup />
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
            </>
          )}

          {section === 'notch' && <NotchSettingsCard platform={platform} />}

          {section === 'appearance' && (
            <Card>
              <CardHeader className="border-b">
                <CardTitle className={settingsCardTitleClass}>Appearance</CardTitle>
                <CardDescription className={settingsCardDescriptionClass}>
                  Light, dark, or match the system.
                </CardDescription>
              </CardHeader>
              <CardContent className="pt-(--card-spacing)">
                <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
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
              </CardContent>
            </Card>
          )}

          {section === 'app' && (
            <>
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
                      <p className={settingsBodyTextClass}>
                        Stay in the menu bar when this window closes.
                      </p>
                    </div>
                  </div>
                </CardContent>
              </Card>
              <UpdatesCard />
            </>
          )}

          {section === 'github' && <GithubCard />}

          {section === 'permissions' && (
            <PermissionsCard
              kinds={['ide', 'cli']}
              description="Connected CLIs and IDE file monitoring. Revoking takes effect immediately — OpenPrompt will ask again when it needs this."
            />
          )}

          {section === 'capture' && (
            <>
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
                  {platform === 'windows' && s.engines?.ax !== false && <VsCodeEnhanceRow />}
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
                        onCheckedChange={v =>
                          save({ sources: { ...s.sources, [key]: v === true } })
                        }
                      />
                      <Label htmlFor={`src-${key}`} className={settingsFieldLabelClass}>
                        {label}
                      </Label>
                    </div>
                  ))}
                </CardContent>
              </Card>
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

type VsCodeA11y = { available: boolean; on: boolean; blocked: boolean };

/**
 * Windows only: VS Code keeps its chat box out of the accessibility tree until
 * its screen reader optimized mode is on. A Mac gets that mode from OpenPrompt
 * turning accessibility on; Windows needs VS Code's own setting, so it is a
 * switch here rather than something written behind the user's back.
 */
function VsCodeEnhanceRow() {
  const [state, setState] = useState<VsCodeA11y | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let alive = true;
    const load = () =>
      invoke<VsCodeA11y>('vscode_a11y_status')
        .then(v => alive && setState(v))
        .catch(() => {});
    void load();
    // "blocked" appears once the watcher meets VS Code's hidden chat box.
    const t = window.setInterval(load, 3000);
    return () => {
      alive = false;
      window.clearInterval(t);
    };
  }, []);
  if (!state?.available) return null;
  const toggle = async (on: boolean) => {
    setBusy(true);
    try {
      const now = await invoke<boolean>('vscode_set_a11y', { on });
      setState({ ...state, on: now, blocked: now ? false : state.blocked });
      toast(now ? 'VS Code chat is readable by Enhance' : 'VS Code is back to its own setting');
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flex items-start gap-3 pl-7">
      <Checkbox
        id="engine-ax-vscode"
        checked={state.on}
        disabled={busy}
        onCheckedChange={v => void toggle(v === true)}
      />
      <div className="space-y-1">
        <Label htmlFor="engine-ax-vscode" className={settingsFieldLabelClass}>
          Let Enhance read VS Code's chat
        </Label>
        <p className={settingsBodyTextClass}>
          VS Code on Windows shows its chat box to other apps only in screen reader optimized mode (
          <code>editor.accessibilitySupport</code>). Enhance turns it on the first time it needs it,
          as a Mac does; untick to turn it off and keep it off.
        </p>
        {state.blocked && !state.on && (
          <p className={`${settingsBodyTextClass} text-amber-600 dark:text-amber-400`}>
            VS Code is hiding its chat box, so Enhance can't see your draft there.
          </p>
        )}
      </div>
    </div>
  );
}
