import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';
import { type View } from '@/components/app-sidebar';
import { AppUserMenu } from '@/components/app-user-menu';
import { CreateProjectDialog, MAX_PROJECT_NAME_LEN } from '@/components/create-project-dialog';
import { SettingsView, type SettingsNavId } from '@/components/settings-view';
import { SiteHeader } from '@/components/site-header';
import { Button } from '@/components/ui/button';
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty';
import { Onboarding } from '@/components/onboarding';
import { SetupProgressRing } from '@/components/setup-progress';
import { ContextView } from '@/components/context-view';
import { AgentLanding } from '@/components/agent-landing';
import {
  ProjectWorkspace,
  type WorkspaceSide,
  type WorkspaceTab,
} from '@/components/project-workspace';
import type { DateSort, SourceFilter } from '@/components/workspace/shared';
import { GuideCard } from '@/components/welcome-guide';
import { GUIDE_TABS, useWelcomeGuide, type GuideProgress } from '@/lib/guide-steps';
import { useToolLabels } from '@/lib/tool-labels';
import { shareIndexWithIdes } from '@/components/ide-index-card';
import {
  addRepo,
  axTrusted,
  createProject,
  deleteProject,
  getPlatform,
  openAccessibilitySettings,
  projectFolders,
  projectOfRepo,
  removeRepo,
  renameProject,
  restartApp,
  setFavorite,
  setProjectActive,
  setProjectFolders,
  getPrompts,
  absorbStore,
  getStore,
  ideIndexStatus,
  retainPrompts,
  storeRevision,
  scanProject,
  rescanCaptures,
  NOTCH_OPEN_EVENT,
  PROMPT_PAGE,
  type NotchOpenRequest,
  type PagedPrompt,
  type Project,
  type Store,
} from './store';
import './App.css';
import { DEMO } from '@/lib/demo';

/** What the workspace is given while no project exists: repositories come first. */
const NO_PROJECT: Project = { id: '', name: '', createdAt: 0, prompts: [] };

/** Where the capture list's Newest first / Oldest first choice is kept on this computer. */
const DATE_SORT_KEY = 'openprompt.captureSort';

function App() {
  // Cursor or Grok Build, by what is installed: every tool name below reads it.
  useToolLabels();
  const [onboarding, setOnboarding] = useState(false);
  /** False until the onboarding check finishes, so the window does not flash. */
  const [gateChecked, setGateChecked] = useState(false);
  const [store, setStore] = useState<Store>({ projects: [] });
  const [view, setView] = useState<View>('prompts');
  const [workspaceTab, setWorkspaceTab] = useState<WorkspaceTab>('changes');
  const [selected, setSelected] = useState('');
  /** The project open now, for an answer that arrives after another was picked. */
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const [query, setQuery] = useState('');
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('all');
  const [favOnly, setFavOnly] = useState(false);
  /** The capture list's order, kept across restarts; newest first until changed. */
  const [dateSort, setDateSortState] = useState<DateSort>(() => {
    try {
      return localStorage.getItem(DATE_SORT_KEY) === 'oldest' ? 'oldest' : 'newest';
    } catch {
      return 'newest';
    }
  });
  const setDateSort = useCallback((next: DateSort) => {
    setDateSortState(next);
    try {
      localStorage.setItem(DATE_SORT_KEY, next);
    } catch {
      /* ignore */
    }
  }, []);
  const [platform, setPlatform] = useState('');
  /** Which Settings section a deep link asked for. */
  const [settingsSection, setSettingsSection] = useState<SettingsNavId>('capture');
  /** Which create-project route the landing asked for ('' = the plain dialog). */
  const [createRoute, setCreateRoute] = useState<'' | 'new' | 'existing' | 'clone'>('');
  const [scanning, setScanning] = useState(false);
  const [trusted, setTrusted] = useState(true);
  const [wasUntrusted, setWasUntrusted] = useState(false);
  // Extra pages from "Load older" (get_store has the newest 200). Reset on change.
  const [older, setOlder] = useState<PagedPrompt[]>([]);
  /** False once a page came back short: nothing earlier is left. */
  const [hasOlder, setHasOlder] = useState(true);
  const [loadingOlder, setLoadingOlder] = useState(false);
  /** Bumped when the pages are dropped, so one asked for before that is not added. */
  const olderGen = useRef(0);
  const [createOpen, setCreateOpen] = useState(false);
  /** What the create dialog makes: a project, or repositories on their own. */
  const [createMode, setCreateMode] = useState<'project' | 'repo'>('repo');
  /** The repositories the dialog opens with. */
  const [createFolders, setCreateFolders] = useState<string[]>([]);
  /** Name offered when the empty start continues into Create Project. */
  const [createName, setCreateName] = useState('');
  /** Repositories just added from the empty start, handed to Create Project when that dialog closes. */
  const projectAfterRepo = useRef<string[] | null>(null);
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

  /** Run onboarding until it has been finished once. */
  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const s = await getStore();
        if (!alive) return;
        setOnboarding(!s.onboarded);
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
  }, [startGuide]);

  useEffect(() => {
    olderGen.current++;
    setOlder([]);
    setHasOlder(true);
    setLoadingOlder(false);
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
  }, [selected]);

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
    getPlatform()
      .then(setPlatform)
      .catch(() => {});
  }, []);
  useEffect(() => {
    if (platform !== 'macos' || !axEngineOn) return;
    const check = () =>
      axTrusted()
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
    setFavorite(id, favorite)
      .then(s => {
        const open = selectedRef.current;
        setStore(prev => retainPrompts(prev, s, open));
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
    const gen = olderGen.current;
    setLoadingOlder(true);
    getPrompts(selected, at, id)
      .then(page => {
        // Another project was opened meanwhile: this page is not one of its.
        if (gen !== olderGen.current) return;
        setOlder(o => [...o, ...page]);
        if (page.length < PROMPT_PAGE) setHasOlder(false);
      })
      .catch(() => {})
      .finally(() => gen === olderGen.current && setLoadingOlder(false));
  };

  const rescan = () => {
    if (scanning) return;
    setScanning(true);
    rescanCaptures(selected)
      .then(found => scanProject(selected).then(s => ({ found, s })))
      .then(({ found, s }) => {
        // The project open now keeps its prompts, not the one the scan began in.
        const open = selectedRef.current;
        setStore(prev => retainPrompts(prev, s, open));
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
  // Fewer than a page loaded is the whole project: there is nothing earlier to show.
  const mayHaveOlder = hasOlder && (selectedProject?.prompts?.length ?? 0) >= PROMPT_PAGE;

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
      : view === 'context'
        ? `Settings · ${selectedProject?.name ?? ''}`
        : (selectedProject?.name ?? 'Prompts');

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

  const openView = (v: View) => {
    setView(v);
  };

  /** Setup ring + app menu, pinned to the right of every header in the app. */
  const headerActions = (
    <>
      <SetupProgressRing store={store} onResume={() => setOnboarding(true)} />
      {!DEMO && <AppUserMenu onView={openView} />}
    </>
  );

  const handleCreate = async (name: string, folders: string[]) => {
    try {
      const s = await createProject(name, folders);
      setStore(prev => absorbStore(prev, s));
      const created = (s.projects ?? []).find(p => p.name === name.trim());
      if (created) {
        setSelected(created.id);
        setSide('projects');
        goPrompts();
        toast('Project created - monitoring its folders');
        // IDE agents reach the project's other folders only through the IDE index.
        void ideIndexStatus()
          .then(st => {
            if (st.on || !st.ides.some(i => i.found)) return;
            toast.warning("Your agents can't see this project yet", {
              description: 'Share context with every agent is off in Settings → Capture.',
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
    route: '' | 'new' | 'existing' | 'clone' = '',
    name = ''
  ) => {
    setCreateMode(mode);
    setCreateFolders(folders);
    setCreateRoute(route);
    setCreateName(name);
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
      const added = (s.repos ?? []).filter(
        r => (!repos.includes(r) || folders.includes(r)) && !projectOfRepo(s.projects ?? [], r)
      );
      // Empty start: the next step is a project around the repository just added.
      if (repos.length === 0 && (s.projects ?? []).length === 0 && added.length > 0) {
        projectAfterRepo.current = added;
      }
      return added;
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

  const handleRename = async (id: string, name: string) => {
    try {
      const s = await renameProject(id, name);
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

  const handleDelete = async (id: string) => {
    try {
      const s = await deleteProject(id);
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

  const emptyStart = !selectedProject && repos.length === 0;

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden">
      {platform === 'macos' && axEngineOn && !trusted ? (
        <div className="z-50 flex shrink-0 items-center gap-3 border-b border-destructive/30 bg-destructive/15 px-4 py-2 text-sm">
          <p className="flex-1 text-destructive">
            Enhance needs the Accessibility permission.
            {import.meta.env.DEV && ' Dev mode: grant it to Cursor/your terminal.'}
          </p>
          <Button
            variant="destructive"
            size="sm"
            onClick={() => openAccessibilitySettings().catch(e => toast.error(String(e)))}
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
            <Button size="sm" onClick={() => restartApp().catch(() => {})}>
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
              projects={store.projects}
              onSaved={next => setStore(prev => ({ ...prev, settings: next.settings }))}
              // From step one: with a project, that moves on to Captures by itself.
              onStartTour={() => moveGuide('project')}
            />
          </div>
        </>
      ) : view === 'context' ? (
        <>
          <SiteHeader title={title} onBack={goPrompts} actions={headerActions} />
          <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
            {selectedProject ? (
              <ContextView
                project={selectedProject}
                onStore={s => setStore(prev => absorbStore(prev, s))}
                onRename={handleRename}
                onToggleActive={toggleProjectActive}
                onDelete={handleDelete}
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
      ) : emptyStart ? (
        <AgentLanding actions={headerActions} onStart={route => openCreate('repo', [], route)} />
      ) : (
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
          onView={openView}
          onOpenCaptureSettings={() => {
            setSettingsSection('capture');
            openView('settings');
          }}
          onSelectProject={id => {
            setSelected(id);
          }}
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
          hasOlder={mayHaveOlder}
          loadingOlder={loadingOlder}
          onLoadOlder={loadOlder}
          scanning={scanning}
          onRescan={rescan}
          onPromptReverted={() =>
            getStore(selected)
              .then(s => {
                const open = selectedRef.current;
                setStore(prev => retainPrompts(prev, s, open));
              })
              // the next poll reads it again
              .catch(() => {})
          }
          store={store}
          onResumeOnboarding={() => setOnboarding(true)}
          guideTab={GUIDE_TABS.find(t => t === guideAt)}
        />
      )}
      <CreateProjectDialog
        open={createOpen}
        onOpenChange={open => {
          if (open) {
            setCreateOpen(true);
            return;
          }
          const next = projectAfterRepo.current;
          projectAfterRepo.current = null;
          if (next?.length) {
            const folder = next[0]?.split(/[/\\]/).filter(Boolean).pop() ?? '';
            openCreate('project', next, '', folder.slice(0, MAX_PROJECT_NAME_LEN));
            return;
          }
          setCreateOpen(false);
        }}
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
        initialName={createName}
        initialRoute={createRoute}
      />
      {guideStep && !emptyStart && !createOpen && (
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
