import * as React from 'react';
import { toast } from 'sonner';
import {
  ArrowDownToLineIcon,
  CheckIcon,
  ChevronDownIcon,
  FolderIcon,
  GitBranchIcon,
  GitMergeIcon,
  GitPullRequestIcon,
  LockIcon,
  PencilIcon,
  PlusIcon,
  RefreshCwIcon,
  Trash2Icon,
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
import { AppUserMenu, type AppUser } from '@/components/app-user-menu';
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
import { AgentChatsPane } from '@/components/workspace/agent-chats-pane';
import { ChangesPane } from '@/components/workspace/changes-pane';
import {
  AgentModePane,
  CommitDetailPane,
  PromptDiffPane,
} from '@/components/workspace/detail-panes';
import { HistoryPane } from '@/components/workspace/history-pane';
import { PromptsPane } from '@/components/workspace/prompts-pane';
import { type DateSort, type SourceFilter } from '@/components/workspace/shared';
import {
  getChanges,
  gitAction,
  gitBranches,
  gitCommitFileDiff,
  gitFileDiff,
  gitInfo,
  gitLog,
  githubStatus,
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
} from '@/store';

export type WorkspaceTab = 'prompts' | 'changes' | 'history';
/** Git mode: Prompts / Changes / History + diffs. Agents mode: saved chats + pipeline. */
export type WorkspaceMode = 'git' | 'agents';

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
  /** Over the plan's project cap - Git mode, Agent mode and its settings are all blocked. */
  locked?: boolean;
};

/** GitHub Desktop–style workspace: branch bar, Prompts/Changes tabs in the
 *  center, full diff on the right. Replaces the separate repository panel. */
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
  const [selectedAgentChatId, setSelectedAgentChatId] = React.useState<string | null>(null);
  const [agentChatsRefresh, setAgentChatsRefresh] = React.useState(0);
  const [agentLiveClearKey, setAgentLiveClearKey] = React.useState(0);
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
  // branch-menu dialogs: null / false = closed
  const [renameTo, setRenameTo] = React.useState<string | null>(null);
  const [mergeFrom, setMergeFrom] = React.useState<string | null>(null);
  const [confirmDeleteBranch, setConfirmDeleteBranch] = React.useState(false);
  const [gh, setGh] = React.useState<GitHubStatus | null>(null);
  const [projectPickerOpen, setProjectPickerOpen] = React.useState(false);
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
    githubStatus()
      .then(setGh)
      .catch(() => setGh({ connected: false }));
  }, []);

  // drop selection when switching projects or folders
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
        // Could be "not connected" (the user disconnected it) or a real
        // failure - the backend's reason is the honest thing to show.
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

  // GitHub Desktop's Create Pull Request: a published feature branch on a
  // GitHub remote gets a button that opens the PR form in the browser.
  const prUrl = React.useMemo(() => {
    const m = /github\.com[/:]([^/]+)\/(.+?)(?:\.git)?$/i.exec(info?.remote ?? '');
    if (!m || !branch || !info?.upstream) return null;
    if (branches?.default && branch === branches.default) return null;
    return `https://github.com/${m[1]}/${m[2]}/pull/new/${encodeURIComponent(branch)}`;
  }, [info?.remote, info?.upstream, branch, branches?.default]);

  const tabBtn = (id: WorkspaceTab, label: string) => (
    <button
      type="button"
      title={label}
      className={
        'relative min-w-0 flex-1 truncate px-1 py-2.5 text-center text-xs transition-colors sm:px-2 sm:text-sm ' +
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
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Top bar: project fixed (sidebar width) · git segments scroll · user pinned */}
      <div
        className="flex min-w-0 shrink-0 flex-col border-b bg-card sm:min-h-12 sm:flex-row sm:items-stretch"
        style={{ '--workspace-sidebar-width': `${sidebarWidth}px` } as React.CSSProperties}
      >
        {/* Project - always fixed, width matches sidebar below */}
        <div className="flex min-w-0 shrink-0 items-stretch sm:shrink-0">
          <div className="z-10 w-full min-w-0 shrink-0 border-r bg-card sm:w-[var(--workspace-sidebar-width)] sm:min-w-[var(--workspace-sidebar-width)]">
            <ProjectPickerTrigger {...projectPickerProps} />
          </div>
          <div className="ml-auto flex shrink-0 items-center gap-2 border-l bg-card px-2 py-2 sm:hidden">
            <ModeSwitcher mode={mode} onMode={onMode} />
            <AppUserMenu user={user} onView={onView} onSignOut={onSignOut} />
          </div>
        </div>

        {/* Git actions - scroll horizontally; user pinned on sm+.
            Hidden entirely for a locked project: it isn't monitored, so branch
            state and commit actions would be acting on data we stopped tracking. */}
        <div className="flex min-w-0 flex-1 items-stretch border-t sm:border-t-0">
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
                  <DropdownMenu>
                    <DropdownMenuTrigger
                      render={
                        <button
                          type="button"
                          className="h-full w-full border-r-0 text-left outline-none transition-colors hover:bg-muted/80"
                        />
                      }
                    >
                      <ToolbarSegment label="Current branch" className="pointer-events-none w-full">
                        <GitBranchIcon className="size-3.5 shrink-0 opacity-70 sm:size-4" />
                        <span className="min-w-0 flex-1 truncate">{branch ?? 'detached HEAD'}</span>
                        <ChevronDownIcon className="size-3.5 shrink-0 opacity-50 sm:size-4" />
                      </ToolbarSegment>
                    </DropdownMenuTrigger>
                    <DropdownMenuContent align="start" className="max-h-96 w-72 overflow-y-auto">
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
                      {branch && (
                        <>
                          <DropdownMenuItem onClick={() => setRenameTo(branch)}>
                            <PencilIcon />
                            Rename {branch}…
                          </DropdownMenuItem>
                          {(branches?.local ?? []).some(b => b.name !== branch) && (
                            <DropdownMenuItem onClick={() => setMergeFrom('')}>
                              <GitMergeIcon />
                              Merge into {branch}…
                            </DropdownMenuItem>
                          )}
                          <DropdownMenuItem
                            variant="destructive"
                            onClick={() => setConfirmDeleteBranch(true)}
                          >
                            <Trash2Icon />
                            Delete {branch}…
                          </DropdownMenuItem>
                        </>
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
                      <span className="min-w-0 flex-1 truncate max-sm:hidden">Fetch origin</span>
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
                      <ToolbarSegment label="Pull origin" className="pointer-events-none w-full">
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
                      <ToolbarSegment label="Push origin" className="pointer-events-none w-full">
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
                      onClick={() => openUrl(prUrl).catch(e => toast.error(String(e)))}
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
                  <span className="truncate text-xs sm:text-sm">Not a git repository</span>
                </ToolbarSegment>
              </ToolbarSegmentCell>
            ) : null}
          </div>

          <div className="sticky right-0 z-10 hidden shrink-0 items-center gap-2 border-l bg-card px-2 py-2 shadow-[-6px_0_10px_-6px_rgba(0,0,0,0.35)] sm:flex">
            <ModeSwitcher mode={mode} onMode={onMode} />
            <AppUserMenu user={user} onView={onView} onSignOut={onSignOut} />
          </div>
        </div>
      </div>

      {/* Sidebar stays mounted when locked so the project list isn't covered. */}
      <div className="flex min-h-0 flex-1">
        {/* Left column - drag right edge to resize (280–380px on sm+) */}
        <div
          className={
            'relative z-10 flex w-full min-w-0 shrink-0 flex-col border-r bg-card ' +
            'max-sm:w-full sm:w-[var(--workspace-sidebar-width)] sm:min-w-[var(--workspace-sidebar-width)]'
          }
          style={{ '--workspace-sidebar-width': `${sidebarWidth}px` } as React.CSSProperties}
        >
          {projectPickerOpen ? (
            <ProjectListPanel {...projectPickerProps} />
          ) : locked ? (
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
          ) : (
            <>
              <div className="flex shrink-0 flex-nowrap items-stretch border-b bg-card">
                {tabBtn('prompts', `Prompts${prompts.length ? ` (${prompts.length})` : ''}`)}
                {tabBtn('changes', `Changes${files.length ? ` (${files.length})` : ''}`)}
                {tabBtn('history', `History${commits.length ? ` (${commits.length})` : ''}`)}
              </div>
              <div className="flex min-h-0 flex-1 flex-col">
                {tab === 'prompts' ? (
                  <PromptsPane
                    prompts={prompts}
                    selectedId={selectedPrompt?.id ?? ''}
                    onSelect={setSelectedPrompt}
                    query={query}
                    onQuery={onQuery}
                    sourceFilter={sourceFilter}
                    onSourceFilter={onSourceFilter}
                    dateSort={dateSort}
                    onDateSort={onDateSort}
                    favOnly={favOnly}
                    onFavOnly={onFavOnly}
                    onToggleFavorite={onToggleFavorite}
                    hasOlder={hasOlder}
                    loadingOlder={loadingOlder}
                    onLoadOlder={onLoadOlder}
                    scanning={scanning}
                    onRescan={onRescan}
                  />
                ) : tab === 'changes' ? (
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
          <div
            role="separator"
            aria-orientation="vertical"
            aria-label="Resize sidebar"
            title="Drag to resize sidebar"
            className="absolute top-0 -right-1 z-20 hidden h-full w-2 cursor-col-resize touch-none sm:block hover:bg-primary/25 active:bg-primary/40"
            onPointerDown={onResizePointerDown}
          />
        </div>

        {/* Right: locked notice, agent pipeline, or git detail */}
        <div className="hidden min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background sm:flex">
          {locked ? (
            <LockedProject project={project} onDelete={onDeleteProject} />
          ) : mode === 'agents' ? (
            <AgentModePane
              projectId={project.id}
              projectName={project.name}
              folder={folder || folders[0] || ''}
              selectedChatId={selectedAgentChatId}
              onSelectChat={setSelectedAgentChatId}
              onContextChanged={() => setAgentChatsRefresh(n => n + 1)}
              liveClearKey={agentLiveClearKey}
            />
          ) : tab === 'prompts' ? (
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
              <div className="flex flex-1 items-center justify-center p-12">
                <p className="text-sm text-muted-foreground">
                  {files.length === 0
                    ? 'No local changes - the working tree is clean.'
                    : 'Select a file to see what changed since the last commit.'}
                </p>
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
            <CommitDetailPane commit={openCommit} openPath={openPath} onOpenPath={setOpenPath} />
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
                // Controlled updates reset scroll; keep the caret end in view while typing.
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

      <AlertDialog open={renameTo !== null} onOpenChange={o => !o && setRenameTo(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Rename branch</AlertDialogTitle>
            <AlertDialogDescription>
              Rename {branch} locally. If it was already published, the remote branch keeps the old
              name.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <Input
            autoFocus
            className="h-9"
            placeholder="new-branch-name"
            value={renameTo ?? ''}
            onChange={e => setRenameTo(e.target.value)}
          />
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              disabled={!renameTo?.trim() || renameTo.trim() === branch}
              onClick={() => {
                const name = renameTo?.trim();
                setRenameTo(null);
                if (!name) return;
                run(
                  'rename',
                  () => gitAction(folder, 'rename-branch', { name }),
                  `Renamed to ${name}`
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
              Bring another branch's commits into {branch}. Conflicts, if any, appear in the Changes
              tab to resolve and commit.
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

      <AlertDialog open={confirmDeleteBranch} onOpenChange={setConfirmDeleteBranch}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete {branch}?</AlertDialogTitle>
            <AlertDialogDescription>
              The local branch is deleted, unmerged commits included - this cannot be undone. You'll
              be switched to {branches?.default ?? 'the default branch'} first. A published copy on
              GitHub is not touched.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              variant="destructive"
              onClick={() => {
                setConfirmDeleteBranch(false);
                if (!branch) return;
                run(
                  'delete-branch',
                  () => gitAction(folder, 'delete-branch', { name: branch }),
                  `Deleted ${branch}`
                );
              }}
            >
              Delete branch
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog open={confirmDiscard !== null} onOpenChange={o => !o && setConfirmDiscard(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Discard {confirmDiscard?.length} file(s)?</AlertDialogTitle>
            <AlertDialogDescription>
              Their uncommitted changes are thrown away and untracked files are deleted. This cannot
              be undone.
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
    </div>
  );
}

/** The top action button: flips the detail area between Git and Agent Mode.
 *  Only the right pane re-renders - the sidebar keeps its width and content. */
function ModeSwitcher({
  mode,
  onMode,
}: {
  mode: WorkspaceMode;
  onMode: (m: WorkspaceMode) => void;
}) {
  const seg = (id: WorkspaceMode, label: string, icon: React.ReactNode) => (
    <button
      type="button"
      title={
        id === 'git' ? 'Git view: diffs, commits, history' : 'Agent Mode: multi-agent pipeline'
      }
      aria-pressed={mode === id}
      className={
        'flex items-center gap-1.5 rounded-md px-2 py-1 text-xs transition-colors sm:text-sm ' +
        (mode === id
          ? 'bg-primary text-primary-foreground'
          : 'text-muted-foreground hover:text-foreground')
      }
      onClick={() => onMode(id)}
    >
      {icon}
      {label}
    </button>
  );
  return (
    <div className="flex shrink-0 items-center gap-0.5 rounded-lg border bg-background p-0.5">
      {seg('git', 'Git', <GitBranchIcon className="size-3.5" />)}
      {seg('agents', 'Agents', <WaypointsIcon className="size-3.5" />)}
    </div>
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
