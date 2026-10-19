import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import {
  DownloadIcon,
  FileIcon,
  FileTextIcon,
  NotebookPenIcon,
  FolderIcon,
  FolderPlusIcon,
  LayersIcon,
  MonitorSmartphoneIcon,
  PauseIcon,
  PlayIcon,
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
import { Checkbox } from '@/components/ui/checkbox';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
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
import { cn } from '@/lib/utils';
import {
  addContextFiles,
  getContext,
  getStore,
  createNote,
  gitProject,
  indexDetails,
  removeContextFiles,
  projectFolders,
  setProjectFolders,
  setProjectContext,
  syncContext,
  isActive,
  isLocked,
  type GitInfo,
  type IndexDetails,
  type IndexProgress,
  type IndexResult,
  type ProjectContext,
  type Project,
  type SkippedFile,
  type Store,
} from '@/store';
import { NoteEditor } from '@/components/workspace/note-editor';
import { NotesPane } from '@/components/workspace/notes-pane';
import { exportProjectPrompts } from '@/lib/export-prompts';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { MAX_PROJECT_FOLDERS, MAX_PROJECT_NAME_LEN } from '@/components/create-project-dialog';
import { IdeIndexNotice } from '@/components/ide-index-card';
import { IndexRepos } from '@/components/index-details';
import { ProjectDevices } from '@/components/project-devices';
import { fmtInt } from '@/lib/usage';
import {
  SettingsSection,
  settingsBodyTextClass,
  settingsFieldLabelClass,
  settingsPageClass,
} from '@/components/workspace/shared';

const textareaClass =
  'min-h-32 w-full rounded-lg border border-input bg-transparent px-3 py-2 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

/** General actions share one width so Pause, Export, and Delete line up. */
const settingsActionClass = 'w-48 shrink-0';

type ProjectSettingsNavId = 'general' | 'folders' | 'devices' | 'instructions' | 'notes' | 'index';

const PROJECT_SETTINGS_NAV: { id: ProjectSettingsNavId; label: string; icon: LucideIcon }[] = [
  { id: 'general', label: 'General', icon: Settings2Icon },
  { id: 'folders', label: 'Folders', icon: FolderIcon },
  { id: 'devices', label: 'Devices', icon: MonitorSmartphoneIcon },
  { id: 'instructions', label: 'Instructions', icon: FileTextIcon },
  { id: 'notes', label: 'Notes', icon: NotebookPenIcon },
  { id: 'index', label: 'Index', icon: LayersIcon },
];

function ProjectNotes({ projectId }: { projectId: string }) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [title, setTitle] = useState('');
  const [refresh, setRefresh] = useState(0);

  useEffect(() => {
    setSelectedId(null);
    setTitle('');
  }, [projectId]);

  const create = async () => {
    try {
      const note = await createNote(projectId);
      setTitle('');
      setSelectedId(note.id);
      setRefresh(k => k + 1);
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex w-64 min-w-0 shrink-0 flex-col border-r">
        <NotesPane
          projectId={projectId}
          selectedId={selectedId}
          onSelect={setSelectedId}
          onCreate={() => void create()}
          onRenamed={(id, next) => {
            if (id === selectedId) setTitle(next);
          }}
          refreshKey={refresh}
        />
      </div>
      <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background">
        <NoteEditor
          noteId={selectedId}
          title={title}
          onTitle={setTitle}
          onMissing={() => {
            setSelectedId(null);
            setTitle('');
            setRefresh(k => k + 1);
          }}
          onSaved={() => setRefresh(k => k + 1)}
        />
      </div>
    </div>
  );
}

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
  const [draft, setDraft] = useState('');
  const [nameDraft, setNameDraft] = useState(project.name);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<ProgressState | null>(null);
  const [dropping, setDropping] = useState(false);
  const [section, setSection] = useState<ProjectSettingsNavId>('general');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [confirmDeleteProject, setConfirmDeleteProject] = useState(false);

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

  // A team that lists its repositories allows only clones of them as folders.
  const rules = useTeamRules();
  const listed = rules.repos;
  const saveFolders = async (next: string[]) => {
    try {
      onStore(await setProjectFolders(project.id, next));
      toast('Project folders updated');
    } catch (e) {
      toast.error(String(e));
    }
  };
  const verbRef = useRef('Synced');

  const load = useCallback(
    () =>
      getContext(project.id)
        .then(c => {
          setCtx(c);
          setDraft(c.instructions);
        })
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
  const pauseLocked = monitoringOn && !rules.can('pauseProjects');

  const saveInstructions = async () => {
    try {
      onStore(await setProjectContext(project.id, { instructions: draft }));
      await load();
      toast('Instructions saved');
    } catch (e) {
      toast.error(String(e));
    }
  };

  const enabled = ctx?.enabled ?? true;
  const paths = ctx?.paths ?? [];
  const promptCount = ctx?.promptCount ?? 0;
  const changeFileCount = ctx?.changeFileCount ?? 0;
  const fileCount = ctx?.fileCount ?? 0;
  const agentTaskCount = ctx?.agentTaskCount ?? 0;
  const noteCount = ctx?.noteCount ?? 0;
  const hasIndex =
    promptCount > 0 || paths.length > 0 || fileCount > 0 || noteCount > 0 || agentTaskCount > 0;

  return (
    <SidebarProvider
      className={cn(
        'h-full min-h-0 flex-1',
        dropping && 'outline-2 outline-dashed outline-primary'
      )}
      style={{ '--sidebar-width': '14rem' } as React.CSSProperties}
    >
      <Sidebar
        collapsible="none"
        className="border-r"
        role="navigation"
        aria-label="Project settings"
      >
        <SidebarContent>
          <SidebarGroup>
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
        {section === 'notes' ? (
          <ProjectNotes projectId={project.id} />
        ) : (
          <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
            <div className={settingsPageClass}>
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

                  <SettingsSection
                    title="Monitoring"
                    description={
                      monitoringOn
                        ? 'Prompts typed in these folders are saved.'
                        : 'Monitoring is paused. Prompts typed here are not saved until you resume.'
                    }
                  >
                    <Button
                      variant="outline"
                      className={settingsActionClass}
                      disabled={isLocked(project) || pauseLocked}
                      title={pauseLocked ? LOCKED_BY_TEAM : undefined}
                      onClick={() => void onToggleActive(project.id, !monitoringOn)}
                    >
                      {monitoringOn ? <PauseIcon /> : <PlayIcon />}
                      {monitoringOn ? 'Pause monitoring' : 'Resume monitoring'}
                    </Button>
                  </SettingsSection>

                  {rules.can('exportPrompts') && (
                    <SettingsSection
                      title="Export prompts"
                      description="Download the prompts in this project as a file."
                    >
                      <div className="flex flex-wrap gap-2">
                        <Button
                          variant="outline"
                          className={settingsActionClass}
                          onClick={() => exportPrompts('md')}
                        >
                          <DownloadIcon />
                          Markdown (.md)
                        </Button>
                        <Button
                          variant="outline"
                          className={settingsActionClass}
                          onClick={() => exportPrompts('txt')}
                        >
                          <DownloadIcon />
                          Text (.txt)
                        </Button>
                      </div>
                    </SettingsSection>
                  )}

                  {rules.can('deleteProjects') && (
                    <SettingsSection
                      title="Delete project"
                      description="Permanently delete this project and all of its prompts."
                    >
                      <Button
                        variant="destructive"
                        className={settingsActionClass}
                        onClick={() => setConfirmDeleteProject(true)}
                      >
                        <Trash2Icon />
                        Delete project
                      </Button>
                    </SettingsSection>
                  )}
                </>
              )}

              {section === 'folders' && (
                <SettingsSection
                  title="Project folders"
                  description="IDE prompts are saved here only if they were typed in one of these folders."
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
                          onClick={() => saveFolders(folders.filter(x => x !== f))}
                        >
                          <XIcon />
                          <span className="sr-only">Remove {f}</span>
                        </Button>
                      </div>
                    ))}
                    <Button
                      variant="outline"
                      disabled={folders.length >= MAX_PROJECT_FOLDERS}
                      title={
                        folders.length >= MAX_PROJECT_FOLDERS
                          ? `A project can have at most ${MAX_PROJECT_FOLDERS} folders`
                          : 'Add project folder'
                      }
                      onClick={async () => {
                        if (folders.length >= MAX_PROJECT_FOLDERS) return;
                        const picked = await open({
                          directory: true,
                          multiple: true,
                          title: 'Add project folder',
                        });
                        if (!picked) return;
                        const list = Array.isArray(picked) ? picked : [picked];
                        const room = MAX_PROJECT_FOLDERS - folders.length;
                        const next = [
                          ...folders,
                          ...list.filter(p => !folders.includes(p)).slice(0, room),
                        ];
                        await saveFolders(next);
                      }}
                    >
                      <FolderPlusIcon />
                      Add folder ({folders.length}/{MAX_PROJECT_FOLDERS})
                    </Button>
                    {listed && (
                      <p className="text-xs text-muted-foreground">
                        Your team allows only clones of its repositories:{' '}
                        {listed.length ? listed.join(', ') : 'none listed yet'}.
                      </p>
                    )}
                  </div>
                </SettingsSection>
              )}

              {section === 'devices' && <ProjectDevices project={project} onStore={onStore} />}

              {section === 'instructions' && (
                <SettingsSection
                  title="Instructions"
                  description="Standing rules for this project: stack, conventions, and what never to do."
                >
                  <div className="space-y-5">
                    <div className="flex items-start gap-3">
                      <Checkbox
                        id="context-on"
                        checked={enabled}
                        onCheckedChange={async v => {
                          try {
                            onStore(await setProjectContext(project.id, { enabled: v === true }));
                            await load();
                          } catch (e) {
                            toast.error(String(e));
                          }
                        }}
                      />
                      <div className="space-y-1">
                        <Label htmlFor="context-on" className={settingsFieldLabelClass}>
                          Send with Enhance
                        </Label>
                        <p className={settingsBodyTextClass}>
                          Include this project&apos;s context in Enhance. Off pauses it without
                          deleting anything.
                        </p>
                      </div>
                    </div>
                    <textarea
                      className={`${textareaClass} font-normal`}
                      value={draft}
                      placeholder={
                        'e.g. TypeScript strict mode, pnpm not npm, never edit files under generated/.'
                      }
                      onChange={e => setDraft(e.target.value)}
                    />
                    <div className="flex items-center gap-2">
                      <Button disabled={draft === ctx?.instructions} onClick={saveInstructions}>
                        Save instructions
                      </Button>
                      {draft !== ctx?.instructions && (
                        <Button variant="ghost" onClick={() => setDraft(ctx?.instructions ?? '')}>
                          Discard
                        </Button>
                      )}
                    </div>
                  </div>
                </SettingsSection>
              )}

              {section === 'index' && (
                <SettingsSection
                  title="Index"
                  description="Saved prompts, notes, chats, and files. Sync rebuilds it."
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
                            {agentTaskCount > 0 && (
                              <span title="Agent Mode chats folded into this index">
                                · {agentTaskCount.toLocaleString()} chats
                              </span>
                            )}
                            {noteCount > 0 && (
                              <span title="Project notes folded into this index">
                                · {noteCount.toLocaleString()} notes
                              </span>
                            )}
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
                          render={
                            <Button disabled={busy} title="Add folder or files to the index" />
                          }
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
                                void startJob(
                                  () => removeContextFiles(project.id, [p.path]),
                                  'Updated'
                                )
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
        )}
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
              Clears indexed prompts, notes, chats, and added paths. This cannot be undone.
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
