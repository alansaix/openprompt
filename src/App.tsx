import { useCallback, useEffect, useMemo, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';
import { type View } from '@/components/app-sidebar';
import { LockedProject } from '@/components/locked-project';
import { AuthPage } from '@/components/auth-page';
import { AppUserMenu } from '@/components/app-user-menu';
import { GetProButton } from '@/components/get-pro-button';
import { CreateProjectDialog } from '@/components/create-project-dialog';
import { ProfileView } from '@/components/profile-view';
import { SettingsView, type SettingsNavId } from '@/components/settings-view';
import { SiteHeader } from '@/components/site-header';
import { Button } from '@/components/ui/button';
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty';
import { Onboarding } from '@/components/onboarding';
import { SetupProgressRing } from '@/components/setup-progress';
import { LEGAL_UPDATED } from '@/lib/legal';
import { ContextView } from '@/components/context-view';
import { AgentLanding } from '@/components/agent-landing';
import {
  ProjectWorkspace,
  type WorkspaceSide,
  type WorkspaceTab,
} from '@/components/project-workspace';
import type { DateSort, SourceFilter } from '@/components/workspace/shared';
import { GuideCard } from '@/components/welcome-guide';
import { restoreSession, signOut as endSession, type AuthSession } from '@/lib/auth';
import { GUIDE_TABS, useWelcomeGuide, type GuideProgress } from '@/lib/guide-steps';
import { forgetDrafts } from '@/lib/use-draft';
import { shareIndexWithIdes } from '@/components/ide-index-card';
import {
  addRepo,
  createProject,
  projectFolders,
  projectOfRepo,
  removeRepo,
  setProjectActive,
  setProjectFolders,
  getPrompts,
  absorbStore,
  getStore,
  ideIndexStatus,
  legalAccepted,
  retainPrompts,
  storeRevision,
  isLocked,
  scanProject,
  rescanCaptures,
  syncAccount,
  NOTCH_OPEN_EVENT,
  type NotchOpenRequest,
  type PagedPrompt,
  type Project,
  type Store,
} from './store';
import './App.css';

/** What the workspace is given while no project exists: repositories come first. */
const NO_PROJECT: Project = { id: '', name: '', createdAt: 0, prompts: [] };

function App() {
  const [session, setSession] = useState<AuthSession | null>(null);
  const [onboarding, setOnboarding] = useState(false);
  /** False until onboarding/policy check finishes, so the window does not flash. */
  const [gateChecked, setGateChecked] = useState(false);
  const [authReady, setAuthReady] = useState(false);
  const [store, setStore] = useState<Store>({ projects: [] });
  const [view, setView] = useState<View>('prompts');
  const [workspaceTab, setWorkspaceTab] = useState<WorkspaceTab>('changes');
  const [selected, setSelected] = useState('');
  const [query, setQuery] = useState('');
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('all');
  const [favOnly, setFavOnly] = useState(false);
  const [dateSort, setDateSort] = useState<DateSort>('newest');
  const [platform, setPlatform] = useState('');
  /** Which Settings section a deep link asked for. */
  const [settingsSection, setSettingsSection] = useState<SettingsNavId>('plan');
  /** Which create-project route the landing asked for ('' = the plain dialog). */
  const [createRoute, setCreateRoute] = useState<'' | 'new' | 'existing' | 'clone'>('');
  const [scanning, setScanning] = useState(false);
  const [trusted, setTrusted] = useState(true);
  const [wasUntrusted, setWasUntrusted] = useState(false);
  // Extra pages from "Load older" (get_store has the newest 200). Reset on change.
  const [older, setOlder] = useState<PagedPrompt[]>([]);
  const [hasOlder, setHasOlder] = useState(true);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);
  /** What the create dialog makes: a project, or repositories on their own. */
  const [createMode, setCreateMode] = useState<'project' | 'repo'>('repo');
  /** The repositories the dialog opens with. */
  const [createFolders, setCreateFolders] = useState<string[]>([]);
  /** The sidebar's side: repositories, worked in with git, or projects, which monitor them. */
  const [side, setSideState] = useState<WorkspaceSide>(() => {
    try {
      return localStorage.getItem('openprompt.side') === 'projects' ? 'projects' : 'repos';
    } catch {
      return 'repos';
    }
  });
  const setSide = useCallback((next: WorkspaceSide) => {
    setSideState(next);
    try {
      localStorage.setItem('openprompt.side', next);
    } catch {
      /* ignore */
    }
  }, []);
  const guide = useWelcomeGuide();
  const startGuide = guide.start;

  useEffect(() => {
    restoreSession()
      .then(setSession)
      .finally(() => setAuthReady(true));
  }, []);

  /** Run onboarding unless `onboarded` and the current policy are both accepted. */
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
        // From the store itself: the app's list is empty until its first poll
        // lands, and someone with projects must never get the guide.
        if (!s.projects?.length) startGuide();
      } catch {
        // Store unreadable: run onboarding rather than opening an unconfirmed app.
        if (alive) setOnboarding(true);
      } finally {
        if (alive) setGateChecked(true);
      }
    })();
    return () => {
      alive = false;
    };
  }, [session, startGuide]);

  useEffect(() => {
    setOlder([]);
    setHasOlder(true);
  }, [selected]);

  // The notch opens a session's project, or a Settings section.
  useEffect(() => {
    const un = listen<NotchOpenRequest>(NOTCH_OPEN_EVENT, e => {
      const { projectId, section } = e.payload;
      if (section) {
        setSettingsSection(section as SettingsNavId);
        setView('settings');
      } else if (projectId) {
        setSelected(projectId);
        setView('prompts');
        setSide('projects');
      }
    });
    return () => void un.then(f => f());
  }, [setSide]);
  useEffect(() => {
    if (!session) return;
    let alive = true;
    let rev = '';
    const refresh = () => {
      const id = selected;
      if (!id) {
        getStore()
          .then(s => {
            if (alive) setStore(prev => absorbStore(prev, s));
          })
          .catch(() => {});
        return;
      }
      storeRevision(id)
        .then(next => {
          if (!alive || next === rev) return;
          return getStore(id).then(s => {
            if (!alive) return;
            rev = next;
            setStore(prev => retainPrompts(prev, s, id));
          });
        })
        .catch(() => {});
    };
    refresh();
    // Prompt text is fetched only when this project's stamp changes.
    const t = setInterval(refresh, 2000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [session, selected]);

  useEffect(() => {
    if (!session) return;
    void syncAccount();
  }, [session, selected]);

  const projects = store.projects ?? [];
  const repos = store.repos ?? [];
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
    // projectIds tracks membership without depending on poll array identity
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

  /** Every captured prompt for this project. */
  const allPrompts = useMemo(() => {
    const names = new Map(projects.map(p => [p.id, p.name]));
    const base = projects
      .filter(p => p.id === selected)
      .flatMap(p => (p.prompts ?? []).map(pr => ({ ...pr, project: p.name })));
    const seen = new Set(base.map(pr => pr.id));
    const extra = older
      .filter(pr => !seen.has(pr.id) && names.has(pr.projectId))
      .map(pr => ({ ...pr, project: names.get(pr.projectId)! }));
    return [...base, ...extra].sort((a, b) => (dateSort === 'newest' ? b.at - a.at : a.at - b.at));
  }, [projects, older, selected, dateSort]);

  /** …and the filtered view of it, which is what one thread renders. */
  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return allPrompts.filter(pr => {
      if (favOnly && !pr.favorite) return false;
      if (sourceFilter !== 'all' && pr.source.trim().toLowerCase() !== sourceFilter) {
        return false;
      }
      return !q || pr.text.toLowerCase().includes(q);
    });
  }, [allPrompts, query, sourceFilter, favOnly]);

  const toggleFavorite = (id: string, favorite: boolean) => {
    invoke<Store>('set_favorite', { id, favorite })
      .then(s => {
        setStore(prev => retainPrompts(prev, s, selected));
        setOlder(o => o.map(pr => (pr.id === id ? { ...pr, favorite } : pr)));
      })
      .catch(e => toast.error(String(e)));
  };

  const loadOlder = () => {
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
    rescanCaptures(selected)
      .then(found => scanProject(selected).then(s => ({ found, s })))
      .then(({ found, s }) => {
        setStore(prev => retainPrompts(prev, s, selected));
        const parts = [
          found.prompts && `${found.prompts} prompt${found.prompts === 1 ? '' : 's'}`,
          found.changes && `${found.changes} file change${found.changes === 1 ? '' : 's'}`,
          found.usage && `usage for ${found.usage}`,
        ].filter(Boolean);
        toast(parts.length ? `Added ${parts.join(', ')}` : 'Nothing was missed');
      })
      .catch(e => toast.error(String(e)))
      .finally(() => setScanning(false));
  };

  const selectedProject = projects.find(p => p.id === selected);
  // Locked: not monitored, index dropped — hide Git and settings, not stale data.
  const projectLocked = !!selectedProject && isLocked(selectedProject);

  const hasProject = !!selectedProject;
  const guideAt = guide.at;
  const guideGo = guide.go;
  // Creating the project ends step one, and an existing project passes over it.
  useEffect(() => {
    if (guideAt === 'project' && hasProject) guideGo('captures');
  }, [guideAt, guideGo, hasProject]);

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

  if (!gateChecked) {
    return <div className="h-full w-full bg-background" />;
  }

  if (onboarding) {
    return (
      <Onboarding
        store={store}
        onDone={s => {
          setStore(prev => absorbStore(prev, s));
          setOnboarding(false);
          // Onboarding done and nothing to work in yet: a first run, so the guide
          // starts over. What this window stored about an earlier install's guide
          // outlives that install's app data, and must not keep a new user out.
          if (!s.projects?.length) guide.go('project');
        }}
      />
    );
  }

  const goPrompts = () => {
    setView('prompts');
  };

  /** The guide's Back and Next. Every step is on the workspace. */
  const moveGuide = (next: GuideProgress) => {
    guide.go(next);
    goPrompts();
  };
  /** With no project the guide is back at step one, whatever step it was on. */
  const guideStep =
    guideAt === null || guideAt === 'done' ? null : hasProject ? guideAt : 'project';

  const appUser = {
    name: session.name,
    email: session.email,
    picture: session.picture,
  };

  const openView = (v: View) => {
    setView(v);
  };

  const signOut = async () => {
    await endSession();
    setSession(null);
  };

  /** Setup ring + account, pinned to the right of every header in the app. */
  const headerActions = (
    <>
      <SetupProgressRing store={store} onResume={() => setOnboarding(true)} />
      <GetProButton />
      <AppUserMenu user={appUser} onView={openView} onSignOut={signOut} />
    </>
  );

  const handleCreate = async (name: string, folders: string[], link?: string) => {
    try {
      const s = await createProject(name, folders, link);
      setStore(prev => absorbStore(prev, s));
      const created = (s.projects ?? []).find(p => p.name === name.trim());
      if (created) {
        setSelected(created.id);
        setSide('projects');
        goPrompts();
        toast(
          link
            ? 'Project created - counted as one with your other device'
            : 'Project created - monitoring its folders'
        );
        // IDE agents reach the project's other folders only through the IDE index.
        void ideIndexStatus()
          .then(st => {
            if (st.on || !st.ides.some(i => i.found)) return;
            toast.warning("IDE agents can't see this project yet", {
              description: 'Sharing the project index with IDE agents is off.',
              action: { label: 'Turn on', onClick: () => void shareIndexWithIdes() },
            });
          })
          .catch(() => {});
      }
    } catch (e) {
      toast.error(String(e));
    }
  };

  const openCreate = (
    mode: 'project' | 'repo',
    folders: string[] = [],
    route: '' | 'new' | 'existing' | 'clone' = ''
  ) => {
    setCreateMode(mode);
    setCreateFolders(folders);
    setCreateRoute(route);
    setCreateOpen(true);
  };

  /** Repositories on the list, and no project: git works in them as it is. */
  const handleAddRepos = async (folders: string[]) => {
    try {
      let next: Store | null = null;
      for (const f of folders) next = await addRepo(f);
      const s = next;
      if (!s) return [];
      setStore(prev => absorbStore(prev, s));
      // Added from inside Create Project, the person stays where they are.
      if (createMode === 'repo') setSide('repos');
      toast(folders.length === 1 ? 'Repository added' : `${folders.length} repositories added`);
      // What the list calls them (a path is canonicalised on the way in), free ones only.
      return (s.repos ?? []).filter(
        r => (!repos.includes(r) || folders.includes(r)) && !projectOfRepo(s.projects ?? [], r)
      );
    } catch (e) {
      toast.error(String(e));
      return [];
    }
  };

  const removeRepoFromList = async (folder: string) => {
    try {
      const s = await removeRepo(folder);
      setStore(prev => absorbStore(prev, s));
      toast('Removed from the list');
    } catch (e) {
      toast.error(String(e));
    }
  };

  /** A project starts monitoring a repository. Git in it is not changed. */
  const addRepoToProject = async (folder: string, projectId: string) => {
    const p = projects.find(x => x.id === projectId);
    if (!p) return;
    try {
      const s = await setProjectFolders(projectId, [...projectFolders(p), folder]);
      setStore(prev => absorbStore(prev, s));
      toast(`${p.name} now monitors this repository`);
    } catch (e) {
      toast.error(String(e));
    }
  };

  const renameProject = async (id: string, name: string) => {
    try {
      const s = await invoke<Store>('rename_project', { id, name });
      setStore(prev => absorbStore(prev, s));
      toast('Project renamed');
    } catch (e) {
      toast.error(String(e));
    }
  };

  const toggleProjectActive = async (id: string, active: boolean) => {
    try {
      const s = await setProjectActive(id, active);
      setStore(prev => absorbStore(prev, s));
      toast(active ? 'Monitoring resumed' : 'Monitoring paused');
    } catch (e) {
      toast.error(String(e));
    }
  };

  const deleteProject = async (id: string) => {
    try {
      const s = await invoke<Store>('delete_project', { id });
      forgetDrafts(id);
      const next = s.projects ?? [];
      setStore(prev => absorbStore(prev, { ...s, projects: next }));
      if (selected === id || !next.some(p => p.id === selected)) {
        setSelected(next[0]?.id ?? '');
        goPrompts();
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
          <SiteHeader title={title} onBack={goPrompts} actions={headerActions} />
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <SettingsView
              initialSection={settingsSection}
              settings={store.settings}
              onSaved={next => setStore(prev => ({ ...prev, settings: next.settings }))}
              // From step one: with a project, that moves on to Captures by itself.
              onStartTour={() => moveGuide('project')}
            />
          </div>
        </>
      ) : view === 'profile' ? (
        <>
          <SiteHeader title={title} onBack={goPrompts} actions={headerActions} />
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
            <ProfileView session={session} />
          </div>
        </>
      ) : view === 'context' ? (
        <>
          <SiteHeader title={title} onBack={goPrompts} actions={headerActions} />
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            {selectedProject && projectLocked ? (
              <LockedProject project={selectedProject} />
            ) : selectedProject ? (
              <ContextView
                project={selectedProject}
                onStore={s => setStore(prev => absorbStore(prev, s))}
                onRename={renameProject}
                onToggleActive={toggleProjectActive}
                onDelete={deleteProject}
              />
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
      ) : selectedProject || repos.length > 0 ? (
        <ProjectWorkspace
          project={selectedProject ?? NO_PROJECT}
          projects={projects}
          side={side}
          onSide={setSide}
          repos={repos}
          onAddRepo={() => openCreate('repo')}
          onRemoveRepo={removeRepoFromList}
          onAddToProject={addRepoToProject}
          onNewProject={folder => openCreate('project', folder ? [folder] : [])}
          user={appUser}
          onView={openView}
          onOpenCaptureSettings={() => {
            setSettingsSection('capture');
            openView('settings');
          }}
          onSignOut={signOut}
          onSelectProject={id => {
            setSelected(id);
          }}
          onCreateProject={handleCreate}
          onDeleteProject={deleteProject}
          onOpenContext={id => {
            setSelected(id);
            setView('context');
          }}
          prompts={shown}
          allPrompts={allPrompts}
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
          onPromptReverted={() =>
            getStore(selected).then(s => setStore(prev => retainPrompts(prev, s, selected)))
          }
          locked={projectLocked}
          store={store}
          onResumeOnboarding={() => setOnboarding(true)}
          guideTab={GUIDE_TABS.find(t => t === guideAt)}
        />
      ) : (
        <>
          <SiteHeader title="OpenPrompt" actions={headerActions} />
          <AgentLanding onStart={route => openCreate('repo', [], route ?? '')} />
        </>
      )}
      <CreateProjectDialog
        open={createOpen}
        onOpenChange={setCreateOpen}
        onCreate={handleCreate}
        onAddRepos={handleAddRepos}
        mode={createMode}
        repos={repos}
        watched={Object.fromEntries(
          repos.flatMap(r => {
            const owner = projectOfRepo(projects, r);
            return owner ? [[r, owner.name]] : [];
          })
        )}
        initialFolders={createFolders}
        initialRoute={createRoute}
      />
      {guideStep && (
        <GuideCard
          at={guideStep}
          onGo={moveGuide}
          onSkip={() => guide.go('done')}
          onCreateProject={() => {
            goPrompts();
            openCreate('project');
          }}
        />
      )}
    </div>
  );
}

export default App;
