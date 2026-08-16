import { useEffect, useMemo, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { type View } from '@/components/app-sidebar';
import { LockedProject } from '@/components/locked-project';
import { AuthPage } from '@/components/auth-page';
import { AppUserMenu } from '@/components/app-user-menu';
import { CreateProjectDialog } from '@/components/create-project-dialog';
import { ProfileView } from '@/components/profile-view';
import { SettingsView } from '@/components/settings-view';
import { SiteHeader } from '@/components/site-header';
import { Button } from '@/components/ui/button';
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty';
import { Onboarding } from '@/components/onboarding';
import { LEGAL_UPDATED } from '@/lib/legal';
import { ContextView } from '@/components/context-view';
import {
  ProjectWorkspace,
  type WorkspaceMode,
  type WorkspaceTab,
} from '@/components/project-workspace';
import { restoreSession, signOut as endSession, type AuthSession } from '@/lib/auth';
import {
  createProject,
  setProjectActive,
  getPrompts,
  getStore,
  legalAccepted,
  isLocked,
  scanProject,
  syncAccount,
  type PagedPrompt,
  type Store,
} from './store';
import './App.css';

type SourceFilter = 'all' | 'claude' | 'cursor' | 'antigravity' | 'codex' | 'agent';
type DateSort = 'newest' | 'oldest';

function App() {
  const [session, setSession] = useState<AuthSession | null>(null);
  const [onboarding, setOnboarding] = useState(false);
  /**
   * Whether the onboarding gate has been checked for this session.
   *
   * Nothing renders until it has: the check is async, and showing the main
   * window first would flash the app at someone who has not finished setting it
   * up - or accepted the policy.
   */
  const [gateChecked, setGateChecked] = useState(false);
  const [authReady, setAuthReady] = useState(false);
  const [store, setStore] = useState<Store>({ projects: [] });
  const [view, setView] = useState<View>('prompts');
  const [workspaceTab, setWorkspaceTab] = useState<WorkspaceTab>('prompts');
  // Git ⇄ Agent Mode: which detail view the workspace shows on the right.
  // Held here so switching projects or leaving Settings doesn't lose it.
  const [workspaceMode, setWorkspaceMode] = useState<WorkspaceMode>('git');
  const [selected, setSelected] = useState('');
  const [query, setQuery] = useState('');
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('all');
  const [favOnly, setFavOnly] = useState(false);
  const [dateSort, setDateSort] = useState<DateSort>('newest');
  const [platform, setPlatform] = useState('');
  const [scanning, setScanning] = useState(false);
  const [trusted, setTrusted] = useState(true);
  const [wasUntrusted, setWasUntrusted] = useState(false);
  // pages fetched via "Load older" (get_store only carries the newest 200
  // per project); reset when the project selection changes
  const [older, setOlder] = useState<PagedPrompt[]>([]);
  const [hasOlder, setHasOlder] = useState(true);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);

  useEffect(() => {
    restoreSession()
      .then(setSession)
      .finally(() => setAuthReady(true));
  }, []);

  /**
   * Decide whether onboarding runs, every time there is a session.
   *
   * On launch as well as on a fresh sign-in - a restored session used to skip
   * this entirely, so quitting halfway through setup and reopening dropped you
   * straight into the app with setup unfinished and the policy unaccepted.
   *
   * Two conditions, not one. `onboarded` covers a first run; the acceptance
   * check covers a decline, a quit before the last step, and a policy that has
   * changed since it was last accepted.
   */
  useEffect(() => {
    if (!session) {
      setGateChecked(false);
      return;
    }
    let alive = true;
    void (async () => {
      try {
        const [s, legal] = await Promise.all([getStore(), legalAccepted(LEGAL_UPDATED)]);
        if (!alive) return;
        setOnboarding(!s.onboarded || !legal.accepted);
      } catch {
        // Store unreadable: onboarding writes it, so run onboarding rather
        // than opening an app whose setup cannot be confirmed.
        if (alive) setOnboarding(true);
      } finally {
        if (alive) setGateChecked(true);
      }
    })();
    return () => {
      alive = false;
    };
  }, [session]);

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

  useEffect(() => {
    if (!session) return;
    void syncAccount();
  }, [session, selected, workspaceMode]);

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
  // A locked project has no live data behind any of its screens - not monitored,
  // index dropped, context not maintained - so Git mode, Agent mode and its
  // settings are all replaced rather than shown with stale contents.
  const projectLocked = !!selectedProject && isLocked(selectedProject);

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
    return <AuthPage onSignedIn={setSession} />;
  }

  // The gate has not answered yet - hold, rather than flash the main window.
  if (!gateChecked) {
    return <div className="h-full w-full bg-background" />;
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

  const goPrompts = () => {
    setView('prompts');
    setWorkspaceTab('prompts');
  };

  const appUser = {
    name: session.name,
    email: session.email,
    picture: session.picture,
  };

  const openView = (v: View) => {
    setView(v);
    if (v === 'prompts') setWorkspaceTab('prompts');
  };

  const signOut = async () => {
    await endSession();
    setSession(null);
  };

  const handleCreate = async (name: string, folders: string[]) => {
    try {
      const s = await createProject(name, folders);
      setStore({ ...s, projects: s.projects ?? [] });
      const created = (s.projects ?? []).find(p => p.name === name.trim());
      if (created) {
        setSelected(created.id);
        goPrompts();
        toast('Project created - monitoring its folders');
      }
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      {platform === 'macos' && axEngineOn && !trusted ? (
        <div className="z-50 flex shrink-0 items-center gap-3 border-b border-destructive/30 bg-destructive/15 px-4 py-2 text-sm">
          <p className="flex-1 text-destructive">
            Accessibility permission is needed for the tray Enhance action (not for saving prompts).
            {import.meta.env.DEV && ' Dev mode: grant it to Cursor/your terminal.'}
          </p>
          <Button
            variant="destructive"
            size="sm"
            onClick={() => invoke('open_accessibility_settings').catch(e => toast.error(String(e)))}
          >
            Grant permission
          </Button>
        </div>
      ) : platform === 'macos' && axEngineOn && wasUntrusted ? (
        <div className="z-50 flex shrink-0 items-center gap-3 border-b bg-muted px-4 py-2 text-sm">
          <p className="flex-1">
            Permission granted - restart {import.meta.env.DEV ? 'tauri dev' : 'the app'} so Enhance
            can run.
          </p>
          {!import.meta.env.DEV && (
            <Button size="sm" onClick={() => invoke('restart_app').catch(() => {})}>
              Restart app
            </Button>
          )}
        </div>
      ) : null}
      {view === 'settings' ? (
        <>
          <SiteHeader title={title} onBack={goPrompts} />
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
            <SettingsView
              settings={store.settings}
              projects={store.projects}
              onSaved={next => setStore(prev => ({ ...prev, settings: next.settings }))}
            />
          </div>
        </>
      ) : view === 'profile' ? (
        <>
          <SiteHeader title={title} onBack={goPrompts} />
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
            <ProfileView session={session} />
          </div>
        </>
      ) : view === 'context' ? (
        <>
          <SiteHeader title={title} onBack={goPrompts} />
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto overscroll-none">
            {selectedProject && projectLocked ? (
              <LockedProject project={selectedProject} />
            ) : selectedProject ? (
              <ContextView project={selectedProject} onStore={setStore} />
            ) : (
              <Empty className="border-0 py-16">
                <EmptyHeader>
                  <EmptyTitle>No project selected</EmptyTitle>
                  <EmptyDescription>
                    Create a project from the toolbar to manage its settings.
                  </EmptyDescription>
                </EmptyHeader>
              </Empty>
            )}
          </div>
        </>
      ) : selectedProject ? (
        <ProjectWorkspace
          project={selectedProject}
          projects={projects}
          user={appUser}
          onView={openView}
          onSignOut={signOut}
          onSelectProject={id => {
            setSelected(id);
            setWorkspaceTab('prompts');
          }}
          onCreateProject={handleCreate}
          onToggleActive={async (id, active) => {
            try {
              const s = await setProjectActive(id, active);
              setStore({ ...s, projects: s.projects ?? [] });
              toast(active ? 'Monitoring resumed' : 'Monitoring paused');
            } catch (e) {
              toast.error(String(e));
            }
          }}
          onDeleteProject={async id => {
            try {
              const s = await invoke<Store>('delete_project', { id });
              const next = s.projects ?? [];
              setStore({ ...s, projects: next });
              if (selected === id || !next.some(p => p.id === selected)) {
                setSelected(next[0]?.id ?? '');
                goPrompts();
              }
            } catch (e) {
              toast.error(String(e));
            }
          }}
          onRenameProject={async (id, name) => {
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
          prompts={shown}
          tab={workspaceTab}
          onTab={setWorkspaceTab}
          mode={workspaceMode}
          onMode={setWorkspaceMode}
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
          locked={projectLocked}
        />
      ) : (
        <>
          <SiteHeader
            title="OpenPrompt"
            actions={<AppUserMenu user={appUser} onView={openView} onSignOut={signOut} />}
          />
          <Empty className="min-h-0 flex-1 border-0 py-16">
            <EmptyHeader>
              <EmptyTitle>No project yet</EmptyTitle>
              <EmptyDescription>
                Create a project and link at least one folder to start capturing prompts.
              </EmptyDescription>
              <Button className="mt-4" onClick={() => setCreateOpen(true)}>
                Create project
              </Button>
            </EmptyHeader>
          </Empty>
          <CreateProjectDialog
            open={createOpen}
            onOpenChange={setCreateOpen}
            onCreate={handleCreate}
          />
        </>
      )}
    </div>
  );
}

export default App;
