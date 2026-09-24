import { useCallback, useEffect, useRef, useState } from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import {
  FileIcon,
  FileTextIcon,
  FolderIcon,
  FolderPlusIcon,
  LayersIcon,
  PlusIcon,
  RefreshCwIcon,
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
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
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
  gitProject,
  removeContextFiles,
  projectFolders,
  setProjectFolders,
  setProjectContext,
  syncContext,
  syncIdeContext,
  type GitProject,
  type IndexProgress,
  type IndexResult,
  type ProjectContext,
  type Project,
  type SkippedFile,
  type Store,
} from '@/store';
import { MAX_PROJECT_FOLDERS } from '@/components/nav-main';
import {
  settingsBodyTextClass,
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsFieldLabelClass,
  settingsPageClass,
} from '@/components/workspace/shared';

const textareaClass =
  'min-h-32 w-full rounded-lg border border-input bg-transparent px-3 py-2 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

type ProjectSettingsNavId = 'folders' | 'instructions' | 'index';

const PROJECT_SETTINGS_NAV: { id: ProjectSettingsNavId; label: string; icon: LucideIcon }[] = [
  { id: 'folders', label: 'Folders', icon: FolderIcon },
  { id: 'instructions', label: 'Instructions', icon: FileTextIcon },
  { id: 'index', label: 'Index', icon: LayersIcon },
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
}: {
  project: Project;
  onStore: (s: Store) => void;
}) {
  const [ctx, setCtx] = useState<ProjectContext | null>(null);
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<ProgressState | null>(null);
  const [dropping, setDropping] = useState(false);
  const [section, setSection] = useState<ProjectSettingsNavId>('folders');
  const [confirmDelete, setConfirmDelete] = useState(false);

  // Folders are the routing key: save to the backend, not local state.
  const folders = projectFolders(project);

  // Which folders are gone from disk. A project keeps watching a folder that
  // disappears - it may be an unmounted drive - so this page is where the user
  // finds out which one and decides whether to drop it.
  const [missing, setMissing] = useState<ReadonlySet<string>>(new Set());
  useEffect(() => {
    let live = true;
    gitProject(project.id)
      .then(
        (g: GitProject) =>
          live && setMissing(new Set(g.repos.filter(r => r.missing).map(r => r.folder)))
      )
      .catch(() => live && setMissing(new Set()));
    return () => {
      live = false;
    };
  }, [project.id, JSON.stringify(folders)]);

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
    setSection('folders');
  }, [project.id]);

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
  const repoFiles = ctx?.repoFiles ?? false;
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
      <SidebarInset className="min-h-0 overflow-y-auto overscroll-none">
        <div className={settingsPageClass}>
          {section === 'folders' && (
            <Card>
              <CardHeader className="border-b">
                <CardTitle className={settingsCardTitleClass}>Project folders</CardTitle>
                <CardDescription className={settingsCardDescriptionClass}>
                  IDE prompts are saved here only if they were typed in one of these folders.
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 pt-(--card-spacing)">
                {folders.map(f => (
                  <div
                    key={f}
                    className="flex items-center gap-2 rounded-lg border bg-card px-3 py-2"
                  >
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
              </CardContent>
            </Card>
          )}

          {section === 'instructions' && (
            <Card>
              <CardHeader className="border-b">
                <CardTitle className={settingsCardTitleClass}>Instructions</CardTitle>
                <CardDescription className={settingsCardDescriptionClass}>
                  Standing rules for this project: stack, conventions, and what never to do.
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-5 pt-(--card-spacing)">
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
                      Include this project&apos;s context in Enhance. Off pauses it without deleting
                      anything.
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
              </CardContent>
            </Card>
          )}

          {section === 'index' && (
            <Card>
              <CardHeader className="border-b">
                <CardTitle className={settingsCardTitleClass}>Index</CardTitle>
                <CardDescription className={settingsCardDescriptionClass}>
                  Indexes saved prompts, notes, chats, project files, and paths you add, across
                  every folder of the project. Agent Mode and the OpenPrompt MCP server read it
                  directly. Sync rebuilds it; Delete index clears it.
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 pt-(--card-spacing)">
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
                    title={
                      repoFiles
                        ? 'Rebuild the index and write OpenPrompt.context.mdc into the project folders'
                        : 'Rebuild the index'
                    }
                    onClick={() => void startJob(() => syncContext(project.id), 'Synced')}
                  >
                    <RefreshCwIcon className={busy && progress ? 'animate-spin' : undefined} />
                    Sync
                  </Button>
                  <Button
                    variant="ghost"
                    className="text-destructive hover:text-destructive"
                    disabled={busy}
                    title="Clear the index and remove OpenPrompt.context.mdc from the project folders"
                    onClick={() => setConfirmDelete(true)}
                  >
                    <Trash2Icon />
                    Delete index
                  </Button>
                </div>

                <div className="flex items-start gap-3 pt-2">
                  <Checkbox
                    id="repo-files"
                    checked={repoFiles}
                    disabled={!ctx || busy}
                    onCheckedChange={async v => {
                      const on = v === true;
                      try {
                        onStore(await setProjectContext(project.id, { repoFiles: on }));
                        await syncIdeContext(project.id, on);
                        toast(
                          on
                            ? 'Context file written into the project folders'
                            : 'Context file removed from the project folders'
                        );
                      } catch (e) {
                        toast.error(String(e));
                      }
                      await load();
                    }}
                  />
                  <div className="space-y-1">
                    <Label htmlFor="repo-files" className={settingsFieldLabelClass}>
                      Also write the context file into the project folders
                    </Label>
                    <p className={settingsBodyTextClass}>
                      <code className="rounded bg-muted px-1 py-0.5 text-sm">
                        .openprompt/OpenPrompt.context.mdc
                      </code>
                      , with a pointer to it in AGENTS.md, CLAUDE.md and a Cursor rule, so IDE
                      agents load it at the start of every chat.{' '}
                      {ctx?.ideIndex
                        ? 'Only needed for IDEs without the OpenPrompt MCP server (Settings → Agents), which serves the same context without touching your repos.'
                        : 'Your IDEs have no OpenPrompt MCP server (Settings → Agents), so this is how their agents get the context.'}
                    </p>
                  </div>
                </div>

                {paths.length > 0 && (
                  <ul className="flex max-h-64 flex-col gap-1 overflow-y-auto">
                    {paths.map(p => (
                      <li
                        key={p.path}
                        className="flex items-center gap-2 rounded-lg border bg-card px-3 py-2 text-sm font-normal"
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
                          {p.kind}
                        </Badge>
                        <Button
                          size="icon-sm"
                          variant="ghost"
                          title="Remove from index"
                          disabled={busy}
                          onClick={() =>
                            void startJob(() => removeContextFiles(project.id, [p.path]), 'Updated')
                          }
                        >
                          <XIcon />
                          <span className="sr-only">Remove {p.path}</span>
                        </Button>
                      </li>
                    ))}
                  </ul>
                )}
              </CardContent>
            </Card>
          )}
        </div>
      </SidebarInset>
      <AlertDialog
        open={confirmDelete}
        onOpenChange={open => !busy && !open && setConfirmDelete(false)}
      >
        <AlertDialogContent className="data-[size=default]:sm:max-w-md">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete this index?</AlertDialogTitle>
            <AlertDialogDescription>
              Clears indexed prompts, notes, chats, and added paths, and removes{' '}
              <code className="rounded bg-muted px-1 py-0.5 text-sm">OpenPrompt.context.mdc</code>{' '}
              from the project folders. This cannot be undone.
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
