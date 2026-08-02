import { useEffect, useMemo, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { AppSidebar, type View } from '@/components/app-sidebar';
import { AuthPage } from '@/components/auth-page';
import { AgentSetup } from '@/components/agent-setup';
import { SiteHeader } from '@/components/site-header';
import { ModeToggle } from '@/components/mode-toggle';
import { useTheme } from 'next-themes';
import { CheckIcon, MonitorIcon, MoonIcon, SunIcon } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty';
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { SidebarInset, SidebarProvider } from '@/components/ui/sidebar';
import { McpSetupGuide } from '@/components/mcp-setup-guide';
import { Onboarding } from '@/components/onboarding';
import { ContextView } from '@/components/context-view';
import { ProjectWorkspace, type WorkspaceTab } from '@/components/project-workspace';
import { googleSignOut, restoreSession, type AuthSession } from '@/lib/auth';
import { listen } from '@tauri-apps/api/event';
import {
  createProject,
  setProjectActive,
  getPrompts,
  getStore,
  scanProject,
  getModels,
  downloadModel,
  openUrl,
  saveSettings,
  type ModelDownloadEvent,
  type ModelStatus,
  type PagedPrompt,
  type Settings,
  type Store,
} from './store';
import { useGithubConnect } from '@/lib/use-github';
import './App.css';

type SourceFilter = 'all' | 'claude' | 'cursor' | 'antigravity';
type DateSort = 'newest' | 'oldest';

function App() {
  const [session, setSession] = useState<AuthSession | null>(null);
  const [onboarding, setOnboarding] = useState(false);
  const [authReady, setAuthReady] = useState(false);
  const [store, setStore] = useState<Store>({ projects: [] });
  const [view, setView] = useState<View>('prompts');
  const [workspaceTab, setWorkspaceTab] = useState<WorkspaceTab>('prompts');
  const [selected, setSelected] = useState('');
  const [query, setQuery] = useState('');
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('all');
  const [favOnly, setFavOnly] = useState(false);
  const [dateSort, setDateSort] = useState<DateSort>('newest');
  const [platform, setPlatform] = useState('');
  const [scanning, setScanning] = useState(false);
  const [trusted, setTrusted] = useState(true);
  const [wasUntrusted, setWasUntrusted] = useState(false);
  // pages fetched via "Load older" (get_store only carries the newest 1000
  // per project); reset when the project selection changes
  const [older, setOlder] = useState<PagedPrompt[]>([]);
  const [hasOlder, setHasOlder] = useState(true);
  const [loadingOlder, setLoadingOlder] = useState(false);

  useEffect(() => {
    restoreSession()
      .then(setSession)
      .finally(() => setAuthReady(true));
  }, []);

  useEffect(() => {
    setOlder([]);
    setHasOlder(true);
  }, [selected]);
  useEffect(() => {
    if (!session) return;
    const apply = (s: Store) => setStore({ ...s, projects: s.projects ?? [] });
    const refresh = () =>
      getStore()
        .then(apply)
        .catch(() => {});
    refresh();
    // ponytail: 2s poll picks up captured prompts + tray changes; file watching if it ever matters
    const t = setInterval(refresh, 2000);
    return () => clearInterval(t);
  }, [session]);

  const projects = store.projects ?? [];
  const projectIds = projects.map(p => p.id).join('\0');

  // Always have a concrete project selected (no "All projects" view).
  useEffect(() => {
    if (projects.length === 0) {
      setSelected(s => (s ? '' : s));
      setView(v => (v === 'context' ? 'prompts' : v));
      return;
    }
    if (projects.some(p => p.id === selected)) return;
    setSelected(projects[0]!.id);
    // projectIds tracks membership without depending on the array identity from polling
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectIds, selected]);

  // the AX engine needs the macOS Accessibility permission - poll while relevant
  const axEngineOn = store.settings?.engines?.ax !== false;
  useEffect(() => {
    invoke<string>('platform')
      .then(setPlatform)
      .catch(() => {});
  }, []);
  useEffect(() => {
    if (platform !== 'macos' || !axEngineOn) return;
    const check = () =>
      invoke<boolean>('ax_trusted')
        .then(v => {
          setTrusted(v);
          if (!v) setWasUntrusted(true);
        })
        .catch(() => {});
    check();
    const t = setInterval(check, 2000);
    return () => clearInterval(t);
  }, [platform, axEngineOn]);

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    const names = new Map(projects.map(p => [p.id, p.name]));
    const base = projects
      .filter(p => p.id === selected)
      .flatMap(p => (p.prompts ?? []).map(pr => ({ ...pr, project: p.name })));
    const seen = new Set(base.map(pr => pr.id));
    const extra = older
      .filter(pr => !seen.has(pr.id) && names.has(pr.projectId))
      .map(pr => ({ ...pr, project: names.get(pr.projectId)! }));
    return [...base, ...extra]
      .filter(pr => {
        if (favOnly && !pr.favorite) return false;
        if (sourceFilter !== 'all' && pr.source.trim().toLowerCase() !== sourceFilter) {
          return false;
        }
        return !q || pr.text.toLowerCase().includes(q);
      })
      .sort((a, b) => (dateSort === 'newest' ? b.at - a.at : a.at - b.at));
  }, [projects, older, selected, query, sourceFilter, favOnly, dateSort]);

  const toggleFavorite = (id: string, favorite: boolean) => {
    invoke<Store>('set_favorite', { id, favorite })
      .then(s => {
        setStore(s);
        setOlder(o => o.map(pr => (pr.id === id ? { ...pr, favorite } : pr)));
      })
      .catch(e => toast.error(String(e)));
  };

  const loadOlder = () => {
    // cursor = oldest already-loaded prompt for the current selection
    const all = [
      ...projects.filter(p => p.id === selected).flatMap(p => p.prompts ?? []),
      ...older,
    ];
    if (all.length === 0 || loadingOlder || !selected) return;
    let at = Infinity;
    let id = Infinity;
    for (const pr of all) {
      const n = Number(pr.id);
      if (pr.at < at || (pr.at === at && n < id)) {
        at = pr.at;
        id = n;
      }
    }
    setLoadingOlder(true);
    getPrompts(selected, at, id)
      .then(page => {
        setOlder(o => [...o, ...page]);
        if (page.length < 200) setHasOlder(false);
      })
      .catch(() => {})
      .finally(() => setLoadingOlder(false));
  };

  const rescan = () => {
    if (scanning) return;
    setScanning(true);
    scanProject(selected)
      .then(s => {
        setStore(s);
        toast('Checked for file changes');
      })
      .catch(e => toast.error(String(e)))
      .finally(() => setScanning(false));
  };

  const selectedProject = projects.find(p => p.id === selected);

  const title =
    view === 'settings'
      ? 'Settings'
      : view === 'profile'
        ? 'Profile'
        : view === 'context'
          ? `Settings · ${selectedProject?.name ?? ''}`
          : (selectedProject?.name ?? 'Prompts');

  if (!authReady) {
    return <div className="h-full w-full bg-background" />;
  }

  if (!session) {
    return (
      <AuthPage
        onSignedIn={async s => {
          setSession(s);
          // fresh sign-in on a machine that never ran onboarding → run it;
          // restored sessions skip this entirely
          try {
            if (!(await getStore()).onboarded) setOnboarding(true);
          } catch {
            /* store unreadable — go straight to the app */
          }
        }}
      />
    );
  }

  if (onboarding) {
    return (
      <Onboarding
        onDone={s => {
          setStore(s);
          setOnboarding(false);
        }}
      />
    );
  }

  return (
    <SidebarProvider
      className="h-full min-h-0 overflow-hidden"
      style={
        {
          '--sidebar-width': 'calc(var(--spacing) * 72)',
          '--header-height': 'calc(var(--spacing) * 12)',
          minWidth: 0,
        } as CSSProperties
      }
    >
      <AppSidebar
        variant="inset"
        view={view}
        onView={v => {
          setView(v);
          if (v === 'prompts') setWorkspaceTab('prompts');
        }}
        projects={projects}
        selected={selected}
        user={{
          name: session.name,
          email: session.email,
          picture: session.picture,
        }}
        onSignOut={async () => {
          await googleSignOut(session);
          setSession(null);
        }}
        onSelectProject={id => {
          setSelected(id);
          setWorkspaceTab('prompts');
        }}
        onCreate={async (name, folders) => {
          try {
            const s = await createProject(name, folders);
            setStore({ ...s, projects: s.projects ?? [] });
            const created = (s.projects ?? []).find(p => p.name === name.trim());
            if (created) {
              setSelected(created.id);
              setView('prompts');
              setWorkspaceTab('prompts');
              toast('Project created — monitoring its folders');
            }
          } catch (e) {
            toast.error(String(e));
          }
        }}
        onToggleActive={async (id, active) => {
          try {
            const s = await setProjectActive(id, active);
            setStore({ ...s, projects: s.projects ?? [] });
            toast(active ? 'Monitoring resumed' : 'Monitoring paused');
          } catch (e) {
            toast.error(String(e));
          }
        }}
        onDelete={async id => {
          try {
            const s = await invoke<Store>('delete_project', { id });
            const next = s.projects ?? [];
            setStore({ ...s, projects: next });
            if (selected === id || !next.some(p => p.id === selected)) {
              setSelected(next[0]?.id ?? '');
              setView('prompts');
              setWorkspaceTab('prompts');
            }
          } catch (e) {
            toast.error(String(e));
          }
        }}
        onRename={async (id, name) => {
          try {
            setStore(await invoke<Store>('rename_project', { id, name }));
            toast('Project renamed');
          } catch (e) {
            toast.error(String(e));
          }
        }}
        onOpenContext={id => {
          setSelected(id);
          setView('context');
        }}
      />
      <SidebarInset className="min-h-0 overflow-hidden overscroll-none">
        {platform === 'macos' && axEngineOn && !trusted ? (
          <div className="z-50 flex shrink-0 items-center gap-3 border-b border-destructive/30 bg-destructive/15 px-4 py-2 text-sm">
            <p className="flex-1 text-destructive">
              Accessibility permission is needed for the tray Enhance action (not for saving
              prompts).
              {import.meta.env.DEV && ' Dev mode: grant it to Cursor/your terminal.'}
            </p>
            <Button
              variant="destructive"
              size="sm"
              onClick={() =>
                invoke('open_accessibility_settings').catch(e => toast.error(String(e)))
              }
            >
              Grant permission
            </Button>
          </div>
        ) : platform === 'macos' && axEngineOn && wasUntrusted ? (
          <div className="z-50 flex shrink-0 items-center gap-3 border-b bg-muted px-4 py-2 text-sm">
            <p className="flex-1">
              Permission granted - restart {import.meta.env.DEV ? 'tauri dev' : 'the app'} so
              Enhance can run.
            </p>
            {!import.meta.env.DEV && (
              <Button size="sm" onClick={() => invoke('restart_app').catch(() => {})}>
                Restart app
              </Button>
            )}
          </div>
        ) : null}
        {(view === 'settings' || view === 'profile' || view === 'context') && (
          <SiteHeader title={title} actions={<ModeToggle />} />
        )}
        {view === 'settings' ? (
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
            {/* set_settings returns the store without prompts (get_store attaches
                them), so only the settings are taken from its result. */}
            <SettingsView
              settings={store.settings}
              onSaved={next => setStore(prev => ({ ...prev, settings: next.settings }))}
            />
          </div>
        ) : view === 'profile' ? (
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
            <ProfileView session={session} />
          </div>
        ) : view === 'context' ? (
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
            {selectedProject ? (
              <ContextView project={selectedProject} onStore={setStore} />
            ) : (
              <Empty className="border-0 py-16">
                <EmptyHeader>
                  <EmptyTitle>No project selected</EmptyTitle>
                  <EmptyDescription>
                    Create a project in the sidebar to manage its settings.
                  </EmptyDescription>
                </EmptyHeader>
              </Empty>
            )}
          </div>
        ) : selectedProject ? (
          <ProjectWorkspace
            project={selectedProject}
            prompts={shown}
            tab={workspaceTab}
            onTab={setWorkspaceTab}
            query={query}
            onQuery={setQuery}
            sourceFilter={sourceFilter}
            onSourceFilter={setSourceFilter}
            dateSort={dateSort}
            onDateSort={setDateSort}
            favOnly={favOnly}
            onFavOnly={setFavOnly}
            onToggleFavorite={toggleFavorite}
            hasOlder={hasOlder}
            loadingOlder={loadingOlder}
            onLoadOlder={loadOlder}
            scanning={scanning}
            onRescan={rescan}
            onPromptReverted={() => getStore().then(setStore)}
          />
        ) : (
          <>
            <SiteHeader title="Projects" actions={<ModeToggle />} />
            <Empty className="border-0 py-16">
              <EmptyHeader>
                <EmptyTitle>No project yet</EmptyTitle>
                <EmptyDescription>
                  Create a project in the sidebar and link at least one folder.
                </EmptyDescription>
              </EmptyHeader>
            </Empty>
          </>
        )}
      </SidebarInset>
    </SidebarProvider>
  );
}

const CAPTURE_SOURCES = [
  ['claude', 'Claude Desktop'],
  ['cursor', 'Cursor'],
  ['antigravity', 'Antigravity'],
] as const;

function ProfileView({ session }: { session: AuthSession }) {
  const initials = (() => {
    const label = session.name || session.email || '?';
    const parts = label.trim().split(/\s+/).filter(Boolean);
    if (parts.length >= 2) return (parts[0]![0]! + parts[1]![0]!).toUpperCase();
    return label.slice(0, 2).toUpperCase();
  })();

  const rows: { label: string; value: string }[] = [
    { label: 'Full name', value: session.name || '—' },
    { label: 'Given name', value: session.givenName || '—' },
    { label: 'Family name', value: session.familyName || '—' },
    { label: 'Email', value: session.email || '—' },
    {
      label: 'Email verified',
      value: session.emailVerified === true ? 'Yes' : session.emailVerified === false ? 'No' : '—',
    },
    { label: 'Google account ID', value: session.sub || '—' },
    { label: 'Locale', value: session.locale || '—' },
    { label: 'Hosted domain', value: session.hd || '—' },
    {
      label: 'Session expires',
      value: session.expiresAt ? new Date(session.expiresAt * 1000).toLocaleString() : '—',
    },
  ];

  return (
    <div className="mx-auto flex w-full max-w-5xl flex-col gap-6 px-4 py-4 md:gap-8 md:py-6 lg:px-6">
      <Card>
        <CardHeader className="border-b">
          <CardTitle>Profile</CardTitle>
          <CardDescription>Account details from your Google sign-in.</CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col items-start gap-4 pt-(--card-spacing) sm:flex-row sm:items-center sm:gap-5">
          <div className="flex size-16 shrink-0 items-center justify-center overflow-hidden rounded-full bg-muted text-lg font-medium sm:size-20 sm:text-xl">
            {session.picture ? (
              <img
                src={session.picture}
                alt={session.name || session.email || 'Profile'}
                className="size-full object-cover"
                referrerPolicy="no-referrer"
              />
            ) : (
              initials
            )}
          </div>
          <div className="min-w-0 flex-1 space-y-1">
            <p className="truncate text-lg font-medium tracking-tight sm:text-xl">
              {session.name || '—'}
            </p>
            <p className="truncate text-sm text-muted-foreground">{session.email || '—'}</p>
            {session.hd ? (
              <p className="truncate text-xs text-muted-foreground">Workspace · {session.hd}</p>
            ) : null}
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle>Google account</CardTitle>
          <CardDescription>Fields returned by Google OpenID / userinfo.</CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <div className="grid gap-4 sm:grid-cols-2 sm:gap-x-10 sm:gap-y-5 lg:grid-cols-3">
            {rows.map(row => (
              <div key={row.label} className="min-w-0 space-y-1">
                <span className="text-xs text-muted-foreground sm:text-sm">{row.label}</span>
                <p className="break-all text-sm font-medium">{row.value}</p>
              </div>
            ))}
          </div>
        </CardContent>
      </Card>
    </div>
  );
}

/** Index model: status and one-click download. Lives under
 * ~/.openprompt/models; embedding runs on-device. */
function ModelsCard() {
  const [models, setModels] = useState<ModelStatus[]>([]);
  // per-model download state; a missing key means idle
  const [progress, setProgress] = useState<Record<string, ModelDownloadEvent>>({});
  const refresh = () =>
    getModels()
      .then(setModels)
      .catch(() => {});
  useEffect(() => {
    refresh();
    const un = listen<ModelDownloadEvent>('model-download', e => {
      setProgress(p => ({ ...p, [e.payload.which]: e.payload }));
      if (e.payload.phase === 'done') {
        toast('Model downloaded');
        refresh();
      }
      if (e.payload.phase === 'error') toast.error(e.payload.error ?? 'Download failed');
    });
    return () => {
      un.then(f => f());
    };
  }, []);
  const start = async (which: string) => {
    setProgress(p => ({ ...p, [which]: { which: which as 'index', phase: 'downloading' } }));
    try {
      await downloadModel(which);
    } catch (e) {
      toast.error(String(e));
    }
  };
  const model = models[0];
  const headerProgress = model ? progress[model.which] : undefined;
  const headerBusy = headerProgress?.phase === 'downloading';
  const headerIncomplete = model && !model.downloaded && (model.incomplete || model.sizeMb > 0);

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle>OpenPrompt index model</CardTitle>
        <CardDescription>
          Downloaded once; after that, semantic indexing runs on your machine with no API calls.
        </CardDescription>
        {model ? (
          <CardAction>
            {model.downloaded ? (
              <Badge variant="secondary">Downloaded · {model.sizeMb} MB</Badge>
            ) : headerIncomplete ? (
              <Badge variant="outline">
                Incomplete · {model.sizeMb} / {model.downloadMb} MB
              </Badge>
            ) : headerBusy ? (
              <Badge variant="outline">Downloading…</Badge>
            ) : (
              <Badge variant="outline">Not downloaded · {model.downloadMb} MB</Badge>
            )}
          </CardAction>
        ) : null}
      </CardHeader>
      <CardContent className="space-y-5 pt-(--card-spacing)">
        {models.map(m => {
          const p = progress[m.which];
          const busy = p?.phase === 'downloading';
          const pct = busy && p.total ? Math.round(((p.done ?? 0) / p.total) * 100) : null;
          const incomplete = !m.downloaded && (m.incomplete || m.sizeMb > 0);
          return (
            <div key={m.which} className="flex items-start justify-between gap-4">
              <div className="space-y-1">
                <p className="text-sm text-muted-foreground">
                  {incomplete && !busy
                    ? 'The last download didn’t finish. Retry to clear the partial files and download again.'
                    : m.detail}
                </p>
                {busy && (
                  <div className="mt-2 space-y-1">
                    <div className="h-1.5 w-56 overflow-hidden rounded-full bg-muted">
                      <div
                        className={`h-full rounded-full bg-primary transition-all ${pct === null ? 'w-1/3 animate-pulse' : ''}`}
                        style={pct === null ? undefined : { width: `${pct}%` }}
                      />
                    </div>
                    <p className="text-xs text-muted-foreground">
                      {p.file ? `${p.file} — ` : ''}
                      {pct !== null ? `${pct}%` : 'downloading…'}
                    </p>
                  </div>
                )}
              </div>
              {!m.downloaded && (
                <Button size="sm" disabled={busy} onClick={() => start(m.which)}>
                  {busy ? 'Downloading…' : incomplete ? 'Retry' : 'Download'}
                </Button>
              )}
            </div>
          );
        })}
      </CardContent>
    </Card>
  );
}

function SettingsView({ settings, onSaved }: { settings?: Settings; onSaved: (s: Store) => void }) {
  const s: Settings = settings ?? { autostart: false, background: true };
  const { theme, setTheme } = useTheme();
  const [mounted, setMounted] = useState(false);
  // Stored settings can predate either key (onboarding writes only `sources`),
  // so the displayed value falls back to the same defaults the backend uses.
  const autostartOn = s.autostart === true;
  const backgroundOn = s.background !== false;
  const [mcpCmd, setMcpCmd] = useState('aipub-agent');
  const [platform, setPlatform] = useState('');
  const [ghToken, setGhToken] = useState('');
  const [showToken, setShowToken] = useState(false);
  const {
    status: gh,
    device,
    busy: ghBusy,
    startOauth,
    cancelOauth,
    connectToken,
    disconnect: disconnectGithub,
  } = useGithubConnect();
  useEffect(() => {
    setMounted(true);
    invoke<string>('mcp_command')
      .then(setMcpCmd)
      .catch(() => {});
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
      // the write may have landed before a later step failed — show what's on disk
      getStore()
        .then(onSaved)
        .catch(() => {});
    }
  };

  const connectGithubToken = async () => {
    if (await connectToken(ghToken)) {
      setGhToken('');
      setShowToken(false);
    }
  };

  return (
    <div className="mx-auto flex w-full max-w-5xl flex-col gap-6 px-4 py-4 md:gap-8 md:py-6 lg:px-6">
      <Card>
        <CardHeader className="border-b">
          <CardTitle>Appearance</CardTitle>
          <CardDescription>
            Customize the theme and visual experience of OpenPrompt.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
            <button
              type="button"
              onClick={() => setTheme('light')}
              className={`group relative flex flex-col justify-between rounded-xl border-2 p-4 text-left transition-all hover:border-primary focus:outline-none ${
                mounted && theme === 'light'
                  ? 'border-primary bg-accent/50'
                  : 'border-border bg-card'
              }`}
            >
              <div className="flex w-full items-center justify-between">
                <div className="flex items-center gap-2 text-sm font-medium">
                  <SunIcon className="size-4 text-amber-500" />
                  Light
                </div>
                {mounted && theme === 'light' && (
                  <CheckIcon className="size-4 text-primary" />
                )}
              </div>
              <p className="mt-3 text-xs text-muted-foreground">
                Clean bright interface with soft light tones.
              </p>
            </button>

            <button
              type="button"
              onClick={() => setTheme('dark')}
              className={`group relative flex flex-col justify-between rounded-xl border-2 p-4 text-left transition-all hover:border-primary focus:outline-none ${
                mounted && theme === 'dark'
                  ? 'border-primary bg-accent/50'
                  : 'border-border bg-card'
              }`}
            >
              <div className="flex w-full items-center justify-between">
                <div className="flex items-center gap-2 text-sm font-medium">
                  <MoonIcon className="size-4 text-sky-400" />
                  Dark
                </div>
                {mounted && theme === 'dark' && (
                  <CheckIcon className="size-4 text-primary" />
                )}
              </div>
              <p className="mt-3 text-xs text-muted-foreground">
                Sleek dark theme optimized for low light environments.
              </p>
            </button>

            <button
              type="button"
              onClick={() => setTheme('system')}
              className={`group relative flex flex-col justify-between rounded-xl border-2 p-4 text-left transition-all hover:border-primary focus:outline-none ${
                mounted && theme === 'system'
                  ? 'border-primary bg-accent/50'
                  : 'border-border bg-card'
              }`}
            >
              <div className="flex w-full items-center justify-between">
                <div className="flex items-center gap-2 text-sm font-medium">
                  <MonitorIcon className="size-4 text-emerald-500" />
                  System
                </div>
                {mounted && theme === 'system' && (
                  <CheckIcon className="size-4 text-primary" />
                )}
              </div>
              <p className="mt-3 text-xs text-muted-foreground">
                Automatically match your operating system theme setting.
              </p>
            </button>
          </div>
        </CardContent>
      </Card>
      <Card>
        <CardHeader className="border-b">
          <CardTitle>Coding agent</CardTitle>
          <CardDescription>
            Writes your commit messages from the diff, using a CLI you already have signed in.
            Connect one — nothing is uploaded, the CLI runs on this machine.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <AgentSetup />
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle>GitHub</CardTitle>
          <CardDescription>
            Sign in so fetch and push can authenticate. GitHub stopped accepting passwords for git,
            so without this a push fails with a permission error.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          {gh?.connected ? (
            <div className="flex flex-wrap items-center gap-3">
              {gh.avatar ? (
                <img src={gh.avatar} alt="" className="size-9 rounded-full border border-border" />
              ) : null}
              <div className="min-w-0 flex-1">
                <p className="truncate text-sm font-medium">{gh.name || gh.login}</p>
                <p className="truncate text-sm text-muted-foreground">
                  {gh.login ? `@${gh.login}` : 'Connected'}
                  {gh.method === 'token' ? ' · personal access token' : ' · browser sign-in'}
                </p>
              </div>
              <Button
                variant="outline"
                size="sm"
                disabled={ghBusy}
                onClick={() => void disconnectGithub()}
              >
                Disconnect
              </Button>
            </div>
          ) : device ? (
            <div className="flex flex-col gap-3">
              <div className="space-y-1">
                <Label>Enter this code in your browser</Label>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="rounded-lg border bg-muted px-3 py-2 font-mono text-lg tracking-[0.3em]">
                    {device.userCode}
                  </code>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() =>
                      navigator.clipboard
                        .writeText(device.userCode)
                        .then(() => toast('Code copied'))
                        .catch(() => {})
                    }
                  >
                    Copy code
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => void openUrl(device.verificationUri).catch(() => {})}
                  >
                    Reopen browser
                  </Button>
                </div>
              </div>
              <p className="text-sm text-muted-foreground">
                Waiting for you to approve OpenPrompt at {device.verificationUri} — this page
                updates itself once you do.
              </p>
              <div>
                <Button variant="ghost" size="sm" onClick={cancelOauth}>
                  Cancel
                </Button>
              </div>
            </div>
          ) : (
            <div className="flex flex-col gap-3">
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" disabled={ghBusy} onClick={() => void startOauth()}>
                  {ghBusy ? 'Opening browser…' : 'Connect with GitHub'}
                </Button>
                <Button variant="ghost" size="sm" onClick={() => setShowToken(v => !v)}>
                  {showToken ? 'Hide token option' : 'Use a token instead'}
                </Button>
              </div>
              <p className="text-sm text-muted-foreground">
                Opens github.com in your browser to approve OpenPrompt. Nothing to copy in — the
                token is stored only on this machine.
              </p>
              {showToken && (
                <div className="space-y-1.5 border-t pt-3">
                  <Label htmlFor="gh-token">Personal access token</Label>
                  <div className="flex flex-wrap items-center gap-2">
                    <Input
                      id="gh-token"
                      type="password"
                      autoComplete="off"
                      spellCheck={false}
                      placeholder="ghp_… or github_pat_…"
                      className="max-w-md flex-1"
                      value={ghToken}
                      onChange={e => setGhToken(e.target.value)}
                      onKeyDown={e => {
                        if (e.key === 'Enter') void connectGithubToken();
                      }}
                    />
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={ghBusy || !ghToken.trim()}
                      onClick={() => void connectGithubToken()}
                    >
                      Save token
                    </Button>
                  </div>
                  <p className="text-xs text-muted-foreground">
                    Needs the <code className="text-xs">repo</code> scope — create one at{' '}
                    <a
                      href="https://github.com/settings/tokens"
                      target="_blank"
                      rel="noreferrer"
                      className="font-medium text-foreground underline-offset-4 hover:underline"
                    >
                      github.com/settings/tokens
                    </a>
                    .
                  </p>
                </div>
              )}
            </div>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle>App behavior</CardTitle>
          <CardDescription>How OpenPrompt runs on your computer.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-5 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="autostart"
              checked={autostartOn}
              onCheckedChange={v => save({ autostart: v === true })}
            />
            <div className="space-y-1">
              <Label htmlFor="autostart">Run on boot</Label>
              <p className="text-sm text-muted-foreground">
                Start OpenPrompt automatically when you log in.
              </p>
            </div>
          </div>
          <div className="flex items-start gap-3">
            <Checkbox
              id="background"
              checked={backgroundOn}
              onCheckedChange={v => save({ background: v === true })}
            />
            <div className="space-y-1">
              <Label htmlFor="background">Keep running in background</Label>
              <p className="text-sm text-muted-foreground">
                Closing this window keeps prompt capture and the <strong>OpenPrompt</strong>{' '}
                menu-bar item running. Quit the app from the menu-bar item. When off, closing the
                window quits the app.
              </p>
            </div>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle>Capture engines</CardTitle>
          <CardDescription>
            Transcript capture is the primary path (parallel-safe). MCP is optional. Accessibility
            is only for the tray Enhance action.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-5 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="engine-disk"
              checked={s.engines?.disk !== false}
              onCheckedChange={v => save({ engines: { ...s.engines, disk: v === true } })}
            />
            <div className="space-y-1">
              <Label htmlFor="engine-disk">IDE transcripts</Label>
              <p className="text-sm text-muted-foreground">
                Watches each IDE&apos;s on-disk chat logs (Cursor, Claude, Antigravity) on macOS,
                Windows, and Linux. Works for parallel chats and needs no Accessibility permission.
              </p>
            </div>
          </div>
          <div className="flex items-start gap-3">
            <Checkbox
              id="engine-mcp"
              checked={s.engines?.mcp === true}
              onCheckedChange={v => save({ engines: { ...s.engines, mcp: v === true } })}
            />
            <div className="space-y-1">
              <Label htmlFor="engine-mcp">MCP server</Label>
              <p className="text-sm text-muted-foreground">
                Optional backup: IDEs can also forward prompts through a local MCP server. Off by
                default — turn on to see setup steps.
              </p>
            </div>
          </div>
          <div className="flex items-start gap-3">
            <Checkbox
              id="engine-ax"
              checked={s.engines?.ax !== false}
              onCheckedChange={v => save({ engines: { ...s.engines, ax: v === true } })}
            />
            <div className="space-y-1">
              <Label htmlFor="engine-ax">Enhance (accessibility)</Label>
              <p className="text-sm text-muted-foreground">
                Tray Enhance prompt via macOS Accessibility, Windows UI Automation, or Linux AT-SPI.
                Not used for saving prompts.
                {platform === 'macos' && ' Needs Accessibility permission on this Mac.'}
                {platform === 'linux' && ' Needs python3-gi and gir1.2-atspi-2.0 on Linux.'}
              </p>
            </div>
          </div>
        </CardContent>
      </Card>

      <ModelsCard />

      {s.engines?.mcp === true && (
        <Card>
          <CardHeader className="border-b">
            <CardTitle>Connect an IDE (MCP)</CardTitle>
            <CardDescription>
              Add OpenPrompt as an MCP server in your IDE. Same setup on macOS, Windows, and Linux.
            </CardDescription>
          </CardHeader>
          <CardContent className="pt-(--card-spacing)">
            <McpSetupGuide mcpCmd={mcpCmd} />
          </CardContent>
        </Card>
      )}

      <Card>
        <CardHeader className="border-b">
          <CardTitle>Capture sources</CardTitle>
          <CardDescription>
            All apps are on by default. Turn one off to stop saving its prompts to the active
            project.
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
              <Label htmlFor={`src-${key}`}>{label}</Label>
            </div>
          ))}
        </CardContent>
      </Card>
    </div>
  );
}

export default App;
