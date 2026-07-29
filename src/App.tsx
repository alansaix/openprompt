import { useEffect, useMemo, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import {
  FileDiffIcon,
  FolderPlusIcon,
  LayoutGridIcon,
  ListIcon,
  RefreshCwIcon,
  StarIcon,
} from 'lucide-react';
import { toast } from 'sonner';
import { AppSidebar, type View } from '@/components/app-sidebar';
import { AuthPage } from '@/components/auth-page';
import { SiteHeader } from '@/components/site-header';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from '@/components/ui/empty';
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { SidebarInset, SidebarProvider } from '@/components/ui/sidebar';
import { McpSetupGuide } from '@/components/mcp-setup-guide';
import { Onboarding } from '@/components/onboarding';
import { DiffSheet } from '@/components/diff-sheet';
import { ContextView } from '@/components/context-view';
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
  type ModelDownloadEvent,
  type ModelStatus,
  type PagedPrompt,
  type Prompt,
  type Settings,
  type Store,
} from './store';
import './App.css';

type SourceFilter = 'all' | 'claude' | 'cursor' | 'antigravity';
type DateSort = 'newest' | 'oldest';
type LayoutMode = 'grid' | 'list';

const SOURCE_META: Record<string, { label: string; logo: string; invertDark?: boolean }> = {
  claude: { label: 'Claude', logo: '/sources/claude.svg' },
  cursor: { label: 'Cursor', logo: '/sources/cursor.svg', invertDark: true },
  antigravity: { label: 'Antigravity', logo: '/sources/antigravity.svg' },
};

function sourceMeta(source: string) {
  const key = source.trim().toLowerCase();
  return (
    SOURCE_META[key] ?? {
      label: source || 'Unknown',
      logo: '',
    }
  );
}

const selectClass =
  'h-8 rounded-lg border border-input bg-transparent px-2 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

function App() {
  const [session, setSession] = useState<AuthSession | null>(null);
  const [onboarding, setOnboarding] = useState(false);
  const [authReady, setAuthReady] = useState(false);
  const [store, setStore] = useState<Store>({ projects: [] });
  const [view, setView] = useState<View>('prompts');
  const [selected, setSelected] = useState('');
  const [query, setQuery] = useState('');
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('all');
  const [favOnly, setFavOnly] = useState(false);
  const [dateSort, setDateSort] = useState<DateSort>('newest');
  const [layout, setLayout] = useState<LayoutMode>(() => {
    const saved = localStorage.getItem('aipub-prompt-layout');
    return saved === 'list' ? 'list' : 'grid';
  });
  const [platform, setPlatform] = useState('');
  // prompt whose file changes are open in the diff panel
  const [diffPrompt, setDiffPrompt] = useState<Prompt | null>(null);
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
      setDiffPrompt(p => (p ? null : p));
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

  const changesBadge = (pr: Prompt & { project: string }) =>
    pr.changes ? (
      <Badge
        variant={pr.revertedChanges === pr.changes ? 'outline' : 'secondary'}
        className="cursor-pointer"
        title="View file changes"
        onClick={e => {
          e.stopPropagation();
          setDiffPrompt(pr);
        }}
      >
        <FileDiffIcon />
        {pr.changes} file{pr.changes > 1 ? 's' : ''}
        {pr.revertedChanges === pr.changes ? ' · reverted' : ''}
      </Badge>
    ) : null;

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
        onView={setView}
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
        onSelectProject={setSelected}
        onCreate={async (name, folders) => {
          try {
            const s = await createProject(name, folders);
            setStore({ ...s, projects: s.projects ?? [] });
            const created = (s.projects ?? []).find(p => p.name === name.trim());
            if (created) {
              setSelected(created.id);
              setView('prompts');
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
            setDiffPrompt(null);
            if (selected === id || !next.some(p => p.id === selected)) {
              setSelected(next[0]?.id ?? '');
              setView('prompts');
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
        <SiteHeader
          title={title}
          left={
            view === 'prompts' ? (
              <>
                <select
                  className={`${selectClass} shrink-0`}
                  value={sourceFilter}
                  aria-label="Filter by source"
                  onChange={e => setSourceFilter(e.target.value as SourceFilter)}
                >
                  <option value="all">All sources</option>
                  <option value="claude">Claude</option>
                  <option value="cursor">Cursor</option>
                  <option value="antigravity">Antigravity</option>
                </select>
                <select
                  className={`${selectClass} shrink-0`}
                  value={dateSort}
                  aria-label="Sort by date"
                  onChange={e => setDateSort(e.target.value as DateSort)}
                >
                  <option value="newest">Newest first</option>
                  <option value="oldest">Oldest first</option>
                </select>
                <Button
                  variant="outline"
                  size="icon"
                  className="size-8 shrink-0"
                  title={favOnly ? 'Show all prompts' : 'Show favorites only'}
                  aria-pressed={favOnly}
                  onClick={() => setFavOnly(v => !v)}
                >
                  <StarIcon className={favOnly ? 'fill-yellow-400 text-yellow-400' : undefined} />
                  <span className="sr-only">Favorites only</span>
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  className="h-8 shrink-0"
                  disabled={scanning || !selected}
                  title="Check the recently used workspace folders for file changes"
                  onClick={rescan}
                >
                  <RefreshCwIcon className={scanning ? 'animate-spin' : undefined} />
                  Scan changes
                </Button>
                <div className="flex shrink-0 rounded-lg border border-input p-0.5">
                  <Button
                    type="button"
                    variant={layout === 'grid' ? 'secondary' : 'ghost'}
                    size="icon-sm"
                    aria-label="Grid view"
                    aria-pressed={layout === 'grid'}
                    onClick={() => {
                      setLayout('grid');
                      localStorage.setItem('aipub-prompt-layout', 'grid');
                    }}
                  >
                    <LayoutGridIcon />
                  </Button>
                  <Button
                    type="button"
                    variant={layout === 'list' ? 'secondary' : 'ghost'}
                    size="icon-sm"
                    aria-label="List view"
                    aria-pressed={layout === 'list'}
                    onClick={() => {
                      setLayout('list');
                      localStorage.setItem('aipub-prompt-layout', 'list');
                    }}
                  >
                    <ListIcon />
                  </Button>
                </div>
              </>
            ) : undefined
          }
          actions={
            view === 'prompts' ? (
              <Input
                className="h-8 w-44 shrink-0 sm:w-56"
                value={query}
                placeholder="Search prompts…"
                onChange={e => setQuery(e.target.value)}
              />
            ) : undefined
          }
        />
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
          <div className="@container/main flex flex-1 flex-col gap-2">
            {view === 'settings' ? (
              <SettingsView settings={store.settings} onSaved={setStore} />
            ) : view === 'profile' ? (
              <ProfileView session={session} />
            ) : view === 'context' ? (
              selectedProject ? (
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
              )
            ) : (
              <div className="flex flex-col gap-4 px-4 py-4 md:gap-6 md:py-6 lg:px-6">
                {shown.length === 0 ? (
                  <Empty className="border-0 py-16">
                    <EmptyHeader>
                      <EmptyMedia variant="icon">
                        <FolderPlusIcon />
                      </EmptyMedia>
                      <EmptyTitle>No prompts yet</EmptyTitle>
                      <EmptyDescription>
                        Create a project in the sidebar, link at least one folder, then send prompts
                        from your IDE.
                      </EmptyDescription>
                    </EmptyHeader>
                  </Empty>
                ) : layout === 'grid' ? (
                  <div className="columns-1 gap-4 @xl/main:columns-2 @5xl/main:columns-3">
                    {shown.map(pr => {
                      const src = sourceMeta(pr.source);
                      return (
                        <Card
                          key={pr.id}
                          className="mb-4 inline-block w-full break-inside-avoid cursor-pointer bg-linear-to-t from-primary/5 to-card shadow-xs transition-colors hover:from-primary/10 dark:bg-card"
                          title="Click to view"
                          onClick={() => setDiffPrompt(pr)}
                        >
                          <CardHeader className="items-center">
                            {src.logo ? (
                              <img
                                src={src.logo}
                                alt={src.label}
                                title={src.label}
                                className={
                                  src.invertDark
                                    ? 'size-3.5 shrink-0 dark:invert'
                                    : 'size-3.5 shrink-0'
                                }
                              />
                            ) : (
                              <span className="text-xs text-muted-foreground">{src.label}</span>
                            )}
                            <CardAction className="flex items-center gap-1.5">
                              {changesBadge(pr)}
                              <Badge variant="outline">{pr.project}</Badge>
                              <span
                                role="button"
                                tabIndex={0}
                                title={pr.favorite ? 'Unfavorite' : 'Favorite'}
                                className="cursor-pointer text-muted-foreground transition-colors hover:text-yellow-500"
                                onClick={e => {
                                  e.stopPropagation();
                                  toggleFavorite(pr.id, !pr.favorite);
                                }}
                              >
                                <StarIcon
                                  className={
                                    pr.favorite
                                      ? 'size-3.5 fill-yellow-400 text-yellow-400'
                                      : 'size-3.5'
                                  }
                                />
                              </span>
                            </CardAction>
                          </CardHeader>
                          <CardContent className="pb-3">
                            <p className="line-clamp-[16] whitespace-pre-wrap text-sm">{pr.text}</p>
                          </CardContent>
                          <CardFooter className="mt-1 text-xs text-muted-foreground">
                            {new Date(pr.at).toLocaleString()}
                          </CardFooter>
                        </Card>
                      );
                    })}
                  </div>
                ) : (
                  <div className="flex flex-col gap-2">
                    {shown.map(pr => {
                      const src = sourceMeta(pr.source);
                      return (
                        <button
                          key={pr.id}
                          type="button"
                          title="Click to view"
                          className="flex w-full flex-col gap-1.5 rounded-lg border bg-card px-3 py-2.5 text-left shadow-xs transition-colors hover:bg-muted/50"
                          onClick={() => setDiffPrompt(pr)}
                        >
                          <div className="flex items-center gap-2">
                            {src.logo ? (
                              <img
                                src={src.logo}
                                alt={src.label}
                                title={src.label}
                                className={
                                  src.invertDark
                                    ? 'size-3.5 shrink-0 dark:invert'
                                    : 'size-3.5 shrink-0'
                                }
                              />
                            ) : (
                              <span className="w-3.5 shrink-0 text-[10px] text-muted-foreground">
                                {src.label.slice(0, 1)}
                              </span>
                            )}
                            <span className="ml-auto flex items-center gap-1.5">
                              {changesBadge(pr)}
                              <Badge variant="outline" className="max-w-40 truncate font-normal">
                                {pr.project}
                              </Badge>
                            </span>
                            <span
                              role="button"
                              tabIndex={0}
                              title={pr.favorite ? 'Unfavorite' : 'Favorite'}
                              className="cursor-pointer text-muted-foreground transition-colors hover:text-yellow-500"
                              onClick={e => {
                                e.stopPropagation();
                                toggleFavorite(pr.id, !pr.favorite);
                              }}
                            >
                              <StarIcon
                                className={
                                  pr.favorite
                                    ? 'size-3.5 fill-yellow-400 text-yellow-400'
                                    : 'size-3.5'
                                }
                              />
                            </span>
                          </div>
                          <p className="line-clamp-2 whitespace-pre-wrap text-sm">{pr.text}</p>
                          <span className="text-xs text-muted-foreground">
                            {new Date(pr.at).toLocaleString()}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                )}
                {hasOlder && shown.length > 0 && (
                  <Button
                    variant="outline"
                    className="mx-auto"
                    disabled={loadingOlder}
                    onClick={loadOlder}
                  >
                    {loadingOlder ? 'Loading…' : 'Load older prompts'}
                  </Button>
                )}
              </div>
            )}
          </div>
        </div>
        <DiffSheet
          prompt={diffPrompt}
          onOpenChange={open => {
            if (!open) setDiffPrompt(null);
          }}
          onReverted={() => getStore().then(setStore)}
        />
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
  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle>OpenPrompt index model</CardTitle>
        <CardDescription>
          Downloaded once; after that, semantic indexing runs on your machine with no API calls.
        </CardDescription>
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
                <div className="flex items-center gap-2">
                  {m.downloaded ? (
                    <Badge variant="secondary">Downloaded · {m.sizeMb} MB</Badge>
                  ) : incomplete ? (
                    <Badge variant="outline">
                      Incomplete · {m.sizeMb} / {m.downloadMb} MB
                    </Badge>
                  ) : (
                    <Badge variant="outline">Not downloaded · {m.downloadMb} MB</Badge>
                  )}
                </div>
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
  const [mcpCmd, setMcpCmd] = useState('aipub-agent');
  const [platform, setPlatform] = useState('');
  useEffect(() => {
    invoke<string>('mcp_command')
      .then(setMcpCmd)
      .catch(() => {});
    invoke<string>('platform')
      .then(setPlatform)
      .catch(() => {});
  }, []);
  const save = async (patch: Partial<Settings>) => {
    try {
      onSaved(await invoke<Store>('set_settings', { ...s, ...patch }));
      toast('Settings saved');
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className="mx-auto flex w-full max-w-5xl flex-col gap-6 px-4 py-4 md:gap-8 md:py-6 lg:px-6">
      <Card>
        <CardHeader className="border-b">
          <CardTitle>App behavior</CardTitle>
          <CardDescription>How OpenPrompt runs on your computer.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-5 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="autostart"
              checked={s.autostart}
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
              checked={s.background}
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

      <p className="pb-2 text-center text-xs text-muted-foreground">
        OpenPrompt - powered by{' '}
        <a
          href="https://www.aipub.io"
          target="_blank"
          rel="noreferrer"
          className="font-medium text-foreground underline-offset-4 hover:underline"
        >
          OpenPrompt
        </a>
      </p>
    </div>
  );
}

export default App;
