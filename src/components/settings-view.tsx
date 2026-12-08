import { useEffect, useState } from 'react';
import { useTheme } from 'next-themes';
import {
  AppWindowIcon,
  CableIcon,
  MonitorIcon,
  MoonIcon,
  PanelRightIcon,
  RefreshCwIcon,
  ScanTextIcon,
  ShieldIcon,
  SunIcon,
  type LucideIcon,
  UsersIcon,
} from 'lucide-react';
import { toast } from 'sonner';

import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { getVersion } from '@tauri-apps/api/app';

import { GithubCard } from '@/components/github-card';
import { UninstallCard } from '@/components/danger-zone';
import { PithubCard } from '@/components/pithub-card';
import { TeamCard } from '@/components/team-card';
import { IdeIndexCard } from '@/components/ide-index-card';
import { ResetUsageCard } from '@/components/reset-usage-card';
import { NotchSettingsCard } from '@/components/notch-settings-card';
import { PermissionsCard } from '@/components/permissions-card';
import { Button } from '@/components/ui/button';
import { SwitchToggle } from '@/components/ui/switch';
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
  SettingsRow,
  SettingsSection,
  SourceLogo,
  settingsChoiceRowClass,
  settingsPageClass,
  sourceMeta,
} from '@/components/workspace/shared';
import type { PermissionKind } from '@/lib/legal';
import { setToolLabels } from '@/lib/tool-labels';
import { cn } from '@/lib/utils';
import {
  detectIdes,
  getPlatform,
  getStore,
  rescanIdes,
  saveSettings,
  type IdeIndexStatus,
  type Project,
  type Settings,
  type Store,
} from '@/store';

export type SettingsNavId =
  'capture' | 'notch' | 'appearance' | 'app' | 'hub' | 'team' | 'permissions';

const SETTINGS_NAV: { id: SettingsNavId; label: string; about: string; icon: LucideIcon }[] = [
  {
    id: 'capture',
    label: 'Capture',
    about: 'What OpenPrompt reads, and from which tools.',
    icon: ScanTextIcon,
  },
  {
    id: 'notch',
    label: 'Notch',
    about: 'The usage pill on the edge of your screen.',
    icon: PanelRightIcon,
  },
  {
    id: 'hub',
    label: 'Connections',
    about: 'The accounts OpenPrompt signs in to.',
    icon: CableIcon,
  },
  {
    id: 'team',
    label: 'Team',
    about: 'Share a project with the people you work with.',
    icon: UsersIcon,
  },
  { id: 'appearance', label: 'Appearance', about: 'How OpenPrompt looks.', icon: SunIcon },
  { id: 'permissions', label: 'Permissions', about: 'What OpenPrompt may read.', icon: ShieldIcon },
  {
    id: 'app',
    label: 'App',
    about: 'Startup, updates, usage resets, and removing OpenPrompt.',
    icon: AppWindowIcon,
  },
];

/** One array for every render: the card reads the store again when its `kinds` change. */
const ACCESS_KINDS: PermissionKind[] = ['ide', 'project'];

/** The Settings page: capture, the notch, appearance, app behaviour, Pithub and GitHub, permissions. */
export function SettingsView({
  settings,
  projects = [],
  onSaved,
  onStartTour,
  initialSection = 'capture',
}: {
  settings?: Settings;
  /** This device's projects, for resetting one's usage (Settings → App). */
  projects?: Project[];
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
  const current = SETTINGS_NAV.find(n => n.id === section) ?? SETTINGS_NAV[0];
  // A deep link while Settings is already open still moves to its section.
  useEffect(() => setSection(initialSection), [initialSection]);
  // Stored settings can predate either key (onboarding writes only `sources`),
  // so the displayed value falls back to the same defaults the backend uses.
  const autostartOn = s.autostart === true;
  const backgroundOn = s.background !== false;
  const [platform, setPlatform] = useState('');
  /** Which tools are on this machine; a tool is assumed present until this says otherwise. */
  const [found, setFound] = useState<Record<string, boolean>>({});
  /** The IDE index card's status as the last Rescan left it. */
  const [rescannedIndex, setRescannedIndex] = useState<IdeIndexStatus | null>(null);
  const [scanning, setScanning] = useState(false);
  useEffect(() => {
    setMounted(true);
    getPlatform()
      .then(setPlatform)
      .catch(() => {});
    // Again on focus: a tool installed while Settings was open shows up on return.
    const load = () => {
      detectIdes()
        .then(setFound)
        .catch(() => {});
    };
    load();
    window.addEventListener('focus', load);
    return () => window.removeEventListener('focus', load);
  }, []);
  /** Look for every tool from scratch, for one the automatic check missed. */
  const rescan = async () => {
    setScanning(true);
    try {
      const { tools, index, labels } = await rescanIdes();
      // Before the toast, so it names a tool as installed: Grok Build, not Cursor.
      setToolLabels(labels);
      const added = CAPTURE_SOURCES.filter(k => tools[k] && found[k] === false);
      setFound(tools);
      setRescannedIndex(index);
      toast(
        added.length
          ? `Found ${added.map(k => sourceMeta(k).label).join(', ')}`
          : 'No new tools found',
        added.length || CAPTURE_SOURCES.every(k => tools[k])
          ? undefined
          : { description: 'Open the tool once, then rescan.' }
      );
    } catch (e) {
      toast.error(String(e));
    } finally {
      setScanning(false);
    }
  };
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
            <p className="px-2 pt-2 pb-3 text-base font-semibold tracking-tight">Settings</p>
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
          <header className="px-1">
            <h1 className="text-xl font-semibold tracking-tight">{current.label}</h1>
            <p className="mt-1 text-sm text-muted-foreground">{current.about}</p>
          </header>
          {section === 'notch' && <NotchSettingsCard platform={platform} />}

          {section === 'appearance' && (
            <>
              <SettingsSection title="Theme" description="Light, dark, or match the system.">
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
              <SettingsSection title="Behavior" flush>
                <SettingsRow label="Run on boot" description="Launch at login." htmlFor="autostart">
                  <SwitchToggle
                    id="autostart"
                    checked={autostartOn}
                    onCheckedChange={v => save({ autostart: v })}
                  />
                </SettingsRow>
                <SettingsRow
                  label="Keep running in background"
                  description="Stay in the menu bar when this window closes."
                  htmlFor="background"
                >
                  <SwitchToggle
                    id="background"
                    checked={backgroundOn}
                    onCheckedChange={v => save({ background: v })}
                  />
                </SettingsRow>
              </SettingsSection>
              <UpdatesCard />
              <ResetUsageCard projects={projects} />
              <UninstallCard />
            </>
          )}

          {/* Both accounts the app signs in to: Pithub for pit, GitHub for git. */}
          {section === 'hub' && (
            <>
              <PithubCard />
              <GithubCard />
            </>
          )}

          {section === 'team' && <TeamCard />}

          {section === 'permissions' && <PermissionsCard kinds={ACCESS_KINDS} title="Access" />}

          {section === 'capture' && (
            <>
              <SettingsSection
                title="Capture engines"
                description="How OpenPrompt reads what you type."
                flush
              >
                <SettingsRow
                  label="Session files"
                  description="Where captured prompts come from."
                  htmlFor="engine-disk"
                >
                  <SwitchToggle
                    id="engine-disk"
                    checked={s.engines?.disk !== false}
                    onCheckedChange={v => save({ engines: { ...s.engines, disk: v } })}
                  />
                </SettingsRow>
                <SettingsRow
                  label="Enhance (accessibility)"
                  description={
                    <>
                      Tray Enhance only.
                      {platform === 'macos' && ' Needs Accessibility on this Mac.'}
                      {platform === 'linux' && ' Needs python3-gi and AT-SPI.'}
                    </>
                  }
                  htmlFor="engine-ax"
                >
                  <SwitchToggle
                    id="engine-ax"
                    checked={s.engines?.ax !== false}
                    onCheckedChange={v => save({ engines: { ...s.engines, ax: v } })}
                  />
                </SettingsRow>
              </SettingsSection>
              <SettingsSection
                title="Monitored tools"
                description="The tools to capture prompts from."
                flush
                action={
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={scanning}
                    onClick={() => void rescan()}
                    title="Look again for tools installed since OpenPrompt started"
                  >
                    <RefreshCwIcon className={cn(scanning && 'animate-spin')} />
                    {scanning ? 'Scanning…' : 'Rescan'}
                  </Button>
                }
              >
                {CAPTURE_SOURCES.map(key => {
                  const meta = sourceMeta(key);
                  return (
                    <SettingsRow
                      key={key}
                      htmlFor={`src-${key}`}
                      label={
                        <>
                          <SourceLogo source={key} />
                          {meta.label}
                          {found[key] === false && (
                            <span className="text-xs text-muted-foreground">Not installed</span>
                          )}
                        </>
                      }
                      description={meta.covers}
                    >
                      <SwitchToggle
                        id={`src-${key}`}
                        checked={s.sources?.[key] !== false}
                        onCheckedChange={v => save({ sources: { ...s.sources, [key]: v } })}
                      />
                    </SettingsRow>
                  );
                })}
              </SettingsSection>
              <IdeIndexCard rescanned={rescannedIndex} />
            </>
          )}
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
      action={
        <Button variant="outline" size="sm" disabled={busy} onClick={() => void run()}>
          {busy ? 'Checking…' : 'Check for updates'}
        </Button>
      }
    />
  );
}
