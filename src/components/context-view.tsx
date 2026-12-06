import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import {
  DownloadIcon,
  FileIcon,
  FolderIcon,
  FolderPlusIcon,
  LayersIcon,
  PlusIcon,
  RefreshCwIcon,
  Settings2Icon,
  Trash2Icon,
  XIcon,
  type LucideIcon,
} from 'lucide-react';
import { toast } from 'sonner';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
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
import { cn } from '@/lib/utils';
import {
  addContextFiles,
  getContext,
  getStore,
  gitProject,
  indexDetails,
  removeContextFiles,
  projectFolders,
  setProjectFolders,
  setProjectContext,
  syncContext,
  isActive,
  type GitInfo,
  type IndexDetails,
  type IndexProgress,
  type IndexResult,
  type ProjectContext,
  type Project,
  type SkippedFile,
  type Store,
} from '@/store';
import { exportProjectPrompts } from '@/lib/export-prompts';
import { MAX_PROJECT_FOLDERS, MAX_PROJECT_NAME_LEN } from '@/components/create-project-dialog';
import { useConfirm } from '@/components/confirm-dialog';
import { IdeIndexNotice } from '@/components/ide-index-card';
import { IndexRepos } from '@/components/index-details';
import { fmtInt } from '@/lib/usage';
import {
  SettingsRow,
  SettingsSection,
  settingsBodyTextClass,
  settingsDangerButtonClass,
  settingsPageClass,
} from '@/components/workspace/shared';

/** General actions share one width so Pause, Export, and Delete line up. */

type ProjectSettingsNavId = 'general' | 'folders' | 'index';

const PROJECT_SETTINGS_NAV: {
  id: ProjectSettingsNavId;
  label: string;
  about: string;
  icon: LucideIcon;
}[] = [
  { id: 'general', label: 'General', about: 'Name, monitoring, and sharing.', icon: Settings2Icon },
  {
    id: 'folders',
    label: 'Folders',
    about: 'The repositories this project watches.',
    icon: FolderIcon,
  },
  { id: 'index', label: 'Index', about: 'What agents and Enhance can search.', icon: LayersIcon },
];

function reportSkipped(skipped: SkippedFile[] | undefined) {
  if (!skipped?.length) return;
  toast.error(`${skipped.length} path${skipped.length > 1 ? 's' : ''} skipped`, {
    description:
      skipped
        .slice(0, 3)
        .map(s => `${s.path.split(/[/\\]/).pop()} (${s.why})`)
        .join(', ') + (skipped.length > 3 ? ` · +${skipped.length - 3} more` : ''),
  });
}

function shortPath(p: string) {
  const parts = p.replace(/\\/g, '/').split('/');
  return parts.length <= 2 ? p : parts.slice(-2).join('/');
}

type ProgressState = {
  phase: IndexProgress['phase'];
  label: string;
  pct: number | null;
  done: number;
  total: number;
};

function progressFrom(p: IndexProgress): ProgressState {
  if (p.phase === 'scanning') {
    return {
      phase: 'scanning',
      label: `Scanning prompts & paths…`,
      pct: null,
      done: p.kept ?? 0,
      total: p.scanned ?? 0,
    };
  }
  if (p.phase === 'indexing') {
    const done = p.done ?? 0;
    const total = Math.max(p.total ?? 1, 1);
    const step = p.step === 'prompts' ? 'prompts' : 'paths';
    return {
      phase: 'indexing',
      label: p.file ? `Indexing ${step}: ${shortPath(p.file)}` : `Indexing ${step}`,
      pct: Math.round((done / total) * 100),
      done,
      total,
    };
  }
  return {
    phase: 'done',
    label: `Indexed ${p.prompts ?? 0} prompts · ${p.added ?? 0} files`,
    pct: 100,
    done: p.added ?? 0,
    total: p.added ?? 0,
  };
}

function toastResult(r: IndexResult, verb: string) {
  toast(`${verb}: ${r.files} file${r.files === 1 ? '' : 's'} indexed`);
}

export function ContextView({
  project,
  onStore,
  onRename,
  onToggleActive,
  onDelete,
}: {
  project: Project;
  onStore: (s: Store) => void;
  onRename: (id: string, name: string) => void | Promise<void>;
  onToggleActive: (id: string, active: boolean) => void | Promise<void>;
  onDelete: (id: string) => void | Promise<void>;
}) {
  const [ctx, setCtx] = useState<ProjectContext | null>(null);
  const [nameDraft, setNameDraft] = useState(project.name);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<ProgressState | null>(null);
  const [dropping, setDropping] = useState(false);
  const [section, setSection] = useState<ProjectSettingsNavId>('general');
  const current = PROJECT_SETTINGS_NAV.find(n => n.id === section) ?? PROJECT_SETTINGS_NAV[0];
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [confirmDeleteProject, setConfirmDeleteProject] = useState(false);
  const [confirmDialog, confirm] = useConfirm();

  // Folders are the routing key: save to the backend, not local state.
  const folders = projectFolders(project);

  // Each folder's repository: its branch for the index view, and whether it
  // is gone from disk. A project keeps watching a folder that disappears - it
  // may be an unmounted drive - so this page is where the user finds out which
  // one and decides whether to drop it.
  const [gitRepos, setGitRepos] = useState<GitInfo[]>([]);
  useEffect(() => {
    let live = true;
    gitProject(project.id)
      .then(g => live && setGitRepos(g.repos))
      .catch(() => live && setGitRepos([]));
    return () => {
      live = false;
    };
  }, [project.id, JSON.stringify(folders)]);
  const missing = useMemo(
    () => new Set(gitRepos.filter(r => r.missing).map(r => r.folder)),
    [gitRepos]
  );

  const saveFolders = async (next: string[]) => {
    try {
      onStore(await setProjectFolders(project.id, next));
      toast('Project folders updated');
    } catch (e) {
      toast.error(String(e));
    }
  };

  // A project only monitors repositories already on the OpenPrompt list.
  const [freeRepos, setFreeRepos] = useState<string[]>([]);
  useEffect(() => {
    if (section !== 'folders') return;
    let live = true;
    getStore()
      .then(s => {
        if (!live) return;
        const taken = new Set((s.projects ?? []).flatMap(projectFolders));
        setFreeRepos((s.repos ?? []).filter(r => !taken.has(r)));
      })
      .catch(() => live && setFreeRepos([]));
    return () => {
      live = false;
    };
  }, [section, JSON.stringify(folders)]);
  const verbRef = useRef('Synced');

  const load = useCallback(
    () =>
      getContext(project.id)
        .then(setCtx)
        .catch(e => toast.error(String(e))),
    [project.id]
  );
  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    setSection('general');
    setConfirmDeleteProject(false);
  }, [project.id]);

  useEffect(() => {
    setNameDraft(project.name);
  }, [project.id, project.name]);

  // What the index holds, folder by folder: read when the Index page opens,
  // and again after every index job (each reloads `ctx`). It walks the
  // folders on disk, so nothing reads it while the page is closed.
  const [details, setDetails] = useState<IndexDetails | null>(null);
  useEffect(() => {
    if (section !== 'index') return;
    let live = true;
    indexDetails(project.id)
      .then(d => live && setDetails(d))
      .catch(e => live && toast.error(String(e)));
    return () => {
      live = false;
    };
  }, [project.id, section, ctx]);
  useEffect(() => setDetails(null), [project.id]);

  // Background index jobs emit `context-index` — never block the UI thread.
  useEffect(() => {
    let alive = true;
    const un = listen<IndexProgress>('context-index', e => {
      if (!alive) return;
      const p = e.payload;
      if (p.projectId && p.projectId !== project.id) return;
      if (p.phase === 'error') {
        setBusy(false);
        setProgress(null);
        toast.error(p.error ?? 'Index failed');
        return;
      }
      if (p.phase === 'done') {
        setProgress(progressFrom(p));
        reportSkipped(p.skipped);
        toastResult(p as IndexResult, verbRef.current);
        setBusy(false);
        setTimeout(() => setProgress(null), 800);
        void getStore()
          .then(onStore)
          .then(() => load())
          .catch(() => {});
        return;
      }
      setBusy(true);
      setProgress(progressFrom(p));
    });
    return () => {
      alive = false;
      un.then(f => f()).catch(() => {});
    };
  }, [project.id, onStore, load]);

  /** Kick off a background job; returns as soon as the worker starts. */
  const startJob = useCallback(
    async (start: () => Promise<{ started?: boolean }>, verb: string) => {
      verbRef.current = verb;
      setBusy(true);
      setProgress({
        phase: 'scanning',
        label: 'Starting in background…',
        pct: null,
        done: 0,
        total: 0,
      });
      try {
        await start();
      } catch (e) {
        setBusy(false);
        setProgress(null);
        toast.error(String(e));
      }
    },
    []
  );

  const addPaths = useCallback(
    async (list: string[]) => {
      if (list.length === 0) return;
      await startJob(() => addContextFiles(project.id, list), 'Indexed');
    },
    [project.id, startJob]
  );

  const pickFolder = async () => {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: 'Add folder to index',
      });
      if (selected === null) return;
      const folder = Array.isArray(selected) ? selected[0] : selected;
      if (folder) await addPaths([folder]);
    } catch (e) {
      toast.error(String(e));
    }
  };

  const pickFiles = async () => {
    try {
      const selected = await open({
        multiple: true,
        directory: false,
        title: 'Add files to index',
      });
      if (selected === null) return;
      await addPaths(Array.isArray(selected) ? selected : [selected]);
    } catch (e) {
      toast.error(String(e));
    }
  };

  useEffect(() => {
    const un = getCurrentWebview().onDragDropEvent(e => {
      if (e.payload.type === 'over') {
        setDropping(d => (d ? d : true));
      } else if (e.payload.type === 'leave') {
        setDropping(false);
      } else if (e.payload.type === 'drop') {
        setDropping(false);
        void addPaths(e.payload.paths);
      }
    });
    return () => {
      un.then(f => f()).catch(() => {});
    };
  }, [addPaths]);

  const commitRename = () => {
    const next = nameDraft.trim();
    if (!next) {
      setNameDraft(project.name);
      return;
    }
    if (next === project.name) return;
    void onRename(project.id, next);
  };

  const exportPrompts = (format: 'md' | 'txt') => {
    void exportProjectPrompts(project, format)
      .then(() => toast(format === 'md' ? 'Exported as Markdown' : 'Exported as text'))
      .catch(e => toast.error(String(e)));
  };

  const monitoringOn = isActive(project);

  const enabled = ctx?.enabled ?? true;
  const paths = ctx?.paths ?? [];
  const promptCount = ctx?.promptCount ?? 0;
  const changeFileCount = ctx?.changeFileCount ?? 0;
  const fileCount = ctx?.fileCount ?? 0;
  const hasIndex = promptCount > 0 || paths.length > 0 || fileCount > 0;

  return (
    <SidebarProvider
      className={cn(
        'h-full min-h-0 flex-1',
        dropping && 'outline-2 outline-dashed outline-primary'
      )}
      style={{ '--sidebar-width': '14rem' } as React.CSSProperties}
    >
      {confirmDialog}
      <Sidebar
        collapsible="none"
        className="border-r"
        role="navigation"
        aria-label="Project settings"
      >
        <SidebarContent>
          <SidebarGroup>
            <p className="px-2 pt-2 text-base font-semibold tracking-tight">Project settings</p>
            <p className="truncate px-2 pb-3 text-sm text-muted-foreground" title={project.name}>
              {project.name}
            </p>
            <SidebarGroupContent>
              <SidebarMenu>
                {PROJECT_SETTINGS_NAV.map(item => (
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
      <SidebarInset className="flex min-h-0 flex-col overflow-hidden">
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
          <div className={settingsPageClass}>
            <header className="px-1">
              <h1 className="text-xl font-semibold tracking-tight">{current.label}</h1>
              <p className="mt-1 text-sm text-muted-foreground">{current.about}</p>
            </header>
            <IdeIndexNotice key={project.id} />
            {section === 'general' && (
              <>
                <SettingsSection
                  title="Name"
                  description="Shown in the project list and in the top bar."
                >
                  <Input
                    value={nameDraft}
                    maxLength={MAX_PROJECT_NAME_LEN}
                    aria-label="Project name"
                    onChange={e => setNameDraft(e.target.value)}
                    onBlur={commitRename}
                    onKeyDown={e => {
                      if (e.key === 'Enter') e.currentTarget.blur();
                    }}
                  />
                </SettingsSection>

                <SettingsSection title="Monitoring" flush>
                  <SettingsRow
                    label="Save prompts typed here"
                    description={
                      monitoringOn
                        ? 'Prompts typed in these folders are saved.'
                        : 'Paused. Prompts typed here are not saved until you turn it back on.'
                    }
                    htmlFor="project-monitoring"
                  >
                    <SwitchToggle
                      id="project-monitoring"
                      checked={monitoringOn}
                      onCheckedChange={v => void onToggleActive(project.id, v)}
                    />
                  </SettingsRow>
                </SettingsSection>

                <SettingsSection
                  title="Export prompts"
                  description="Download the prompts in this project as a file."
                  action={
                    <div className="flex gap-2">
                      <Button variant="outline" size="sm" onClick={() => exportPrompts('md')}>
                        <DownloadIcon />
                        Markdown
                      </Button>
                      <Button variant="outline" size="sm" onClick={() => exportPrompts('txt')}>
                        <DownloadIcon />
                        Text
                      </Button>
                    </div>
                  }
                />

                <SettingsSection title="Danger zone" tone="danger" flush>
                  <SettingsRow
                    label="Delete project"
                    description="Permanently delete this project and all of its prompts."
                  >
                    <Button
                      size="sm"
                      variant="outline"
                      className={settingsDangerButtonClass}
                      onClick={() => setConfirmDeleteProject(true)}
                    >
                      <Trash2Icon />
                      Delete
                    </Button>
                  </SettingsRow>
                </SettingsSection>
              </>
            )}

            {section === 'folders' && (
              <SettingsSection
                title="Repositories"
                description="Remove one to stop watching it, or add one from your list."
              >
                <div className="space-y-3">
                  {folders.map(f => (
                    <div key={f} className="flex items-center gap-2 py-1">
                      <FolderIcon
                        className={`size-4 shrink-0 ${
                          missing.has(f) ? 'text-destructive' : 'text-muted-foreground'
                        }`}
                      />
                      <span className="truncate text-sm font-normal leading-relaxed" title={f}>
                        {f}
                      </span>
                      {missing.has(f) && (
                        <span
                          className="shrink-0 rounded-md border border-destructive/40 px-1.5 py-0.5 text-xs text-destructive"
                          title="Deleted, moved, or on a drive that isn't mounted"
                        >
                          Missing
                        </span>
                      )}
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        className="ml-auto"
                        disabled={folders.length === 1}
                        title={
                          folders.length === 1
                            ? 'A project needs at least one folder'
                            : 'Stop watching this folder'
                        }
                        onClick={() =>
                          confirm({
                            title: 'Stop watching this folder?',
                            description: `${f} leaves ${project.name}: prompts and changes made there are no longer captured. What was already captured stays, and nothing on disk is deleted. You can add it back from your list.`,
                            action: 'Stop watching',
                            onConfirm: () => void saveFolders(folders.filter(x => x !== f)),
                          })
                        }
                      >
                        <XIcon />
                        <span className="sr-only">Remove {f}</span>
                      </Button>
                    </div>
                  ))}
                  {folders.length >= MAX_PROJECT_FOLDERS ? (
                    <p className="text-xs text-muted-foreground">
                      A project can monitor at most {MAX_PROJECT_FOLDERS} repositories.
                    </p>
                  ) : freeRepos.length === 0 ? (
                    <p className="text-xs text-muted-foreground">
                      Every repository is on a project. Add one in Repos.
                    </p>
                  ) : (
                    <ul className="divide-y rounded-md border">
                      {freeRepos.map(r => (
                        <li key={r}>
                          <button
                            type="button"
                            className="flex w-full items-center gap-2 px-3 py-2 text-left text-sm hover:bg-muted/60"
                            title={r}
                            onClick={() => void saveFolders([...folders, r])}
                          >
                            <FolderPlusIcon className="size-4 shrink-0 text-muted-foreground" />
                            <span className="min-w-0 flex-1 truncate">
                              {r.split(/[/\\]/).filter(Boolean).pop() ?? r}
                            </span>
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              </SettingsSection>
            )}

            {section === 'index' && (
              <SettingsSection title="Enhance" flush>
                <SettingsRow
                  label="Send with Enhance"
                  description="Use this project's context in Enhance."
                  htmlFor="context-on"
                >
                  <SwitchToggle
                    id="context-on"
                    checked={enabled}
                    onCheckedChange={async v => {
                      try {
                        onStore(await setProjectContext(project.id, { enabled: v }));
                        await load();
                      } catch (e) {
                        toast.error(String(e));
                      }
                    }}
                  />
                </SettingsRow>
              </SettingsSection>
            )}

            {section === 'index' && (
              <SettingsSection
                title="Index"
                description="Saved prompts and files. Sync rebuilds it."
              >
                <div className="space-y-3">
                  <div className="space-y-2">
                    <div className="flex items-center justify-between gap-2">
                      {progress ? (
                        <>
                          <span className={cn(settingsBodyTextClass, 'truncate')}>
                            {progress.label}
                          </span>
                          <span className="shrink-0 text-sm tabular-nums text-muted-foreground">
                            {progress.phase === 'scanning'
                              ? '…'
                              : `${progress.done} / ${progress.total}`}
                          </span>
                        </>
                      ) : !hasIndex ? (
                        <>
                          <span className={settingsBodyTextClass}>Not indexed yet</span>
                          <span className="shrink-0 text-sm tabular-nums text-muted-foreground">
                            0 / 0
                          </span>
                        </>
                      ) : (
                        <span
                          className={cn(
                            settingsBodyTextClass,
                            'flex flex-wrap items-center gap-x-1.5 gap-y-1'
                          )}
                        >
                          <span>{promptCount.toLocaleString()} prompts</span>
                          <span>· {changeFileCount.toLocaleString()} change files</span>
                          <span>· {fileCount.toLocaleString()} files</span>
                          {!enabled ? <span>· paused</span> : null}
                        </span>
                      )}
                    </div>
                    <div className="h-2 overflow-hidden rounded-full bg-muted">
                      <div
                        className={`h-full rounded-full bg-primary transition-all ${
                          progress?.pct === null ? 'w-1/3 animate-pulse' : ''
                        }`}
                        style={
                          progress?.pct === null
                            ? undefined
                            : { width: `${progress?.pct ?? (hasIndex ? 100 : 0)}%` }
                        }
                      />
                    </div>
                  </div>

                  <div className="flex flex-nowrap items-center gap-2 overflow-x-auto [&>*]:shrink-0">
                    <DropdownMenu>
                      <DropdownMenuTrigger
                        render={<Button disabled={busy} title="Add folder or files to the index" />}
                      >
                        <PlusIcon />
                        Add
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="start">
                        <DropdownMenuItem onClick={() => void pickFolder()}>
                          <FolderIcon />
                          Folder…
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={() => void pickFiles()}>
                          <FileIcon />
                          Files…
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                    <Button
                      variant="outline"
                      disabled={busy}
                      title="Rebuild the index"
                      onClick={() => void startJob(() => syncContext(project.id), 'Synced')}
                    >
                      <RefreshCwIcon className={busy && progress ? 'animate-spin' : undefined} />
                      Sync
                    </Button>
                    <Button
                      variant="ghost"
                      className="text-destructive hover:text-destructive"
                      disabled={busy}
                      title="Clear the index"
                      onClick={() => setConfirmDelete(true)}
                    >
                      <Trash2Icon />
                      Delete index
                    </Button>
                  </div>

                  {paths.length > 0 && (
                    <ul className="flex max-h-64 flex-col gap-1 overflow-y-auto">
                      {paths.map(p => (
                        <li
                          key={p.path}
                          className="flex items-center gap-2 py-2 text-sm font-normal"
                        >
                          {p.kind === 'folder' ? (
                            <FolderIcon className="size-4 shrink-0 text-muted-foreground" />
                          ) : (
                            <FileIcon className="size-4 shrink-0 text-muted-foreground" />
                          )}
                          <span className="truncate leading-relaxed" title={p.path}>
                            {p.path}
                          </span>
                          <Badge variant="outline" className="ml-auto h-5 shrink-0 text-sm">
                            {(() => {
                              const n = details?.roots.find(r => r.path === p.path)?.files;
                              return n === undefined
                                ? p.kind
                                : `${fmtInt(n)} file${n === 1 ? '' : 's'}`;
                            })()}
                          </Badge>
                          <Button
                            size="icon-sm"
                            variant="ghost"
                            title="Remove from index"
                            disabled={busy}
                            onClick={() =>
                              confirm({
                                title: 'Remove from the index?',
                                description: `${p.path} is no longer searched by IDE agents or Enhance. Nothing on disk is deleted; add it again to index it.`,
                                action: 'Remove',
                                onConfirm: () =>
                                  void startJob(
                                    () => removeContextFiles(project.id, [p.path]),
                                    'Updated'
                                  ),
                              })
                            }
                          >
                            <XIcon />
                            <span className="sr-only">Remove {p.path}</span>
                          </Button>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              </SettingsSection>
            )}

            {section === 'index' && <IndexRepos details={details} git={gitRepos} />}
          </div>
        </div>
      </SidebarInset>
      <AlertDialog open={confirmDeleteProject} onOpenChange={setConfirmDeleteProject}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete project?</AlertDialogTitle>
            <AlertDialogDescription>
              This will permanently delete{' '}
              <span className="font-medium text-foreground">{project.name}</span> and all of its
              prompts. This action cannot be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              variant="destructive"
              onClick={() => {
                setConfirmDeleteProject(false);
                void onDelete(project.id);
              }}
            >
              Delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <AlertDialog
        open={confirmDelete}
        onOpenChange={open => !busy && !open && setConfirmDelete(false)}
      >
        <AlertDialogContent className="data-[size=default]:sm:max-w-md">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete this index?</AlertDialogTitle>
            <AlertDialogDescription>
              Clears indexed prompts and added paths. This cannot be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={busy}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              className="h-9 bg-destructive text-white hover:bg-destructive/90"
              disabled={busy}
              onClick={e => {
                e.preventDefault();
                void (async () => {
                  setBusy(true);
                  try {
                    await removeContextFiles(project.id, [], true);
                    onStore(await getStore());
                    await load();
                    setConfirmDelete(false);
                    toast('Index deleted');
                  } catch (err) {
                    toast.error(String(err));
                  } finally {
                    setBusy(false);
                  }
                })();
              }}
            >
              {busy ? 'Deleting…' : 'Delete index'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SidebarProvider>
  );
}
