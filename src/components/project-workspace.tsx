import * as React from 'react';
import { createPortal } from 'react-dom';
import { toast } from 'sonner';
import {
  ArrowDownToLineIcon,
  CheckIcon,
  ChevronDownIcon,
  FolderIcon,
  GitBranchIcon,
  GitMergeIcon,
  GitPullRequestIcon,
  FileText,
  LockIcon,
  PlusIcon,
  RefreshCwIcon,
  TextQuoteIcon,
  UploadIcon,
  WaypointsIcon,
} from 'lucide-react';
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
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { FileDiff } from '@/components/diff-sheet';
import { LockedProject } from '@/components/locked-project';
import { UpdateCard } from '@/components/update-card';
import { SetupProgressRing } from '@/components/setup-progress';
import { AppUserMenu, type AppUser } from '@/components/app-user-menu';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import {
  ProjectListPanel,
  ProjectPickerTrigger,
  ResizableToolbarSegment,
  ToolbarSegment,
  ToolbarSegmentCell,
  useToolbarGitSegmentWidths,
  useWorkspaceSidebarWidth,
} from '@/components/project-picker';
import type { View } from '@/components/app-sidebar';
import { AgentModeToolbar } from '@/components/agent-mode-view';
import { AgentChatsPane } from '@/components/workspace/agent-chats-pane';
import { ChangesPane } from '@/components/workspace/changes-pane';
import {
  AgentModePane,
  CommitDetailPane,
  PromptDiffPane,
} from '@/components/workspace/detail-panes';
import { HistoryPane } from '@/components/workspace/history-pane';
import { NoteEditor } from '@/components/workspace/note-editor';
import { NotesPane } from '@/components/workspace/notes-pane';
import { PromptsPane, PromptsToolbar } from '@/components/workspace/prompts-pane';
import { PaneEmpty, type DateSort, type SourceFilter } from '@/components/workspace/shared';
import {
  getChanges,
  gitAction,
  gitBranches,
  gitCommitFileDiff,
  gitFileDiff,
  gitInitExisting,
  gitInfo,
  gitLog,
  githubStatus,
  createNote,
  openUrl,
  projectFolders,
  revertPrompt,
  revertChange,
  suggestCommit,
  type FileChange,
  type GitBranches,
  type GitCommit,
  type GitFileDiffResult,
  type GitHubStatus,
  type GitInfo,
  type Project,
  type Prompt,
  type Store,
} from '@/store';

export type WorkspaceTab = 'changes' | 'history';
/** Git: Changes/History. Agents: chats. Prompts: list + diffs. Notes: Quill. */
export type WorkspaceMode = 'git' | 'agents' | 'prompts' | 'notes';

const BRANCH_PREFIXES = ['feature', 'fix', 'chore', 'dev', 'release', ''] as const;

type Props = {
  project: Project;
  projects: Project[];
  user?: AppUser;
  onView: (v: View) => void;
  onSignOut: () => void | Promise<void>;
  onSelectProject: (id: string) => void;
  onCreateProject: (name: string, folders: string[]) => void;
  onToggleActive: (id: string, active: boolean) => void;
  onDeleteProject: (id: string) => void;
  onRenameProject: (id: string, name: string) => void;
  onOpenContext: (id: string) => void;
  prompts: (Prompt & { project: string })[];
  tab: WorkspaceTab;
  onTab: (t: WorkspaceTab) => void;
  mode: WorkspaceMode;
  onMode: (m: WorkspaceMode) => void;
  query: string;
  onQuery: (q: string) => void;
  sourceFilter: SourceFilter;
  onSourceFilter: (s: SourceFilter) => void;
  dateSort: DateSort;
  onDateSort: (d: DateSort) => void;
  favOnly: boolean;
  onFavOnly: (v: boolean) => void;
  onToggleFavorite: (id: string, favorite: boolean) => void;
  hasOlder: boolean;
  loadingOlder: boolean;
  onLoadOlder: () => void;
  scanning: boolean;
  onRescan: () => void;
  onPromptReverted: () => void;
  /** Over the plan's project cap — Git, Agent, and settings are blocked. */
  locked?: boolean;
  store: Store;
  onResumeOnboarding: () => void;
};

/** GitHub Desktop–style workspace: branch bar, Prompts/Changes, and a full diff. */
export function ProjectWorkspace({
  project,
  projects,
  user,
  onView,
  onSignOut,
  onSelectProject,
  onCreateProject,
  onToggleActive,
  onDeleteProject,
  onRenameProject,
  onOpenContext,
  prompts,
  tab,
  onTab,
  mode,
  onMode,
  query,
  onQuery,
  sourceFilter,
  onSourceFilter,
  dateSort,
  onDateSort,
  favOnly,
  onFavOnly,
  onToggleFavorite,
  hasOlder,
  loadingOlder,
  onLoadOlder,
  scanning,
  onRescan,
  onPromptReverted,
  locked = false,
  store,
  onResumeOnboarding,
}: Props) {
  const folders = React.useMemo(() => projectFolders(project), [project]);
  const [folder, setFolder] = React.useState(folders[0] ?? '');
  const [info, setInfo] = React.useState<GitInfo | null>(null);
  const [branches, setBranches] = React.useState<GitBranches | null>(null);
  const [commits, setCommits] = React.useState<GitCommit[]>([]);
  const [unticked, setUnticked] = React.useState<ReadonlySet<string>>(new Set());
  const [openPath, setOpenPath] = React.useState('');
  const [diff, setDiff] = React.useState<GitFileDiffResult | null>(null);
  const [diffLoading, setDiffLoading] = React.useState(false);
  const [openCommit, setOpenCommit] = React.useState<GitCommit | null>(null);
  const [selectedPrompt, setSelectedPrompt] = React.useState<Prompt | null>(null);
  const [selectedNoteId, setSelectedNoteId] = React.useState<string | null>(null);
  const [noteTitle, setNoteTitle] = React.useState('');
  const [notesRefresh, setNotesRefresh] = React.useState(0);
  const [selectedAgentChatId, setSelectedAgentChatId] = React.useState<string | null>(null);
  const [agentChatsRefresh, setAgentChatsRefresh] = React.useState(0);
  const [agentLiveClearKey, setAgentLiveClearKey] = React.useState(0);
  const [agentShowUsage, setAgentShowUsage] = React.useState(false);
  const [agentShowSettings, setAgentShowSettings] = React.useState(false);
  const [agentToolbarRefreshKey, setAgentToolbarRefreshKey] = React.useState(0);
  const [promptChanges, setPromptChanges] = React.useState<FileChange[]>([]);
  const [promptBusy, setPromptBusy] = React.useState(false);
  const [summary, setSummary] = React.useState('');
  const [description, setDescription] = React.useState('');
  const [busy, setBusy] = React.useState('');
  const [newBranch, setNewBranch] = React.useState<{
    prefix: string;
    name: string;
    from: string;
  } | null>(null);
  const newBranchNameRef = React.useRef<HTMLInputElement>(null);

  // Native text inputs don't scroll on wheel/trackpad; attach a non-passive
  // listener so long branch names can be scrubbed horizontally.
  React.useEffect(() => {
    const el = newBranchNameRef.current;
    if (!el || newBranch === null) return;
    const onWheel = (e: WheelEvent) => {
      if (el.scrollWidth <= el.clientWidth) return;
      const delta = e.deltaX !== 0 ? e.deltaX : e.deltaY;
      if (delta === 0) return;
      e.preventDefault();
      el.scrollLeft += delta;
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [newBranch !== null]);

  const [confirmDiscard, setConfirmDiscard] = React.useState<string[] | null>(null);
  // Branch-menu dialogs (null = closed). Rename/delete any local branch.
  const [rename, setRename] = React.useState<{ from: string; to: string } | null>(null);
  const [mergeFrom, setMergeFrom] = React.useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = React.useState<string | null>(null);
  const [branchCtx, setBranchCtx] = React.useState<{
    name: string;
    x: number;
    y: number;
  } | null>(null);
  const [gh, setGh] = React.useState<GitHubStatus | null>(null);
  const [projectPickerOpen, setProjectPickerOpen] = React.useState(false);

  React.useEffect(() => {
    if (!branchCtx) return;
    const close = () => setBranchCtx(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    window.addEventListener('pointerdown', close);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('pointerdown', close);
      window.removeEventListener('keydown', onKey);
    };
  }, [branchCtx]);
  const { width: sidebarWidth, onResizePointerDown } = useWorkspaceSidebarWidth();
  const {
    branchWidth,
    fetchWidth,
    folderWidth,
    actionWidth,
    onBranchResize,
    onFetchResize,
    onFolderResize,
    onActionResize,
  } = useToolbarGitSegmentWidths();

  const projectPickerProps = {
    projects,
    selectedId: project.id,
    open: projectPickerOpen,
    onOpenChange: setProjectPickerOpen,
    onSelect: onSelectProject,
    onCreate: onCreateProject,
    onToggleActive,
    onDelete: onDeleteProject,
    onRename: onRenameProject,
    onOpenContext,
    sidebarWidthPx: sidebarWidth,
  };

  React.useEffect(() => {
    if (!folders.includes(folder)) setFolder(folders[0] ?? '');
  }, [folders, folder]);

  React.useEffect(() => {
    setSelectedNoteId(null);
    setNoteTitle('');
  }, [project.id]);

  const createAndSelectNote = React.useCallback(async () => {
    try {
      const n = await createNote(project.id);
      setNoteTitle('');
      setSelectedNoteId(n.id);
      setNotesRefresh(k => k + 1);
    } catch (e) {
      toast.error(String(e));
    }
  }, [project.id]);

  React.useEffect(() => {
    githubStatus()
      .then(setGh)
      .catch(() => setGh({ connected: false }));
  }, []);

  React.useEffect(() => {
    setSelectedPrompt(null);
    setSelectedAgentChatId(null);
    setOpenPath('');
    setOpenCommit(null);
    setDiff(null);
    setUnticked(new Set());
    setSummary('');
    setDescription('');
  }, [project.id, folder]);

  React.useEffect(() => {
    if (mode === 'agents') return;
    setAgentShowUsage(false);
    setAgentShowSettings(false);
  }, [mode]);

  React.useEffect(() => {
    setOpenPath('');
    setDiff(null);
  }, [tab]);

  React.useEffect(() => {
    setOpenPath('');
    setDiff(null);
  }, [openCommit?.hash]);

  const refresh = React.useCallback(() => {
    if (!folder) {
      setInfo(null);
      setBranches(null);
      setCommits([]);
      return;
    }
    gitInfo(folder)
      .then(setInfo)
      .catch(() => setInfo(null));
    gitBranches(folder)
      .then(setBranches)
      .catch(() => setBranches(null));
    gitLog(folder, 50)
      .then(setCommits)
      .catch(() => setCommits([]));
  }, [folder]);

  React.useEffect(() => {
    refresh();
    const t = setInterval(refresh, 5000);
    return () => clearInterval(t);
  }, [refresh]);

  React.useEffect(() => {
    if (!folder || !openPath) {
      if (tab !== 'changes' && tab !== 'history') setDiff(null);
      setDiffLoading(false);
      return;
    }
    if (tab === 'changes') {
      let live = true;
      setDiffLoading(true);
      gitFileDiff(folder, openPath)
        .then(d => live && setDiff(d))
        .catch(e => {
          if (live) {
            setDiff(null);
            toast.error(String(e));
          }
        })
        .finally(() => live && setDiffLoading(false));
      return () => {
        live = false;
      };
    }
    if (tab === 'history' && openCommit) {
      let live = true;
      setDiffLoading(true);
      gitCommitFileDiff(folder, openCommit.hash, openPath)
        .then(d => live && setDiff(d))
        .catch(e => {
          if (live) {
            setDiff(null);
            toast.error(String(e));
          }
        })
        .finally(() => live && setDiffLoading(false));
      return () => {
        live = false;
      };
    }
    setDiff(null);
    setDiffLoading(false);
  }, [folder, openPath, openCommit?.hash, tab, info?.changed]);

  const promptId = selectedPrompt?.id;
  React.useEffect(() => {
    if (!promptId) {
      setPromptChanges([]);
      return;
    }
    getChanges(promptId)
      .then(setPromptChanges)
      .catch(() => setPromptChanges([]));
  }, [promptId]);

  const files = info?.files ?? [];
  const staged = files.filter(f => f.staged && !f.untracked);
  const unstaged = files.filter(f => !f.staged || f.untracked);
  const selected = files.map(f => f.path).filter(p => !unticked.has(p));
  const isGithubRemote = /github\.com/i.test(info?.remote ?? '');
  const canPull = !!info?.isRepo && (info.behind ?? 0) > 0 && !!info.upstream;
  // ahead, or a branch that has never been published
  const canPush = !!info?.isRepo && ((info.ahead ?? 0) > 0 || (!!info.branch && !info.upstream));
  const needsGithub = canPush && isGithubRemote && !gh?.connected;

  const run = async (label: string, fn: () => Promise<unknown>, done?: string) => {
    if (busy) return;
    setBusy(label);
    try {
      await fn();
      if (done) toast(done);
      refresh();
      if (label === 'fetch') {
        const next = await gitInfo(folder).catch(() => null);
        const pushable =
          !!next?.isRepo && ((next.ahead ?? 0) > 0 || (!!next.branch && !next.upstream));
        const remoteIsGh = /github\.com/i.test(next?.remote ?? '');
        if (pushable && remoteIsGh && !gh?.connected) {
          toast.message('Connect GitHub to push', {
            description:
              'Open Settings → GitHub and paste a personal access token with repo scope.',
          });
        }
      }
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy('');
    }
  };

  const commit = () =>
    run(
      'commit',
      async () => {
        const message = description.trim()
          ? `${summary.trim()}\n\n${description.trim()}`
          : summary.trim();
        await gitAction(folder, 'commit', { message, paths: selected });
        setSummary('');
        setDescription('');
        setUnticked(new Set());
        setOpenPath('');
      },
      'Committed'
    );

  const generateMessage = () =>
    run('generate', async () => {
      const s = await suggestCommit(folder, selected);
      setSummary(s.summary);
      setDescription(s.description);
      if (s.source === 'prompts') {
        // Show the backend reason: "not connected" or a real failure.
        toast.message(
          s.prompts === 0
            ? 'Wrote the message from the file names'
            : 'Wrote the message from the prompts that changed these files',
          { description: s.error }
        );
      }
    });

  const revertSelectedPrompt = () => {
    if (!promptId) return;
    setPromptBusy(true);
    revertPrompt(promptId)
      .then(res => {
        if (res.reverted.length) toast(`Reverted ${res.reverted.length} file(s)`);
        if (res.skipped.length)
          toast.warning(`Skipped (changed since this prompt): ${res.skipped.join(', ')}`);
        return getChanges(promptId).then(setPromptChanges);
      })
      .then(onPromptReverted)
      .catch(e => toast.error(String(e)))
      .finally(() => setPromptBusy(false));
  };

  const revertPromptFile = (change: FileChange) => {
    if (!promptId) return;
    setPromptBusy(true);
    revertChange(change.id)
      .then(res => {
        if (res.reverted.length) toast(`Reverted ${change.path}`);
        if (res.skipped.length)
          toast.warning(`Skipped ${change.path} - the file changed again since this prompt`);
        return getChanges(promptId).then(setPromptChanges);
      })
      .then(onPromptReverted)
      .catch(e => toast.error(String(e)))
      .finally(() => setPromptBusy(false));
  };

  const branch = info?.branch ?? branches?.current ?? null;
  const isRepo = info?.isRepo === true;
  /** The folder was deleted, moved, or is on a drive that isn't mounted. */
  const folderMissing = info?.missing === true;

  const githubPrUrl = React.useMemo(() => {
    const m = /github\.com[/:]([^/]+)\/(.+?)(?:\.git)?$/i.exec(info?.remote ?? '');
    if (!m || !branch) return null;
    if (branches?.default && branch === branches.default) return null;
    return `https://github.com/${m[1]}/${m[2]}/pull/new/${encodeURIComponent(branch)}`;
  }, [info?.remote, branch, branches?.default]);
  const prUrl = githubPrUrl && info?.upstream ? githubPrUrl : null;

  const createPullRequest = () => {
    if (!githubPrUrl) return;
    if (!info?.upstream) {
      if (needsGithub) {
        toast.message('Connect GitHub to push', {
          description: 'Open Settings → GitHub and paste a personal access token with repo scope.',
        });
        return;
      }
      void run(
        'push',
        async () => {
          await gitAction(folder, 'push');
          await openUrl(githubPrUrl);
        },
        'Opening pull request'
      );
      return;
    }
    openUrl(githubPrUrl).catch(e => toast.error(String(e)));
  };

  const tabBtn = (id: WorkspaceTab, label: string) => (
    <button
      type="button"
      title={label}
      className={
        'relative flex min-w-0 flex-1 items-center justify-center truncate px-1 text-center text-xs transition-colors sm:px-2 sm:text-sm ' +
        (tab === id
          ? 'font-medium text-foreground after:absolute after:inset-x-0.5 after:bottom-0 after:h-0.5 after:bg-primary sm:after:inset-x-1'
          : 'text-muted-foreground hover:text-foreground')
      }
      onClick={() => onTab(id)}
    >
      {label}
    </button>
  );

  return (
    <div className="flex min-h-0 flex-1">
      <ActivityRail mode={mode} onMode={onMode} user={user} onView={onView} onSignOut={onSignOut} />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {/* Top bar: project fixed (sidebar width) · git segments scroll */}
        <div
          className="flex min-w-0 shrink-0 flex-col border-b bg-card sm:min-h-12 sm:flex-row sm:items-stretch"
          style={{ '--workspace-sidebar-width': `${sidebarWidth}px` } as React.CSSProperties}
        >
          <div className="flex min-w-0 shrink-0 items-stretch sm:shrink-0">
            <div className="z-10 w-full min-w-0 shrink-0 border-r bg-card sm:w-[var(--workspace-sidebar-width)] sm:min-w-[var(--workspace-sidebar-width)]">
              <ProjectPickerTrigger {...projectPickerProps} />
            </div>
          </div>

          {/* Mode chrome: git branch/fetch, agent roster, or prompt filters. */}
          <div className="flex min-w-0 flex-1 items-stretch border-t sm:border-t-0">
            {mode === 'git' ? (
              <div className="flex min-w-0 flex-1 items-stretch overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
                {folders.length > 1 && (
                  <ResizableToolbarSegment
                    segmentWidth={folderWidth}
                    onResizePointerDown={onFolderResize}
                    className="hidden sm:block"
                  >
                    <FolderPicker folders={folders} folder={folder} onFolder={setFolder} />
                  </ResizableToolbarSegment>
                )}

                {folders.length > 0 && isRepo ? (
                  <>
                    <ResizableToolbarSegment
                      segmentWidth={branchWidth}
                      onResizePointerDown={onBranchResize}
                    >
                      <DropdownMenu modal={false}>
                        <DropdownMenuTrigger
                          render={
                            <button
                              type="button"
                              className="h-full w-full border-r-0 text-left outline-none transition-colors hover:bg-muted/80"
                            />
                          }
                        >
                          <ToolbarSegment
                            label="Current branch"
                            className="pointer-events-none w-full"
                          >
                            <GitBranchIcon className="size-3.5 shrink-0 opacity-70 sm:size-4" />
                            <span className="min-w-0 flex-1 truncate">
                              {branch ?? 'detached HEAD'}
                            </span>
                            <ChevronDownIcon className="size-3.5 shrink-0 opacity-50 sm:size-4" />
                          </ToolbarSegment>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent
                          align="start"
                          className="max-h-96 w-72 overflow-y-auto"
                        >
                          <DropdownMenuItem
                            onClick={() =>
                              setNewBranch({
                                prefix: 'feature',
                                name: '',
                                from: branches?.default ?? branch ?? '',
                              })
                            }
                          >
                            <PlusIcon />
                            New branch…
                          </DropdownMenuItem>
                          {branch && (branches?.local ?? []).some(b => b.name !== branch) && (
                            <DropdownMenuItem onClick={() => setMergeFrom('')}>
                              <GitMergeIcon />
                              Merge into {branch}…
                            </DropdownMenuItem>
                          )}
                          {githubPrUrl && (
                            <DropdownMenuItem onClick={createPullRequest}>
                              <GitPullRequestIcon />
                              Create Pull Request
                            </DropdownMenuItem>
                          )}
                          <DropdownMenuSeparator />
                          <DropdownMenuGroup>
                            <DropdownMenuLabel>Local branches</DropdownMenuLabel>
                            {(branches?.local ?? []).map(b => (
                              <DropdownMenuItem
                                key={b.name}
                                onClick={() =>
                                  b.name !== branch &&
                                  run(
                                    'checkout',
                                    () => gitAction(folder, 'checkout', { name: b.name }),
                                    `On ${b.name}`
                                  )
                                }
                                onPointerDown={e => {
                                  if (e.button === 2) e.stopPropagation();
                                }}
                                onContextMenu={e => {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  setBranchCtx({ name: b.name, x: e.clientX, y: e.clientY });
                                }}
                              >
                                <GitBranchIcon
                                  className={b.name === branch ? 'opacity-100' : 'opacity-30'}
                                />
                                <span className="truncate">{b.name}</span>
                                <span className="ml-auto shrink-0 text-xs text-muted-foreground">
                                  {b.at}
                                </span>
                              </DropdownMenuItem>
                            ))}
                          </DropdownMenuGroup>
                          {(branches?.remote ?? []).length > 0 && (
                            <>
                              <DropdownMenuSeparator />
                              <DropdownMenuGroup>
                                <DropdownMenuLabel>Remote branches</DropdownMenuLabel>
                                {(branches?.remote ?? []).slice(0, 20).map(b => (
                                  <DropdownMenuItem
                                    key={b.name}
                                    onClick={() =>
                                      run(
                                        'checkout',
                                        () =>
                                          gitAction(folder, 'checkout', {
                                            name: b.name.replace(/^[^/]+\//, ''),
                                          }),
                                        'Branch checked out'
                                      )
                                    }
                                  >
                                    <GitBranchIcon className="opacity-30" />
                                    <span className="truncate">{b.name}</span>
                                  </DropdownMenuItem>
                                ))}
                              </DropdownMenuGroup>
                            </>
                          )}
                        </DropdownMenuContent>
                      </DropdownMenu>
                    </ResizableToolbarSegment>

                    <ResizableToolbarSegment
                      segmentWidth={fetchWidth}
                      onResizePointerDown={onFetchResize}
                    >
                      <ToolbarSegmentCell
                        width="segment"
                        segmentPixelWidth={fetchWidth}
                        disabled={!!busy}
                        title="git fetch --all --prune"
                        onClick={() => run('fetch', () => gitAction(folder, 'fetch'), 'Fetched')}
                      >
                        <ToolbarSegment label="Fetch origin" className="pointer-events-none w-full">
                          <RefreshCwIcon
                            className={`size-3.5 shrink-0 opacity-70 sm:size-4 ${busy === 'fetch' ? 'animate-spin' : ''}`}
                          />
                          <span className="min-w-0 flex-1 truncate max-sm:hidden">
                            Fetch origin
                          </span>
                          <span className="min-w-0 flex-1 truncate sm:hidden">Fetch</span>
                        </ToolbarSegment>
                      </ToolbarSegmentCell>
                    </ResizableToolbarSegment>

                    {canPull && (
                      <ResizableToolbarSegment
                        segmentWidth={fetchWidth}
                        onResizePointerDown={onFetchResize}
                      >
                        <ToolbarSegmentCell
                          width="segment"
                          segmentPixelWidth={fetchWidth}
                          disabled={!!busy}
                          title={`Pull ${info.behind ?? 0} commit(s) from origin`}
                          onClick={() => run('pull', () => gitAction(folder, 'pull'), 'Pulled')}
                        >
                          <ToolbarSegment
                            label="Pull origin"
                            className="pointer-events-none w-full"
                          >
                            <ArrowDownToLineIcon className="size-3.5 shrink-0 opacity-70 sm:size-4" />
                            <span className="truncate">
                              Pull{(info.behind ?? 0) > 0 ? ` · ${info.behind}` : ''}
                            </span>
                          </ToolbarSegment>
                        </ToolbarSegmentCell>
                      </ResizableToolbarSegment>
                    )}

                    {canPush ? (
                      <ResizableToolbarSegment
                        segmentWidth={actionWidth}
                        onResizePointerDown={onActionResize}
                      >
                        <ToolbarSegmentCell
                          width="segment"
                          segmentPixelWidth={actionWidth}
                          disabled={!!busy}
                          title={
                            needsGithub
                              ? 'Connect GitHub in Settings to push'
                              : info?.upstream
                                ? `Push ${info.ahead ?? 0} commit(s)`
                                : 'Publish branch to origin'
                          }
                          onClick={() => {
                            if (needsGithub) {
                              toast.message('Connect GitHub to push', {
                                description:
                                  'Open Settings → GitHub and paste a personal access token with repo scope.',
                              });
                              return;
                            }
                            run(
                              'push',
                              () => gitAction(folder, 'push'),
                              info?.upstream ? 'Pushed' : 'Branch published'
                            );
                          }}
                        >
                          <ToolbarSegment
                            label="Push origin"
                            className="pointer-events-none w-full"
                          >
                            <UploadIcon className="size-3.5 shrink-0 opacity-70 sm:size-4" />
                            <span className="truncate">
                              {needsGithub
                                ? 'Connect'
                                : info?.upstream
                                  ? `Push${(info.ahead ?? 0) > 0 ? ` · ${info.ahead}` : ''}`
                                  : 'Publish'}
                            </span>
                          </ToolbarSegment>
                        </ToolbarSegmentCell>
                      </ResizableToolbarSegment>
                    ) : prUrl ? (
                      <ResizableToolbarSegment
                        segmentWidth={actionWidth}
                        onResizePointerDown={onActionResize}
                      >
                        <ToolbarSegmentCell
                          width="segment"
                          segmentPixelWidth={actionWidth}
                          disabled={!!busy}
                          title={`Open a pull request for ${branch} on GitHub`}
                          onClick={createPullRequest}
                        >
                          <ToolbarSegment
                            label="Pull request"
                            className="pointer-events-none w-full min-w-0"
                          >
                            <GitPullRequestIcon className="size-3.5 shrink-0 opacity-70 sm:size-4" />
                            <span className="min-w-0 flex-1 truncate max-sm:hidden">
                              Create Pull Request
                            </span>
                            <span className="min-w-0 flex-1 truncate sm:hidden">Create PR</span>
                          </ToolbarSegment>
                        </ToolbarSegmentCell>
                      </ResizableToolbarSegment>
                    ) : null}
                  </>
                ) : folders.length > 0 && info && !isRepo ? (
                  <ToolbarSegmentCell width="segment" className="text-muted-foreground">
                    <ToolbarSegment label="Repository" className="pointer-events-none w-full">
                      {/* A missing folder also reports "not a repository" —
                          saying so would send the user looking for the wrong thing. */}
                      <span
                        className={`truncate text-xs sm:text-sm${folderMissing ? ' text-destructive' : ''}`}
                        title={folderMissing ? folder : undefined}
                      >
                        {folderMissing ? 'Folder is missing' : 'Not a git repository'}
                      </span>
                    </ToolbarSegment>
                  </ToolbarSegmentCell>
                ) : null}
              </div>
            ) : mode === 'agents' && !locked ? (
              <AgentModeToolbar
                projectId={project.id}
                showUsage={agentShowUsage}
                showSettings={agentShowSettings}
                onToggleUsage={() => {
                  setAgentShowUsage(v => !v);
                  setAgentShowSettings(false);
                }}
                onToggleSettings={() => {
                  setAgentShowSettings(v => !v);
                  setAgentShowUsage(false);
                }}
                onRefresh={() => setAgentToolbarRefreshKey(n => n + 1)}
              />
            ) : mode === 'prompts' && !locked ? (
              <PromptsToolbar
                sourceFilter={sourceFilter}
                onSourceFilter={onSourceFilter}
                dateSort={dateSort}
                onDateSort={onDateSort}
                favOnly={favOnly}
                onFavOnly={onFavOnly}
                scanning={scanning}
                onRescan={onRescan}
              />
            ) : null}
            <div className="ml-auto flex shrink-0 items-center px-3 empty:hidden">
              <SetupProgressRing store={store} onResume={onResumeOnboarding} />
            </div>
          </div>
        </div>

        {/* Sidebar stays mounted when locked so the project list isn't covered. */}
        <div className="flex min-h-0 flex-1">
          {/* Left column - drag right edge to resize (280–380px on sm+) */}
          <div
            className={
              'relative z-10 flex w-full min-w-0 shrink-0 flex-col overflow-hidden border-r bg-card ' +
              'max-sm:w-full sm:w-[var(--workspace-sidebar-width)] sm:max-w-[var(--workspace-sidebar-width)] sm:min-w-[var(--workspace-sidebar-width)]'
            }
            style={{ '--workspace-sidebar-width': `${sidebarWidth}px` } as React.CSSProperties}
          >
            {projectPickerOpen ? (
              <ProjectListPanel {...projectPickerProps} />
            ) : locked && mode !== 'notes' ? (
              <div className="flex min-h-0 flex-1 flex-col">
                {/* Mobile: full locked message lives in the only visible column */}
                <div className="min-h-0 flex-1 sm:hidden">
                  <LockedProject project={project} onDelete={onDeleteProject} />
                </div>
                <div className="hidden min-h-0 flex-1 flex-col items-center justify-center gap-3 p-6 text-center sm:flex">
                  <LockIcon className="size-5 text-destructive" />
                  <p className="text-sm text-muted-foreground text-balance">
                    This project is locked. Pick another from the list above.
                  </p>
                  <Button size="sm" variant="outline" onClick={() => setProjectPickerOpen(true)}>
                    Switch project
                  </Button>
                </div>
              </div>
            ) : mode === 'agents' ? (
              <AgentChatsPane
                projectId={project.id}
                selectedId={selectedAgentChatId}
                onSelect={setSelectedAgentChatId}
                refreshKey={agentChatsRefresh}
                onLiveCleared={() => setAgentLiveClearKey(n => n + 1)}
              />
            ) : mode === 'notes' ? (
              <NotesPane
                projectId={project.id}
                selectedId={selectedNoteId}
                onSelect={setSelectedNoteId}
                onCreate={() => void createAndSelectNote()}
                onRenamed={(id, title) => {
                  if (id === selectedNoteId) setNoteTitle(title);
                }}
                refreshKey={notesRefresh}
              />
            ) : mode === 'prompts' ? (
              <PromptsPane
                prompts={prompts}
                selectedId={selectedPrompt?.id ?? ''}
                onSelect={setSelectedPrompt}
                query={query}
                onQuery={onQuery}
                dateSort={dateSort}
                onToggleFavorite={onToggleFavorite}
                hasOlder={hasOlder}
                loadingOlder={loadingOlder}
                onLoadOlder={onLoadOlder}
              />
            ) : (
              <>
                <div className="flex h-11 shrink-0 flex-nowrap items-stretch border-b bg-card">
                  {tabBtn('changes', `Changes${files.length ? ` (${files.length})` : ''}`)}
                  {tabBtn('history', `History${commits.length ? ` (${commits.length})` : ''}`)}
                </div>
                <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
                  {tab === 'changes' ? (
                    <ChangesPane
                      files={files}
                      staged={staged}
                      unstaged={unstaged}
                      selected={selected}
                      unticked={unticked}
                      setUnticked={setUnticked}
                      openPath={openPath}
                      onOpenPath={setOpenPath}
                      summary={summary}
                      onSummary={setSummary}
                      description={description}
                      onDescription={setDescription}
                      branch={branch}
                      busy={busy}
                      onCommit={commit}
                      onGenerate={generateMessage}
                      onDiscard={() => setConfirmDiscard(selected)}
                      stashes={info?.stashes ?? 0}
                      onStash={() =>
                        run('stash', () => gitAction(folder, 'stash'), 'Changes stashed')
                      }
                      onStashPop={() =>
                        run('stash-pop', () => gitAction(folder, 'stash-pop'), 'Stash restored')
                      }
                      isRepo={isRepo}
                      hasFolder={folders.length > 0}
                      onInitRepo={() =>
                        run('init', () => gitInitExisting(folder), 'Repository initialized')
                      }
                      missing={folderMissing}
                      folder={folder}
                      onManageFolders={() => onOpenContext(project.id)}
                    />
                  ) : (
                    <HistoryPane
                      commits={commits}
                      openHash={openCommit?.hash ?? ''}
                      onSelect={setOpenCommit}
                    />
                  )}
                </div>
              </>
            )}
            <UpdateCard />
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label="Resize sidebar"
              title="Drag to resize sidebar"
              className="absolute top-0 -right-1 z-20 hidden h-full w-2 cursor-col-resize touch-none sm:block hover:bg-primary/25 active:bg-primary/40"
              onPointerDown={onResizePointerDown}
            />
          </div>

          {/* Right: locked notice, agent pipeline, prompts, or git detail */}
          <div className="hidden min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background sm:flex">
            {locked && mode !== 'notes' ? (
              <LockedProject project={project} onDelete={onDeleteProject} />
            ) : mode === 'notes' ? (
              <NoteEditor
                noteId={selectedNoteId}
                title={noteTitle}
                onTitle={setNoteTitle}
                onMissing={() => {
                  setSelectedNoteId(null);
                  setNoteTitle('');
                  setNotesRefresh(k => k + 1);
                }}
                onSaved={() => setNotesRefresh(k => k + 1)}
              />
            ) : mode === 'agents' ? (
              <AgentModePane
                projectId={project.id}
                projectName={project.name}
                folder={folder || folders[0] || ''}
                selectedChatId={selectedAgentChatId}
                onSelectChat={setSelectedAgentChatId}
                onContextChanged={() => setAgentChatsRefresh(n => n + 1)}
                liveClearKey={agentLiveClearKey}
                showUsage={agentShowUsage}
                showSettings={agentShowSettings}
                toolbarRefreshKey={agentToolbarRefreshKey}
              />
            ) : mode === 'prompts' ? (
              <PromptDiffPane
                prompt={selectedPrompt}
                changes={promptChanges}
                busy={promptBusy}
                onCopy={() =>
                  selectedPrompt &&
                  navigator.clipboard
                    .writeText(selectedPrompt.text)
                    .then(() => toast('Copied to clipboard'))
                    .catch(() => {})
                }
                onRevert={revertSelectedPrompt}
                onDiscardFile={revertPromptFile}
              />
            ) : tab === 'changes' ? (
              diff ? (
                <div className="min-h-0 flex-1 overflow-y-auto bg-diff-canvas">
                  <FileDiff change={diff} />
                </div>
              ) : (
                // Tab bar (h-11) + select-all toolbar (h-9) so the title shares a row
                // with the sidebar's "No local changes".
                <div className="mt-11">
                  <div className="h-9" aria-hidden />
                  <PaneEmpty
                    title={files.length === 0 ? 'No local changes' : 'No file selected'}
                    description={
                      files.length === 0
                        ? 'There are no uncommitted changes in this repository.'
                        : 'Select a file to see what changed since the last commit.'
                    }
                  />
                </div>
              )
            ) : openCommit && openPath ? (
              <div className="flex min-h-0 flex-1 flex-col bg-diff-canvas">
                <div className="flex shrink-0 items-center gap-2 border-b bg-diff-panel px-3 py-2.5">
                  <Button
                    variant="ghost"
                    size="sm"
                    className="h-8 shrink-0 px-2 text-sm font-normal"
                    onClick={() => {
                      setOpenPath('');
                      setDiff(null);
                    }}
                  >
                    ← {openCommit.short}
                  </Button>
                  <span className="min-w-0 truncate text-sm font-normal leading-relaxed text-muted-foreground">
                    {openPath}
                  </span>
                </div>
                <div className="min-h-0 flex-1 overflow-y-auto">
                  {diff ? (
                    <FileDiff change={diff} />
                  ) : diffLoading ? (
                    <p className="px-4 pt-4 text-sm text-muted-foreground">Loading diff…</p>
                  ) : (
                    <p className="px-4 pt-4 text-sm text-muted-foreground">
                      Could not load changes for this file.
                    </p>
                  )}
                </div>
              </div>
            ) : (
              <CommitDetailPane
                commit={openCommit}
                openPath={openPath}
                onOpenPath={setOpenPath}
                hasCommits={commits.length > 0}
              />
            )}
          </div>
        </div>

        <AlertDialog open={newBranch !== null} onOpenChange={o => !o && setNewBranch(null)}>
          <AlertDialogContent className="data-[size=default]:sm:max-w-md">
            <AlertDialogHeader>
              <AlertDialogTitle>New branch</AlertDialogTitle>
              <AlertDialogDescription>
                Branch off {newBranch?.from || 'the current branch'}, commit your work, push, open a
                pull request.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <div className="flex flex-col gap-2">
              <div className="flex items-center gap-2">
                <DropdownMenu>
                  <DropdownMenuTrigger
                    render={
                      <Button
                        variant="outline"
                        className="h-9 shrink-0 gap-1.5 px-2.5 text-sm font-normal"
                        aria-label="Branch prefix"
                      />
                    }
                  >
                    {newBranch?.prefix ? `${newBranch.prefix}/` : 'no prefix'}
                    <ChevronDownIcon className="size-3.5 shrink-0 opacity-50" />
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="start" className="w-44">
                    {BRANCH_PREFIXES.map(p => {
                      const label = p ? `${p}/` : 'no prefix';
                      const selected = (newBranch?.prefix ?? '') === p;
                      return (
                        <DropdownMenuItem
                          key={p || 'none'}
                          className="flex items-center justify-between"
                          onClick={() => setNewBranch(b => b && { ...b, prefix: p })}
                        >
                          <span>{label}</span>
                          {selected ? <CheckIcon className="size-3.5 shrink-0" /> : null}
                        </DropdownMenuItem>
                      );
                    })}
                  </DropdownMenuContent>
                </DropdownMenu>
                <DropdownMenu>
                  <DropdownMenuTrigger
                    render={
                      <Button
                        variant="outline"
                        className="h-9 min-w-0 flex-1 justify-between gap-1.5 px-2.5 text-sm font-normal"
                        aria-label="Based on"
                      />
                    }
                  >
                    <span className="truncate">{newBranch?.from || 'Based on'}</span>
                    <ChevronDownIcon className="size-3.5 shrink-0 opacity-50" />
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="start" className="max-h-72 w-56 overflow-y-auto">
                    {(branches?.local ?? []).map(b => {
                      const selected = newBranch?.from === b.name;
                      return (
                        <DropdownMenuItem
                          key={b.name}
                          className="flex items-center justify-between"
                          onClick={() => setNewBranch(nb => nb && { ...nb, from: b.name })}
                        >
                          <span className="truncate">{b.name}</span>
                          {selected ? <CheckIcon className="size-3.5 shrink-0" /> : null}
                        </DropdownMenuItem>
                      );
                    })}
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
              <Input
                ref={newBranchNameRef}
                autoFocus
                className="h-9 w-full"
                placeholder="branch-name"
                value={newBranch?.name ?? ''}
                onChange={e => {
                  const el = e.currentTarget;
                  const atEnd = (el.selectionStart ?? el.value.length) >= el.value.length;
                  setNewBranch(b => b && { ...b, name: el.value });
                  // Controlled updates reset scroll; keep the caret end in view.
                  if (atEnd) {
                    requestAnimationFrame(() => {
                      const input = newBranchNameRef.current;
                      if (input) input.scrollLeft = input.scrollWidth;
                    });
                  }
                }}
              />
            </div>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                disabled={!newBranch?.name.trim()}
                onClick={() => {
                  const b = newBranch;
                  setNewBranch(null);
                  if (!b?.name.trim()) return;
                  const name = b.prefix ? `${b.prefix}/${b.name.trim()}` : b.name.trim();
                  run(
                    'branch',
                    () => gitAction(folder, 'branch', { name, from: b.from }),
                    `Created and switched to ${name}`
                  );
                }}
              >
                Create branch
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={rename !== null} onOpenChange={o => !o && setRename(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Rename branch</AlertDialogTitle>
              <AlertDialogDescription>
                Rename {rename?.from} locally. If it was already published, the remote branch keeps
                the old name.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <Input
              autoFocus
              className="h-9"
              placeholder="new-branch-name"
              value={rename?.to ?? ''}
              onChange={e => setRename(r => r && { ...r, to: e.target.value })}
            />
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                disabled={!rename?.to.trim() || rename.to.trim() === rename.from}
                onClick={() => {
                  const next = rename?.to.trim();
                  const from = rename?.from;
                  setRename(null);
                  if (!next || !from) return;
                  run(
                    'rename',
                    () => gitAction(folder, 'rename-branch', { name: next, from }),
                    `Renamed to ${next}`
                  );
                }}
              >
                Rename
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={mergeFrom !== null} onOpenChange={o => !o && setMergeFrom(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Merge into {branch}</AlertDialogTitle>
              <AlertDialogDescription>
                Bring another branch's commits into {branch}. Conflicts, if any, appear in the
                Changes tab to resolve and commit.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <Button
                    variant="outline"
                    className="h-9 w-full justify-between gap-1.5 px-2.5 text-sm font-normal"
                    aria-label="Branch to merge"
                  />
                }
              >
                <span className="truncate">{mergeFrom || 'Select a branch…'}</span>
                <ChevronDownIcon className="size-3.5 shrink-0 opacity-50" />
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" className="max-h-72 overflow-y-auto">
                {(branches?.local ?? [])
                  .filter(b => b.name !== branch)
                  .map(b => {
                    const selected = mergeFrom === b.name;
                    return (
                      <DropdownMenuItem
                        key={b.name}
                        className="flex items-center justify-between"
                        onClick={() => setMergeFrom(b.name)}
                      >
                        <span className="truncate">{b.name}</span>
                        {selected ? <CheckIcon className="size-3.5 shrink-0" /> : null}
                      </DropdownMenuItem>
                    );
                  })}
              </DropdownMenuContent>
            </DropdownMenu>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                disabled={!mergeFrom}
                onClick={() => {
                  const name = mergeFrom;
                  setMergeFrom(null);
                  if (!name) return;
                  run(
                    'merge',
                    () => gitAction(folder, 'merge', { name }),
                    `Merged ${name} into ${branch}`
                  );
                }}
              >
                <GitMergeIcon />
                Merge
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={deleteTarget !== null} onOpenChange={o => !o && setDeleteTarget(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Delete {deleteTarget}?</AlertDialogTitle>
              <AlertDialogDescription>
                The local branch is deleted, unmerged commits included - this cannot be undone.
                {deleteTarget && deleteTarget === branch
                  ? ` You'll be switched to ${branches?.default ?? 'the default branch'} first.`
                  : ''}{' '}
                A published copy on GitHub is not touched.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                variant="destructive"
                onClick={() => {
                  const name = deleteTarget;
                  setDeleteTarget(null);
                  if (!name) return;
                  run(
                    'delete-branch',
                    () => gitAction(folder, 'delete-branch', { name }),
                    `Deleted ${name}`
                  );
                }}
              >
                Delete branch
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog
          open={confirmDiscard !== null}
          onOpenChange={o => !o && setConfirmDiscard(null)}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Discard {confirmDiscard?.length} file(s)?</AlertDialogTitle>
              <AlertDialogDescription>
                Their uncommitted changes are thrown away and untracked files are deleted. This
                cannot be undone.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                variant="destructive"
                onClick={() => {
                  const paths = confirmDiscard ?? [];
                  setConfirmDiscard(null);
                  setOpenPath('');
                  run(
                    'discard',
                    () => gitAction(folder, 'discard', { paths }),
                    `Discarded ${paths.length} file(s)`
                  );
                }}
              >
                Discard changes
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
        {branchCtx
          ? createPortal(
              <div
                role="menu"
                className="fixed z-[100] min-w-44 rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-foreground/10"
                style={{
                  left: Math.min(branchCtx.x, window.innerWidth - 180),
                  top: Math.min(branchCtx.y, window.innerHeight - 140),
                }}
                onPointerDown={e => e.stopPropagation()}
              >
                <button
                  type="button"
                  role="menuitem"
                  className="flex w-full cursor-default items-center rounded-md px-1.5 py-1 text-left text-sm outline-hidden hover:bg-accent hover:text-accent-foreground"
                  onClick={() => {
                    const name = branchCtx.name;
                    setBranchCtx(null);
                    setRename({ from: name, to: name });
                  }}
                >
                  Rename…
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="flex w-full cursor-default items-center rounded-md px-1.5 py-1 text-left text-sm outline-hidden hover:bg-accent hover:text-accent-foreground"
                  onClick={() => {
                    const name = branchCtx.name;
                    setBranchCtx(null);
                    navigator.clipboard
                      .writeText(name)
                      .then(() => toast('Copied to clipboard'))
                      .catch(() => toast.error('Could not copy'));
                  }}
                >
                  Copy Branch Name
                </button>
                <div className="-mx-1 my-1 h-px bg-border" />
                <button
                  type="button"
                  role="menuitem"
                  className="flex w-full cursor-default items-center rounded-md px-1.5 py-1 text-left text-sm text-destructive outline-hidden hover:bg-destructive/10 hover:text-destructive"
                  onClick={() => {
                    const name = branchCtx.name;
                    setBranchCtx(null);
                    setDeleteTarget(name);
                  }}
                >
                  Delete…
                </button>
              </div>,
              document.body
            )
          : null}
      </div>
    </div>
  );
}

/** Far-left icon rail: Git, Agent, Prompts, Notes; account at the bottom. */
function ActivityRail({
  mode,
  onMode,
  user,
  onView,
  onSignOut,
}: {
  mode: WorkspaceMode;
  onMode: (m: WorkspaceMode) => void;
  user?: AppUser;
  onView: (v: View) => void;
  onSignOut: () => void | Promise<void>;
}) {
  const item = (id: WorkspaceMode, label: string, icon: React.ReactNode) => {
    const active = mode === id;
    return (
      <Tooltip key={id}>
        <TooltipTrigger
          render={
            <button
              type="button"
              aria-label={label}
              aria-pressed={active}
              className={
                'flex size-9 items-center justify-center rounded-md transition-colors [&_svg]:size-5 [&_svg]:shrink-0 ' +
                (active
                  ? 'bg-primary text-primary-foreground'
                  : 'text-muted-foreground hover:bg-muted hover:text-foreground')
              }
              onClick={() => onMode(id)}
            />
          }
        >
          {icon}
        </TooltipTrigger>
        <TooltipContent side="right">{label}</TooltipContent>
      </Tooltip>
    );
  };
  return (
    <nav
      aria-label="Workspace"
      className="flex w-12 shrink-0 flex-col items-center gap-1 border-r bg-card py-2"
    >
      {item('git', 'Git', <GitBranchIcon />)}
      {item('agents', 'Agent', <WaypointsIcon />)}
      {item('prompts', 'Prompts', <TextQuoteIcon />)}
      {item('notes', 'Notes', <FileText />)}
      <div className="mt-auto flex justify-center">
        <AppUserMenu user={user} onView={onView} onSignOut={onSignOut} side="right" align="end" />
      </div>
    </nav>
  );
}

function folderBasename(path: string) {
  return path.split(/[/\\]/).pop() || path;
}

function FolderPicker({
  folders,
  folder,
  onFolder,
}: {
  folders: string[];
  folder: string;
  onFolder: (f: string) => void;
}) {
  if (folders.length === 0) {
    return (
      <div className="flex h-full w-full items-center px-2 sm:px-3">
        <ToolbarSegment label="Folder" className="pointer-events-none w-full min-w-0">
          <span className="min-w-0 flex-1 truncate text-muted-foreground">No folders linked</span>
        </ToolbarSegment>
      </div>
    );
  }

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <button
            type="button"
            className="h-full w-full border-r-0 text-left outline-none transition-colors hover:bg-muted/80"
          />
        }
      >
        <ToolbarSegment label="Folder" className="pointer-events-none w-full min-w-0">
          <FolderIcon className="size-3.5 shrink-0 opacity-70 sm:size-4" />
          <span className="min-w-0 flex-1 truncate" title={folder}>
            {folderBasename(folder)}
          </span>
          <ChevronDownIcon className="size-3.5 shrink-0 opacity-50 sm:size-4" />
        </ToolbarSegment>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="max-h-96 w-72 overflow-y-auto">
        <DropdownMenuGroup>
          <DropdownMenuLabel>Project folders</DropdownMenuLabel>
          {folders.map(f => (
            <DropdownMenuItem key={f} onClick={() => f !== folder && onFolder(f)}>
              <FolderIcon className={f === folder ? 'opacity-100' : 'opacity-30'} />
              <span className="truncate">{folderBasename(f)}</span>
              {folderBasename(f) !== f ? (
                <span
                  className="ml-auto max-w-40 shrink-0 truncate text-xs text-muted-foreground"
                  title={f}
                >
                  {f}
                </span>
              ) : null}
            </DropdownMenuItem>
          ))}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
