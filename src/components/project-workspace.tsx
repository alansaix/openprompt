import * as React from 'react';
import { toast } from 'sonner';
import { StickToBottom, useStickToBottomContext } from 'use-stick-to-bottom';
import {
  ArrowDownIcon,
  ArrowUpIcon,
  BookMarkedIcon,
  BookOpenIcon,
  BugIcon,
  ChartColumnIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  GitBranchIcon,
  RadarIcon,
  SendIcon,
  GitMergeIcon,
  GitPullRequestIcon,
  FilterIcon,
  FolderGit2Icon,
  FolderIcon,
  InboxIcon,
  LayersIcon,
  MoreHorizontalIcon,
  PlusIcon,
  RefreshCwIcon,
  StarIcon,
  Trash2Icon,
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
import { useConfirm } from '@/components/confirm-dialog';
import { BugReportDialog } from '@/components/bug-report-dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { FileDiff } from '@/components/diff-sheet';
import { NotchCard } from '@/components/notch-card';
import { UpdateCard } from '@/components/update-card';
import { SetupProgressRing } from '@/components/setup-progress';
import { AppUserMenu } from '@/components/app-user-menu';
import {
  ProjectListPanel,
  ProjectPickerTrigger,
  ResizableCell,
  ResizableToolbarSegment,
  ToolbarSegment,
  ToolbarSegmentCell,
  topBarCellClass,
  COLLAPSED_NAV_WIDTH,
  useToolbarGitSegmentWidths,
  useWorkspaceSidebarWidth,
  useGitFilesWidth,
} from '@/components/project-picker';
import type { GuideTab } from '@/lib/guide-steps';
import { BusyBar, runJob, useJob } from '@/lib/jobs';
import { useDraft } from '@/lib/use-draft';
import { cn } from '@/lib/utils';
import type { View } from '@/components/app-sidebar';
import { CaptureCard } from '@/components/workspace/capture-card';
import { CAPTURES_PANE_NAME, groupCaptures } from '@/components/workspace/capture-sessions';
import { ChangesPane } from '@/components/workspace/changes-pane';
import { CommitDetailPane, PromptDiffPane } from '@/components/workspace/detail-panes';
import { HistoryPane } from '@/components/workspace/history-pane';
import {
  ActionMenu,
  branchEntries,
  commitEntries,
  fileEntries,
  githubRepoUrl,
  menuAtElement,
  projectFolderEntries,
  useEditors,
  type MenuAt,
  sep,
  type MenuEntry,
} from '@/components/workspace/git-actions';
import { MonitoringList, MonitoringMenu, useMonitoring } from '@/components/workspace/monitoring';
import { BatchesPane } from '@/components/workspace/batches-pane';
import { UsagePane } from '@/components/workspace/usage-pane';
import { ProjectSkills } from '@/components/project-skills';
import { IdeIndexNotice } from '@/components/ide-index-card';
import { useGithubConnect } from '@/lib/use-github';
import { DEMO } from '@/lib/demo';
import {
  SORT_LABELS,
  SORT_OPTIONS,
  sourceFilterLabel,
  SOURCE_OPTIONS,
} from '@/components/workspace/prompts-pane';
import {
  PaneEmpty,
  SourceLogo,
  settingsPageClass,
  sidebarItemClass,
  sourceMeta,
  type DateSort,
  type SourceFilter,
} from '@/components/workspace/shared';
import {
  getChanges,
  getSkills,
  gitAction,
  gitBranches,
  gitCompare,
  gitCommitFileDiff,
  gitFileDiff,
  gitInitExisting,
  gitInfo,
  gitLog,
  deletePrompts,
  isActive,
  openUrl,
  pitCheckout,
  pitStatus,
  projectOfRepo,
  revertPrompt,
  revertChange,
  suggestCommit,
  windowOnScreen,
  type FileChange,
  type GitBranches,
  type GitCommit,
  type GitCompare,
  type GitFile,
  type GitFileDiffResult,
  type GitInfo,
  type Project,
  type Prompt,
  type Store,
  type PitPrompt,
  type PitBatch,
  type PitStatus,
  type UsagePrompt,
} from '@/store';

export type WorkspaceTab = 'changes' | 'history';
/** The sidebar's two sides: repositories, worked in with git, and projects, which monitor them. */
export type WorkspaceSide = 'repos' | 'projects';

/** File diffs kept for instant re-open. */
const DIFF_CACHE_SIZE = 40;
/** Hover this long on a file row before its diff is fetched ahead of the click. */
const DIFF_HOVER_DELAY_MS = 80;

const BRANCH_PREFIXES = ['', 'feature', 'fix', 'chore', 'dev', 'release'] as const;

/** Working-tree summary for the repository menu — not the file list. */
type RepoMenuStatus = {
  folder: string;
  changed: number;
  conflicted: number;
  missing: boolean;
};

type Props = {
  /** The open project. An empty id when there is none yet. */
  project: Project;
  projects: Project[];
  side: WorkspaceSide;
  onSide: (s: WorkspaceSide) => void;
  /** Every repository on the list, by folder. Git works in any of them, in a project or not. */
  repos: string[];
  onAddRepo: () => void;
  onRemoveRepo: (folder: string) => void;
  /** Have a project monitor this repository. */
  onAddToProject: (folder: string, projectId: string) => void;
  /** Start a project, with this repository in it when one is given. */
  onNewProject: (folder?: string) => void;
  onView: (v: View) => void;
  /** Opens Settings on the section where capture is switched. */
  onOpenCaptureSettings: () => void;
  onSelectProject: (id: string) => void;
  onOpenContext: (id: string) => void;
  prompts: (Prompt & { project: string })[];
  /** Unfiltered - the thread's count and its delete go by these, whatever the View filter hides. */
  allPrompts: (Prompt & { project: string })[];
  tab: WorkspaceTab;
  onTab: (t: WorkspaceTab) => void;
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
  store: Store;
  onResumeOnboarding: () => void;
  /** The tab the welcome guide is on, if it is on one. */
  guideTab?: GuideTab;
};

/** GitHub Desktop–style workspace: branch bar, Prompts/Changes, and a full diff. */
export function ProjectWorkspace({
  project,
  projects,
  side,
  onSide,
  repos,
  onAddRepo,
  onRemoveRepo,
  onAddToProject,
  onNewProject,
  onView,
  onOpenCaptureSettings,
  onSelectProject,
  onOpenContext,
  prompts,
  allPrompts,
  tab,
  onTab,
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
  store,
  onResumeOnboarding,
  guideTab,
}: Props) {
  // Git works on the repository list, not on a project's folders.
  const folders = repos;
  const reposSide = side === 'repos';
  const hasProject = project.id !== '';
  const [folder, setFolder] = React.useState(folders[0] ?? '');
  /** The repository open now, for a git answer that arrives after another was picked. */
  const folderRef = React.useRef(folder);
  folderRef.current = folder;
  const [info, setInfo] = React.useState<GitInfo | null>(null);
  const [repoStatuses, setRepoStatuses] = React.useState<RepoMenuStatus[]>([]);
  const repoStatusGen = React.useRef(0);
  const [branches, setBranches] = React.useState<GitBranches | null>(null);
  const [commits, setCommits] = React.useState<GitCommit[]>([]);
  const [unticked, setUnticked] = React.useState<ReadonlySet<string>>(new Set());
  const [openPath, setOpenPath] = React.useState('');
  const [diff, setDiff] = React.useState<GitFileDiffResult | null>(null);
  const [diffLoading, setDiffLoading] = React.useState(false);
  const [openCommit, setOpenCommit] = React.useState<GitCommit | null>(null);
  const [selectedPrompt, setSelectedPrompt] = React.useState<Prompt | null>(null);
  const [promptChanges, setPromptChanges] = React.useState<FileChange[]>([]);
  const [promptBusy, setPromptBusy] = React.useState(false);
  // Kept across tab switches, per project folder.
  const [summary, setSummary] = useDraft(`commit-summary:repo:${folder}`);
  const [description, setDescription] = useDraft(`commit-body:repo:${folder}`);
  // Git commands run outside the workspace, so a push or pull goes on when
  // you open Settings or another tab; `busy` is what runs for this folder.
  const busy = useJob(`git:${folder}`);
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
  const [confirmDialog, confirm] = useConfirm();
  // Branch-menu dialogs (null = closed). Rename/delete any local branch.
  const [rename, setRename] = React.useState<{ from: string; to: string } | null>(null);
  const [mergeFrom, setMergeFrom] = React.useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = React.useState<string | null>(null);
  // The one item-actions menu (file / folder / branch / commit) that can be open.
  const [menu, setMenu] = React.useState<{ at: MenuAt; entries: MenuEntry[] } | null>(null);
  const openMenu = (at: MenuAt, entries: MenuEntry[]) => setMenu({ at, entries });
  const closeMenu = React.useCallback(() => setMenu(null), []);
  const editorRows = useEditors();
  // Commit-menu dialogs.
  const [resetTarget, setResetTarget] = React.useState<{
    sha: string;
    mode: 'soft' | 'mixed' | 'hard';
  } | null>(null);
  const [tagTarget, setTagTarget] = React.useState<{
    sha: string;
    name: string;
    message: string;
  } | null>(null);
  const [cherry, setCherry] = React.useState<{ sha: string; branch: string } | null>(null);
  const [rebaseOnto, setRebaseOnto] = React.useState<string | null>(null);
  const [compare, setCompare] = React.useState<GitCompare | 'loading' | null>(null);
  /** The commit form rewrites HEAD instead of adding a commit. */
  const [amend, setAmend] = React.useState(false);
  /** GitHub, for push and fetch here and the Repos side's Connect prompt. */
  const ghConnect = useGithubConnect();
  const gh = ghConnect.status;
  const [projectPickerOpen, setProjectPickerOpen] = React.useState(false);
  /** The top bar's slot the Batches pane puts its Fetch, Push and Refresh in. */
  const [batchesBar, setBatchesBar] = React.useState<HTMLDivElement | null>(null);
  /** …and the one the Usage pane puts its batch tabs in. */
  const [usageBar, setUsageBar] = React.useState<HTMLDivElement | null>(null);

  const [navOpen, setNavOpen] = React.useState(() => {
    try {
      return localStorage.getItem('openprompt.navSidebarOpen') !== '0';
    } catch {
      return true;
    }
  });
  React.useEffect(() => {
    try {
      localStorage.setItem('openprompt.navSidebarOpen', navOpen ? '1' : '0');
    } catch {
      /* ignore */
    }
  }, [navOpen]);
  const { width: sidebarWidth, onResizePointerDown } = useWorkspaceSidebarWidth();
  const [bugReportOpen, setBugReportOpen] = React.useState(false);
  const navWidth = navOpen ? sidebarWidth : COLLAPSED_NAV_WIDTH;
  const { width: gitFilesWidth, onResizePointerDown: onGitFilesResize } =
    useGitFilesWidth(navWidth);
  const { fetchWidth, actionWidth, onFetchResize, onActionResize } = useToolbarGitSegmentWidths();

  const projectPickerProps = {
    projects,
    selectedId: project.id,
    open: projectPickerOpen,
    onOpenChange: setProjectPickerOpen,
    onSelect: onSelectProject,
    onNew: () => onNewProject(),
    onOpenContext,
    sidebarWidthPx: sidebarWidth,
  };

  React.useEffect(() => {
    if (!folders.includes(folder)) setFolder(folders[0] ?? '');
  }, [folders, folder]);

  React.useEffect(() => {
    setSelectedPrompt(null);
    setOpenPath('');
    setOpenCommit(null);
    setDiff(null);
    setUnticked(new Set());
  }, [project.id, folder]);

  /** Which pane fills the main column. The sidebar buttons switch between them. */
  const [pane, setPane] = React.useState<'captures' | 'usage' | 'batches' | 'skills' | 'prompt'>(
    'captures'
  );
  // The Repos side is Git. The Projects side is what the open project monitors.
  const gitOpen = reposSide;
  const capturesOpen = !reposSide && pane === 'captures';
  const usageOpen = !reposSide && pane === 'usage';
  const batchesOpen = !reposSide && pane === 'batches';
  const skillsOpen = !reposSide && pane === 'skills';
  const promptOpen = !reposSide && pane === 'prompt';
  /** Skills switched on, for the Skills tab's count; the pane reports each change. */
  const [skillsOn, setSkillsOn] = React.useState(0);
  React.useEffect(() => {
    // The site's demo answers commands from a fixed file that has no skills.
    if (DEMO || !hasProject) return;
    let live = true;
    getSkills(project.id)
      .then(s => live && setSkillsOn(s.filter(x => x.enabled).length))
      .catch(() => live && setSkillsOn(0));
    return () => {
      live = false;
    };
  }, [project.id, hasProject]);
  /** Where the prompt pane's Back goes: Captures, or the Usage tab it was opened from. */
  const [promptFrom, setPromptFrom] = React.useState<'captures' | 'usage' | 'batches'>('captures');
  // Switching project or folder drops the open prompt; go back rather than show nothing.
  React.useEffect(() => {
    if (pane === 'prompt' && !selectedPrompt) setPane(promptFrom);
  }, [pane, selectedPrompt, promptFrom]);
  // The welcome guide describes a tab with that tab open behind it.
  React.useEffect(() => {
    if (!guideTab) return;
    onSide(guideTab === 'git' ? 'repos' : 'projects');
    if (guideTab !== 'git') setPane(guideTab);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only when the guide moves
  }, [guideTab]);
  const openPromptFromUsage = React.useCallback(
    (u: UsagePrompt, promptFolder: string | null) => {
      // The loaded prompt carries the whole text; the report only its opening.
      const loaded = allPrompts.find(p => p.id === u.id);
      setSelectedPrompt(
        loaded ?? {
          id: u.id,
          text: u.text,
          source: u.source,
          model: u.model,
          at: u.at,
          changes: u.files.length,
          revertedChanges: u.files.filter(f => f[4]).length,
          folder: promptFolder ?? undefined,
        }
      );
      setPromptFrom('usage');
      setPane('prompt');
    },
    [allPrompts]
  );
  const openPromptFromBatch = React.useCallback(
    (p: PitPrompt) => {
      // The loaded prompt carries the whole text; a batch's row only its opening.
      setSelectedPrompt(
        allPrompts.find(a => a.id === p.id) ?? {
          id: p.id,
          text: p.text,
          source: p.source,
          model: p.model,
          at: p.at,
          changes: p.files,
        }
      );
      setPromptFrom('batches');
      setPane('prompt');
    },
    [allPrompts]
  );

  React.useEffect(() => {
    setOpenPath('');
    setDiff(null);
  }, [tab]);

  React.useEffect(() => {
    setOpenPath('');
    setDiff(null);
  }, [openCommit?.hash]);

  const folderKey = folders.join('\0');
  const loadRepoStatuses = React.useCallback(() => {
    const list = folderKey.split('\0').filter(Boolean);
    if (list.length < 2) return;
    const ticket = ++repoStatusGen.current;
    // One status per repository on the list, whichever project it is in.
    Promise.all(list.map(f => gitInfo(f).catch(() => null)))
      .then(infos => {
        if (ticket !== repoStatusGen.current) return;
        setRepoStatuses(
          infos.flatMap(r =>
            r
              ? [
                  {
                    folder: r.folder,
                    changed: r.isRepo ? r.changed : 0,
                    conflicted: r.conflicted ?? 0,
                    missing: r.missing === true,
                  },
                ]
              : []
          )
        );
      })
      .catch(() => {});
  }, [folderKey]);

  const refresh = React.useCallback(() => {
    // A push or fetch can end after another repository was picked: its state
    // must not be shown as that one's.
    const current = () => folderRef.current === folder;
    if (!current()) return;
    if (!folder) {
      setInfo(null);
      setBranches(null);
      setCommits([]);
      return;
    }
    gitInfo(folder)
      .then(i => current() && setInfo(i))
      .catch(() => current() && setInfo(null));
    gitBranches(folder)
      .then(b => current() && setBranches(b))
      .catch(() => current() && setBranches(null));
    gitLog(folder, 50)
      .then(c => current() && setCommits(c))
      .catch(() => current() && setCommits([]));
  }, [folder]);

  React.useEffect(() => {
    // Git status is a handful of console programs. Running them on Captures
    // or Usage flashed those windows and turned the pointer into the
    // busy cursor. The Git tab is the one that shows this.
    if (!gitOpen) return;
    refresh();
    const t = setInterval(() => void windowOnScreen().then(on => on && refresh()), 5000);
    return () => clearInterval(t);
  }, [refresh, gitOpen]);

  // Other repositories' change counts. The open one follows `info` on the
  // faster git refresh; this fills the menu, and opening it asks again.
  React.useEffect(() => {
    if (!gitOpen) return;
    loadRepoStatuses();
  }, [gitOpen, loadRepoStatuses]);

  // Diffs already fetched, so a click paints at once. A commit's never changes;
  // a working-tree one is shown from here and then refreshed.
  const diffCache = React.useRef(new Map<string, GitFileDiffResult>());
  const diffInflight = React.useRef(new Map<string, Promise<GitFileDiffResult>>());
  const diffKey = (commit: string | null, path: string) => `${folder}\0${commit ?? ''}\0${path}`;
  const loadDiff = React.useCallback(
    (commit: string | null, path: string) => {
      const key = `${folder}\0${commit ?? ''}\0${path}`;
      const pending = diffInflight.current.get(key);
      if (pending) return pending;
      const p = (commit ? gitCommitFileDiff(folder, commit, path) : gitFileDiff(folder, path))
        .then(d => {
          const cache = diffCache.current;
          cache.delete(key);
          cache.set(key, d);
          // Oldest first in a Map; keep the last few dozen files.
          while (cache.size > DIFF_CACHE_SIZE) cache.delete(cache.keys().next().value!);
          return d;
        })
        .finally(() => diffInflight.current.delete(key));
      diffInflight.current.set(key, p);
      return p;
    },
    [folder]
  );
  // Hovering a row starts its fetch, so the click usually finds it ready.
  const hoverTimer = React.useRef<number | undefined>(undefined);
  const prefetchDiff = React.useCallback(
    (commit: string | null, path: string) => {
      window.clearTimeout(hoverTimer.current);
      if (!folder || diffCache.current.has(`${folder}\0${commit ?? ''}\0${path}`)) return;
      hoverTimer.current = window.setTimeout(
        () => void loadDiff(commit, path).catch(() => {}),
        DIFF_HOVER_DELAY_MS
      );
    },
    [folder, loadDiff]
  );
  React.useEffect(() => () => window.clearTimeout(hoverTimer.current), []);

  React.useEffect(() => {
    if (!folder || !openPath) {
      if (tab !== 'changes' && tab !== 'history') setDiff(null);
      setDiffLoading(false);
      return;
    }
    const commit = tab === 'history' ? (openCommit?.hash ?? null) : null;
    if (tab !== 'changes' && !commit) {
      setDiff(null);
      setDiffLoading(false);
      return;
    }
    const cached = diffCache.current.get(diffKey(commit, openPath));
    // The row highlight paints first; the diff follows without blocking it.
    if (cached) React.startTransition(() => setDiff(cached));
    setDiffLoading(!cached);
    if (cached && commit) return;
    let live = true;
    loadDiff(commit, openPath)
      .then(d => {
        if (live) React.startTransition(() => setDiff(d));
      })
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
  }, [folder, openPath, openCommit?.hash, tab, info?.changed, loadDiff]);

  const promptId = selectedPrompt?.id;
  // The open prompt as the store has it now. Opened while its turn was still
  // running, it had no rows yet; reload when its rows are added, reverted, or
  // made final, not only when another prompt is picked.
  const livePrompt = allPrompts.find(p => p.id === promptId);
  const liveChanges = livePrompt?.changes;
  const liveReverted = livePrompt?.revertedChanges;
  const liveSealed = livePrompt?.sealed;
  React.useEffect(() => {
    if (!promptId) {
      setPromptChanges([]);
      return;
    }
    let live = true;
    getChanges(promptId)
      .then(cs => live && setPromptChanges(cs))
      .catch(() => live && setPromptChanges([]));
    // A slower answer for the prompt opened before must not replace this one.
    return () => {
      live = false;
    };
  }, [promptId, liveChanges, liveReverted, liveSealed]);

  /** The one standing IDE capture thread (none before the first capture). */
  const captureSessions = React.useMemo(() => groupCaptures(allPrompts), [allPrompts]);
  const [confirmCaptureDelete, setConfirmCaptureDelete] = React.useState<string | null>(null);
  const activeSession = captureSessions[0] ?? null;
  const captureCount = activeSession?.items.length ?? 0;
  // What is watching this project; the newest capture's time refreshes its counts.
  const monitoring = useMonitoring(project.id, `${captureCount}:${activeSession?.at ?? 0}`);
  /** A tool picked in the sidebar that has sent nothing in this project yet. */
  const silentTool =
    sourceFilter === 'all'
      ? null
      : (monitoring?.tools.find(t => t.id === sourceFilter && t.prompts === 0) ?? null);

  // Captures show the batch checked out in the Batches pane, and only it: another batch is
  // seen by checking it out there. Until pit answers, no batch is filtered out.
  const [pit, setPit] = React.useState<PitStatus | null>(null);
  /** Bumped after a checkout from the toolbar or a change in the Batches pane, so the status is read again. */
  const [pitRev, setPitRev] = React.useState(0);
  React.useEffect(() => setPit(null), [project.id]);
  React.useEffect(() => {
    // Checkout happens in the Batches pane: read again on each move between panes and on
    // each capture, so the sidebar's count follows.
    let live = true;
    pitStatus(project.id)
      .then(s => live && setPit(s))
      .catch(() => live && setPit(null));
    return () => {
      live = false;
    };
  }, [project.id, pane, captureCount, activeSession?.at, pitRev]);
  const checkedOut = pit ? (pit.batches.find(b => b.current) ?? pit.main) : null;
  /** The checked-out batch's name; '' is main (its prompts carry no batch name). */
  const captureBatch = checkedOut ? (checkedOut.id ? checkedOut.title : '') : null;
  /** Shown in the main window when the batch and filter leave no capture. */
  const noCaptures = (() => {
    const name = captureBatch || 'main';
    if (captureBatch === null)
      return { title: 'No captures match this filter', description: 'Change the View filter.' };
    if (sourceFilter !== 'all' || query.trim() !== '' || favOnly)
      return {
        title: `No captures in ${name} match this filter`,
        description: 'Change the View filter, or check out another batch in the Batches pane.',
      };
    return {
      title: `No prompts in ${name} yet`,
      description: `${name} is checked out: the prompts you send now join it and show up here. Check out another batch in the Batches pane to see its prompts.`,
    };
  })();

  /** The captures of the batch the pane shows, whatever the View filter hides: what Delete removes. */
  const batchCaptures = React.useMemo(
    () =>
      (activeSession?.items ?? []).filter(
        p => captureBatch === null || (p.batch ?? '') === captureBatch
      ),
    [activeSession, captureBatch]
  );
  /** …narrowed by the filter - the session list stays whole. */
  const shownIds = React.useMemo(() => new Set(prompts.map(p => p.id)), [prompts]);
  /** In the order the Sort control picked: the session holds them oldest first. */
  const newestFirst = dateSort === 'newest';
  const ideTurnOrder = React.useMemo(() => {
    const kept = batchCaptures.filter(p => shownIds.has(p.id));
    return newestFirst ? kept.reverse() : kept;
  }, [batchCaptures, shownIds, newestFirst]);
  /** The delete dialog's words, counted from the list its button deletes. */
  const captureDelete = (() => {
    const n = batchCaptures.length;
    const count = `${n} prompt${n === 1 ? '' : 's'}`;
    const hidden = n - ideTurnOrder.length;
    const name = captureBatch || 'main';
    return {
      title: captureBatch === null ? 'Delete all captures' : `Delete the captures in ${name}`,
      description: [
        captureBatch === null
          ? `Removes ${count}.`
          : `Removes ${count} in ${name}, the checked-out batch. Other batches keep theirs.`,
        hidden > 0
          ? `${hidden} of them ${hidden === 1 ? 'is' : 'are'} hidden by the View filter.`
          : '',
        hasOlder ? 'Earlier prompts not loaded here yet stay.' : '',
        'Your files stay as they are.',
      ]
        .filter(Boolean)
        .join(' '),
    };
  })();

  const files = info?.files ?? [];
  const staged = files.filter(f => f.staged && !f.untracked);
  const unstaged = files.filter(f => !f.staged || f.untracked);
  const selected = files.map(f => f.path).filter(p => !unticked.has(p));
  const isGithubRemote = /github\.com/i.test(info?.remote ?? '');
  const canPull = !!info?.isRepo && (info.behind ?? 0) > 0 && !!info.upstream;
  // ahead, or a branch that has never been published
  const canPush = !!info?.isRepo && ((info.ahead ?? 0) > 0 || (!!info.branch && !info.upstream));
  const needsGithub = canPush && isGithubRemote && !gh?.connected;

  const run = (label: string, fn: () => Promise<unknown>, done?: string) =>
    runJob(`git:${folder}`, label, async () => {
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
              'Open Settings → Connections and paste a personal access token with repo scope.',
          });
        }
      }
    });

  /** The top-bar cell of the command running now: a moving bar, not greyed out. */
  const busyCell = (label: string) => (busy === label ? 'relative opacity-100!' : 'relative');

  const commit = () =>
    run(
      'commit',
      async () => {
        const message = description.trim()
          ? `${summary.trim()}\n\n${description.trim()}`
          : summary.trim();
        if (amend) {
          await gitAction(folder, 'amend', { message, paths: selected });
          setAmend(false);
        } else {
          await gitAction(folder, 'commit', { message, paths: selected });
        }
        setSummary('');
        setDescription('');
        setUnticked(new Set());
        setOpenPath('');
      },
      amend ? 'Last commit amended' : 'Committed'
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
          description:
            'Open Settings → Connections and paste a personal access token with repo scope.',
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

  // A folder or branch switch is a different repo state - drop the amend intent.
  React.useEffect(() => setAmend(false), [folder, branch]);

  // -- GitHub Desktop-style item actions --
  const githubUrl = githubRepoUrl(info?.remote);
  const repoRoot = info?.root ?? folder;
  const ignore = (patterns: string[], what: string) =>
    run('ignore', () => gitAction(folder, 'ignore', { paths: patterns }), `Ignoring ${what}`);
  const fileCtx = {
    root: repoRoot,
    editors: editorRows,
    busy: !!busy,
    onDiscard: (paths: string[]) => setConfirmDiscard(paths),
    onStage: (paths: string[]) =>
      run('stage', () => gitAction(folder, 'stage', { paths }), 'Staged'),
    onUnstage: (paths: string[]) =>
      run('unstage', () => gitAction(folder, 'unstage', { paths }), 'Unstaged'),
    onIgnore: ignore,
    onOpenDiff: (path: string) => setOpenPath(path),
  };
  const openFileMenu = (f: GitFile, at: MenuAt) => openMenu(at, fileEntries(f, fileCtx));
  /** A repository's place among the projects: open the one monitoring it, or give it to one. */
  const repoProjectEntries = (f: string): MenuEntry[] => {
    const owner = projectOfRepo(projects, f);
    if (owner) {
      return [
        {
          label: `Open project ${owner.name}`,
          icon: BookOpenIcon,
          onSelect: () => {
            onSelectProject(owner.id);
            onSide('projects');
          },
        },
      ];
    }
    return [
      { type: 'label', label: 'Monitor in a project' },
      ...projects.map((p): MenuEntry => ({
        label: p.name,
        icon: BookOpenIcon,
        onSelect: () => onAddToProject(f, p.id),
      })),
      { label: 'New project…', icon: PlusIcon, onSelect: () => onNewProject(f) },
      sep,
      {
        label: 'Remove from list…',
        destructive: true,
        onSelect: () =>
          confirm({
            title: 'Remove from the list?',
            description: `${f} leaves OpenPrompt's list of repositories. The folder and its git history stay on disk; add it again any time.`,
            action: 'Remove',
            onConfirm: () => onRemoveRepo(f),
          }),
      },
    ];
  };
  const openFolderMenu = (f: string, at: MenuAt) =>
    openMenu(
      at,
      projectFolderEntries(f, editorRows, {
        isRepo: f === folder ? isRepo : true,
        onInitRepo: () => run('init', () => gitInitExisting(f), 'Repository initialized'),
        more: repoProjectEntries(f),
      })
    );
  const branchCtx = (remote: boolean) => ({
    current: branch,
    defaultBranch: branches?.default ?? null,
    remote,
    busy: !!busy,
    githubUrl,
    upstream: !!info?.upstream,
    behind: info?.behind ?? 0,
    ahead: info?.ahead ?? 0,
    prUrl: githubPrUrl,
    onCheckout: (name: string) =>
      run('checkout', () => gitAction(folder, 'checkout', { name }), `On ${name}`),
    onNewBranchFrom: (from: string) => setNewBranch({ prefix: '', name: '', from }),
    onMerge: (name: string) => setMergeFrom(name),
    onRebase: (name: string) => setRebaseOnto(name),
    onCompare: (name: string) => {
      if (!branch) return;
      setCompare('loading');
      // Closed while it was counting, the dialog stays closed.
      gitCompare(folder, branch, name)
        .then(c => setCompare(now => (now === 'loading' ? c : now)))
        .catch(e => {
          setCompare(now => (now === 'loading' ? null : now));
          toast.error(String(e));
        });
    },
    onRename: (name: string) => setRename({ from: name, to: name }),
    onDelete: (name: string) => setDeleteTarget(name),
    onPush: () =>
      run('push', () => gitAction(folder, 'push'), info?.upstream ? 'Pushed' : 'Branch published'),
    onPull: () => run('pull', () => gitAction(folder, 'pull'), 'Pulled'),
    onFetch: () => run('fetch', () => gitAction(folder, 'fetch'), 'Fetched'),
    onPullRequest: createPullRequest,
  });
  const openBranchMenu = (name: string, remote: boolean, at: MenuAt) =>
    openMenu(at, branchEntries(name, branchCtx(remote)));
  const openCommitMenu = (c: GitCommit, at: MenuAt) =>
    openMenu(
      at,
      commitEntries(c, {
        isHead: commits[0]?.hash === c.hash,
        onBranch: !!branch,
        hasOtherBranches: (branches?.local ?? []).some(b => b.name !== branch),
        busy: !!busy,
        githubUrl,
        onRevert: sha =>
          run(
            'revert',
            () => gitAction(folder, 'revert', { name: sha }),
            'Reverted in a new commit'
          ),
        onReset: sha => setResetTarget({ sha, mode: 'mixed' }),
        onCheckout: sha =>
          run(
            'checkout',
            () => gitAction(folder, 'checkout-commit', { name: sha }),
            `Detached at ${sha.slice(0, 7)}`
          ),
        onCherryPick: sha =>
          setCherry({
            sha,
            branch: (branches?.local ?? []).find(b => b.name !== branch)?.name ?? '',
          }),
        onBranchFrom: sha => setNewBranch({ prefix: '', name: '', from: sha }),
        onTag: sha => setTagTarget({ sha, name: '', message: '' }),
        onAmend: () => {
          setAmend(true);
          onTab('changes');
          if (!summary.trim()) {
            setSummary(c.subject);
            setDescription(c.body ?? '');
          }
        },
      })
    );

  /** "Show earlier prompts": at the end where the earliest prompts are, by the sort. */
  const showEarlier = ideTurnOrder.length > 0 && hasOlder && (
    <div className={cn('flex justify-center', newestFirst ? 'pt-1' : 'pb-1')}>
      <Button
        variant="ghost"
        size="sm"
        className="h-7 px-2 text-xs font-normal text-muted-foreground"
        disabled={loadingOlder}
        onClick={onLoadOlder}
      >
        {loadingOlder ? 'Loading…' : 'Show earlier prompts'}
      </Button>
    </div>
  );

  /** Above the thread, kept in view while it scrolls: its order, and Delete. */
  const captureBar = activeSession && (
    <div className="mx-auto flex w-full max-w-3xl shrink-0 items-center justify-between gap-2 px-4 pt-2">
      <CaptureSortMenu dateSort={dateSort} onDateSort={onDateSort} />
      <Button
        variant="ghost"
        size="sm"
        className="h-7 gap-1.5 rounded-sm px-2 text-sm font-normal text-muted-foreground hover:text-destructive"
        title={captureDelete.title}
        onClick={() => setConfirmCaptureDelete(activeSession.id)}
      >
        <Trash2Icon className="size-3.5" />
        Delete
      </Button>
    </div>
  );

  /** The capture thread: every prompt, with the tool it came from and what it changed. */
  const captureTurns = !activeSession ? null : (
    <>
      {!newestFirst && showEarlier}
      {ideTurnOrder.map(p => (
        <CaptureCard
          key={p.id}
          prompt={p}
          onToggleFavorite={() => onToggleFavorite(p.id, !p.favorite)}
          onOpen={() => {
            setSelectedPrompt(p);
            setPromptFrom('captures');
            setPane('prompt');
          }}
        />
      ))}
      {newestFirst && showEarlier}
    </>
  );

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
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        {/* Top bar: project fixed (sidebar width) · git segments scroll */}
        <div
          className="flex min-w-0 shrink-0 flex-col border-b bg-card sm:min-h-10 sm:flex-row sm:items-stretch"
          style={{ '--workspace-sidebar-width': `${navWidth}px` } as React.CSSProperties}
        >
          <div className="flex min-w-0 shrink-0 items-stretch sm:shrink-0">
            <div className="z-10 flex w-full min-w-0 shrink-0 items-stretch overflow-hidden border-r bg-sidebar sm:w-[var(--workspace-sidebar-width)] sm:max-w-[var(--workspace-sidebar-width)] sm:min-w-[var(--workspace-sidebar-width)]">
              {/* The two sides: a repository is worked in with git, a project monitors repositories. */}
              <div
                role="tablist"
                aria-label="Repositories or projects"
                className={cn(
                  'flex h-10 min-w-0 flex-1 items-center px-2',
                  !navOpen && 'sm:hidden'
                )}
              >
                <div className="flex h-8 w-full min-w-0 items-center gap-0.5 rounded-lg bg-sidebar-accent/70 p-0.5">
                  {(
                    [
                      ['repos', 'Repos', repos.length],
                      ['projects', 'Projects', projects.length],
                    ] as const
                  ).map(([id, label, count]) => (
                    <button
                      key={id}
                      type="button"
                      role="tab"
                      aria-selected={side === id}
                      className={cn(
                        'flex h-7 min-w-0 flex-1 items-center justify-center gap-1.5 rounded-md px-2 text-sm outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/50',
                        side === id
                          ? 'bg-background font-medium text-foreground shadow-xs'
                          : 'text-muted-foreground hover:text-foreground'
                      )}
                      onClick={() => {
                        setProjectPickerOpen(false);
                        onSide(id);
                      }}
                    >
                      <span className="truncate">{label}</span>
                      <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                        {count}
                      </span>
                    </button>
                  ))}
                </div>
              </div>
              {!navOpen && (
                <button
                  type="button"
                  title={reposSide ? 'Repositories' : 'Projects'}
                  aria-label={reposSide ? 'Show repositories' : 'Show projects'}
                  className="mx-auto hidden size-8 items-center justify-center rounded-md text-sidebar-foreground hover:bg-sidebar-accent sm:flex"
                  onClick={() => setNavOpen(true)}
                >
                  {reposSide ? (
                    <FolderIcon className="size-4 opacity-70" />
                  ) : (
                    <BookOpenIcon className="size-4 opacity-70" />
                  )}
                </button>
              )}
            </div>
          </div>

          {/* One bar: git on the left, surface and account on the right. */}
          <div className="flex min-w-0 flex-1 items-stretch border-t sm:border-t-0">
            <div
              className={
                'min-w-0 flex-1 items-stretch overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden ' +
                (gitOpen ? 'flex' : 'hidden')
              }
            >
              {/* The first cell sits over the file list and shares its width. The
                  repository itself is picked in the sidebar's Repos tab. */}
              {folders.length > 0 && isRepo ? (
                <>
                  <ResizableToolbarSegment
                    segmentWidth={gitFilesWidth}
                    onResizePointerDown={onGitFilesResize}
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
                          <GitBranchIcon className="size-4 shrink-0 opacity-70" />
                          <span className="min-w-0 flex-1 truncate">
                            {branch ?? 'detached HEAD'}
                          </span>
                          <ChevronDownIcon className="size-4 shrink-0 opacity-50" />
                        </ToolbarSegment>
                      </DropdownMenuTrigger>
                      {/* Like GitHub Desktop: the list drops over the whole pane below the button. */}
                      <DropdownMenuContent
                        align="start"
                        sideOffset={0}
                        className="h-(--available-height) w-(--anchor-width) min-w-64 rounded-t-none overflow-y-auto"
                      >
                        <DropdownMenuItem
                          onClick={() =>
                            setNewBranch({
                              prefix: '',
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
                                openBranchMenu(b.name, false, { x: e.clientX, y: e.clientY });
                              }}
                            >
                              <GitBranchIcon
                                className={b.name === branch ? 'opacity-100' : 'opacity-30'}
                              />
                              <span className="truncate">{b.name}</span>
                              <span className="ml-auto shrink-0 text-xs text-muted-foreground">
                                {b.at}
                              </span>
                              <BranchRowMenuButton
                                onOpen={at => openBranchMenu(b.name, false, at)}
                              />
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
                                  onPointerDown={e => {
                                    if (e.button === 2) e.stopPropagation();
                                  }}
                                  onContextMenu={e => {
                                    e.preventDefault();
                                    e.stopPropagation();
                                    openBranchMenu(b.name, true, { x: e.clientX, y: e.clientY });
                                  }}
                                >
                                  <GitBranchIcon className="opacity-30" />
                                  <span className="min-w-0 flex-1 truncate">{b.name}</span>
                                  <BranchRowMenuButton
                                    onOpen={at => openBranchMenu(b.name, true, at)}
                                  />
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
                      className={busyCell('fetch')}
                      title="git fetch --all --prune"
                      onClick={() => run('fetch', () => gitAction(folder, 'fetch'), 'Fetched')}
                    >
                      <ToolbarSegment label="Fetch origin" className="pointer-events-none w-full">
                        <RadarIcon className="size-4 shrink-0 opacity-70" />
                        <span className="min-w-0 flex-1 truncate max-sm:hidden">
                          {busy === 'fetch' ? 'Fetching…' : 'Fetch origin'}
                        </span>
                        <span className="min-w-0 flex-1 truncate sm:hidden">
                          {busy === 'fetch' ? 'Fetching…' : 'Fetch'}
                        </span>
                      </ToolbarSegment>
                      <BusyBar on={busy === 'fetch'} />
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
                        className={busyCell('pull')}
                        title={`Pull ${info.behind ?? 0} commit(s) from origin`}
                        onClick={() => run('pull', () => gitAction(folder, 'pull'), 'Pulled')}
                      >
                        <ToolbarSegment label="Pull origin" className="pointer-events-none w-full">
                          <InboxIcon className="size-4 shrink-0 opacity-70" />
                          <span className="truncate">
                            {busy === 'pull'
                              ? 'Pulling…'
                              : `Pull${(info.behind ?? 0) > 0 ? ` · ${info.behind}` : ''}`}
                          </span>
                        </ToolbarSegment>
                        <BusyBar on={busy === 'pull'} />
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
                        className={busyCell('push')}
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
                                'Open Settings → Connections and paste a personal access token with repo scope.',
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
                          <SendIcon className="size-4 shrink-0 opacity-70" />
                          <span className="truncate">
                            {busy === 'push'
                              ? info?.upstream
                                ? 'Pushing…'
                                : 'Publishing…'
                              : needsGithub
                                ? 'Connect'
                                : info?.upstream
                                  ? `Push${(info.ahead ?? 0) > 0 ? ` · ${info.ahead}` : ''}`
                                  : 'Publish'}
                          </span>
                        </ToolbarSegment>
                        <BusyBar on={busy === 'push'} />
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
                          <GitPullRequestIcon className="size-4 shrink-0 opacity-70" />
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
            {(capturesOpen || usageOpen) && pit && checkedOut && (
              <ResizableCell id="batch" min={160} initial={256} max={400}>
                <BatchMenu
                  pit={pit}
                  current={checkedOut}
                  onCheckout={async b => {
                    try {
                      await pitCheckout(project.id, b.id);
                      toast(`On ${b.title}`, { description: 'New prompts join it from now on.' });
                    } catch (e) {
                      toast.error(String(e));
                    }
                    setPitRev(n => n + 1);
                  }}
                  onManage={() => setPane('batches')}
                />
              </ResizableCell>
            )}
            {capturesOpen && (
              <div className="flex min-w-0 flex-1 items-stretch overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
                <ResizableCell id="monitoring" min={120} initial={176} max={280}>
                  <MonitoringMenu
                    monitoring={monitoring}
                    paused={!isActive(project)}
                    onOpenSettings={onOpenCaptureSettings}
                    onOpenProject={() => onOpenContext(project.id)}
                  />
                </ResizableCell>
                <ResizableCell id="view" min={88} initial={112} max={220}>
                  <CaptureViewMenu
                    sourceFilter={sourceFilter}
                    onSourceFilter={onSourceFilter}
                    query={query}
                    onQuery={onQuery}
                    favOnly={favOnly}
                    onFavOnly={onFavOnly}
                  />
                </ResizableCell>
                <ResizableCell id="rescan" min={88} initial={120} max={220}>
                  <button
                    type="button"
                    disabled={scanning}
                    className={topBarCellClass}
                    title="Read your tools' sessions again and add any prompts, file changes or usage that were missed"
                    onClick={onRescan}
                  >
                    <ToolbarSegment label="Rescan" className="pointer-events-none">
                      <RefreshCwIcon
                        className={cn('size-4 shrink-0 opacity-70', scanning && 'animate-spin')}
                      />
                      <span className="min-w-0 truncate">{scanning ? 'Scanning…' : 'Rescan'}</span>
                    </ToolbarSegment>
                  </button>
                </ResizableCell>
              </div>
            )}
            {usageOpen && (
              <div
                ref={setUsageBar}
                className="flex min-w-0 flex-1 items-stretch overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
              />
            )}
            {batchesOpen && (
              <div
                ref={setBatchesBar}
                className="flex min-w-0 flex-1 items-stretch overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
              />
            )}
            {/* ml-auto: the capture and git chrome come and go, this cluster never moves. */}
            <div className="ml-auto flex shrink-0 items-center gap-2 px-2">
              <SetupProgressRing store={store} onResume={onResumeOnboarding} />
              {!DEMO && <AppUserMenu onView={onView} align="end" />}
            </div>
          </div>
        </div>

        <div className="flex min-h-0 flex-1">
          {/* Left column - drag right edge to resize (280–380px on sm+) */}
          <div
            className={
              'relative z-10 flex w-full min-w-0 shrink-0 flex-col overflow-hidden border-r bg-sidebar text-sidebar-foreground ' +
              'max-sm:w-full sm:w-[var(--workspace-sidebar-width)] sm:max-w-[var(--workspace-sidebar-width)] sm:min-w-[var(--workspace-sidebar-width)]'
            }
            style={{ '--workspace-sidebar-width': `${navWidth}px` } as React.CSSProperties}
          >
            <div
              className={cn(
                'flex min-h-0 flex-1 flex-col overflow-y-auto pb-12',
                // Collapsed, the bug button sits over the chevron: keep the list clear of both.
                !navOpen && 'sm:pb-20',
                !navOpen &&
                  !projectPickerOpen &&
                  'sm:px-1 sm:[&_button]:justify-center sm:[&_button]:px-0 sm:[&_span]:hidden'
              )}
            >
              {!reposSide && hasProject && (
                <div className={cn('shrink-0 overflow-hidden border-b', !navOpen && 'sm:hidden')}>
                  <ProjectPickerTrigger {...projectPickerProps} />
                </div>
              )}
              {reposSide ? (
                <>
                  <RepoList
                    repos={folders}
                    folder={folder}
                    statuses={repoStatuses}
                    current={info}
                    projects={projects}
                    collapsed={!navOpen}
                    onFolder={setFolder}
                    onMenu={openFolderMenu}
                    onAdd={onAddRepo}
                  />
                  {gh?.connected === false && navOpen && <GithubConnectNotice github={ghConnect} />}
                </>
              ) : !hasProject ? (
                <div
                  className={cn(
                    'flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-6 text-center',
                    !navOpen && 'sm:justify-start sm:px-0 sm:py-2'
                  )}
                >
                  <p
                    className={cn(
                      'text-sm text-muted-foreground text-balance',
                      !navOpen && 'sm:hidden'
                    )}
                  >
                    A project monitors the repositories you add to it.
                  </p>
                  <Button
                    size="sm"
                    className={cn(!navOpen && 'sm:size-8 sm:px-0')}
                    title="New project"
                    aria-label="New project"
                    onClick={() => onNewProject()}
                  >
                    <PlusIcon className={cn('size-4', navOpen && 'hidden')} />
                    <span className={cn(!navOpen && 'sm:sr-only')}>New project</span>
                  </Button>
                </div>
              ) : projectPickerOpen && navOpen ? (
                <ProjectListPanel {...projectPickerProps} />
              ) : (
                <div className="flex min-h-0 flex-1 flex-col px-2 pt-2">
                  <div className="flex shrink-0 flex-col gap-1">
                    <button
                      type="button"
                      aria-pressed={capturesOpen || (promptOpen && promptFrom === 'captures')}
                      className={cn(
                        sidebarItemClass,
                        (capturesOpen || (promptOpen && promptFrom === 'captures')) &&
                          'bg-sidebar-accent font-medium hover:bg-sidebar-accent'
                      )}
                      title={
                        checkedOut
                          ? `Prompts captured from your IDEs and CLI tools, and what each changed. ${checkedOut.prompts} in ${checkedOut.title}, the checked-out batch.`
                          : 'Prompts captured from your IDEs and CLI tools, and what each changed'
                      }
                      onClick={() => setPane('captures')}
                    >
                      <InboxIcon className="size-4 shrink-0 opacity-70" />
                      <span className="min-w-0 flex-1 truncate">{CAPTURES_PANE_NAME}</span>
                      {/* The checked-out batch's count: the prompts being captured into now. */}
                      {checkedOut && checkedOut.prompts > 0 ? (
                        <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                          {checkedOut.prompts}
                        </span>
                      ) : null}
                    </button>
                    <button
                      type="button"
                      aria-pressed={batchesOpen || (promptOpen && promptFrom === 'batches')}
                      className={cn(
                        sidebarItemClass,
                        (batchesOpen || (promptOpen && promptFrom === 'batches')) &&
                          'bg-sidebar-accent font-medium hover:bg-sidebar-accent'
                      )}
                      title="Pit: this project's open work and its batches, across every repo"
                      onClick={() => setPane('batches')}
                    >
                      <LayersIcon className="size-4 shrink-0 opacity-70" />
                      <span className="min-w-0 flex-1 truncate">Batches</span>
                      {/* Like a repo's changes: prompts not pushed to the web yet. */}
                      <ChangeBadge count={pit?.waiting ?? 0} />
                    </button>
                    {!DEMO && (
                      <button
                        type="button"
                        aria-pressed={skillsOpen}
                        className={cn(
                          sidebarItemClass,
                          skillsOpen && 'bg-sidebar-accent font-medium hover:bg-sidebar-accent'
                        )}
                        title="Skills: instructions every agent tool follows in this project"
                        onClick={() => setPane('skills')}
                      >
                        <BookMarkedIcon className="size-4 shrink-0 opacity-70" />
                        <span className="min-w-0 flex-1 truncate">Skills</span>
                        {skillsOn > 0 ? (
                          <span
                            className="shrink-0 text-xs text-muted-foreground tabular-nums"
                            title={`${skillsOn} switched on`}
                          >
                            {skillsOn}
                          </span>
                        ) : null}
                      </button>
                    )}
                    <button
                      type="button"
                      aria-pressed={usageOpen || (promptOpen && promptFrom === 'usage')}
                      className={cn(
                        sidebarItemClass,
                        (usageOpen || (promptOpen && promptFrom === 'usage')) &&
                          'bg-sidebar-accent font-medium hover:bg-sidebar-accent'
                      )}
                      title="AI tool usage across this project - by tool, model and batch"
                      onClick={() => setPane('usage')}
                    >
                      <ChartColumnIcon className="size-4 shrink-0 opacity-70" />
                      <span className="min-w-0 flex-1 truncate">Usage</span>
                    </button>
                  </div>
                  <MonitoringList
                    monitoring={monitoring}
                    paused={!isActive(project)}
                    collapsed={!navOpen}
                    active={capturesOpen ? sourceFilter : null}
                    onPick={id => {
                      onSourceFilter(id);
                      setPane('captures');
                    }}
                    onOpenSettings={onOpenCaptureSettings}
                    onOpenProject={() => onOpenContext(project.id)}
                  />
                </div>
              )}
            </div>
            {/* Bottom left, beside the chevron; above it when the column is icons only. */}
            <button
              type="button"
              title="Report a bug"
              aria-label="Report a bug"
              className={cn(
                'absolute bottom-2 left-1.5 z-40 flex size-7 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground',
                !navOpen && 'sm:right-1.5 sm:bottom-10 sm:left-auto'
              )}
              onClick={() => setBugReportOpen(true)}
            >
              <BugIcon className="size-4" />
            </button>
            <BugReportDialog open={bugReportOpen} onOpenChange={setBugReportOpen} />
            {/* Footer cards stack instead of covering each other; empty when none show. */}
            <button
              type="button"
              title={navOpen ? 'Hide navigation' : 'Show navigation'}
              aria-label={navOpen ? 'Hide navigation' : 'Show navigation'}
              className="absolute right-1.5 bottom-2 z-40 hidden size-7 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground sm:flex"
              onClick={() =>
                setNavOpen(v => {
                  // The project list fills this column. Leaving it open while the
                  // column shrinks to icons crushes that list.
                  if (v) setProjectPickerOpen(false);
                  return !v;
                })
              }
            >
              {navOpen ? (
                <ChevronLeftIcon className="size-4" />
              ) : (
                <ChevronRightIcon className="size-4" />
              )}
            </button>
            <div
              className={cn(
                'absolute right-3 bottom-12 left-3 z-30 flex flex-col gap-2',
                !navOpen && 'sm:hidden'
              )}
            >
              <NotchCard />
              <UpdateCard />
            </div>
            {navOpen && (
              <div
                role="separator"
                aria-orientation="vertical"
                aria-label="Resize sidebar"
                title="Drag to resize sidebar"
                className="absolute top-0 -right-1 z-20 hidden h-full w-2 cursor-col-resize touch-none hover:bg-primary/25 active:bg-primary/40 sm:block"
                onPointerDown={onResizePointerDown}
              />
            )}
          </div>

          {/* Right: captures, a prompt's changes, git detail, or usage */}
          <div className="hidden min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background sm:flex">
            {!reposSide && !hasProject ? (
              <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 p-8 text-center">
                <p className="text-sm font-medium">No project yet</p>
                <p className="max-w-sm text-sm text-muted-foreground text-balance">
                  Add repositories to a project to capture its prompts.
                </p>
              </div>
            ) : (
              <>
                {promptOpen && selectedPrompt ? (
                  <div className="flex min-h-0 flex-1 flex-col">
                    <PromptDiffPane
                      prompt={selectedPrompt}
                      changes={promptChanges}
                      busy={promptBusy}
                      backLabel={
                        promptFrom === 'usage'
                          ? 'Usage'
                          : promptFrom === 'batches'
                            ? 'Batches'
                            : 'Captures'
                      }
                      onBack={() => setPane(promptFrom)}
                      onCopy={() =>
                        navigator.clipboard
                          .writeText(selectedPrompt.text)
                          .then(() => toast('Copied to clipboard'))
                          .catch(() => {})
                      }
                      onRevert={revertSelectedPrompt}
                      onDiscardFile={revertPromptFile}
                    />
                  </div>
                ) : gitOpen ? (
                  <div
                    className="flex min-h-0 flex-1 items-stretch"
                    style={{ '--git-files-width': `${gitFilesWidth}px` } as React.CSSProperties}
                  >
                    {/* File list - drag its right edge, or the toolbar cell above, to resize. */}
                    <div className="relative flex w-full min-w-0 shrink-0 flex-col overflow-hidden border-r sm:w-[var(--git-files-width)]">
                      <div
                        role="separator"
                        aria-orientation="vertical"
                        aria-label="Resize file list"
                        title="Drag to resize"
                        className="absolute top-0 right-0 z-20 hidden h-full w-1.5 cursor-col-resize touch-none hover:bg-primary/25 active:bg-primary/40 sm:block"
                        onPointerDown={onGitFilesResize}
                      />
                      <div className="flex h-11 shrink-0 flex-nowrap items-stretch border-b bg-card">
                        {tabBtn('changes', `Changes${files.length ? ` (${files.length})` : ''}`)}
                        {tabBtn(
                          'history',
                          `History${commits.length ? ` (${commits.length})` : ''}`
                        )}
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
                              run(
                                'stash-pop',
                                () => gitAction(folder, 'stash-pop'),
                                'Stash restored'
                              )
                            }
                            isRepo={isRepo}
                            hasFolder={folders.length > 0}
                            onInitRepo={() =>
                              run('init', () => gitInitExisting(folder), 'Repository initialized')
                            }
                            missing={folderMissing}
                            folder={folder}
                            onManageFolders={() => onOpenContext(project.id)}
                            onFileMenu={openFileMenu}
                            onHoverPath={path => prefetchDiff(null, path)}
                            amend={amend}
                            onCancelAmend={() => setAmend(false)}
                          />
                        ) : (
                          <HistoryPane
                            commits={commits}
                            openHash={openCommit?.hash ?? ''}
                            onSelect={setOpenCommit}
                            onMenu={openCommitMenu}
                          />
                        )}
                      </div>
                    </div>
                    <div className="hidden min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background sm:flex">
                      {tab === 'changes' ? (
                        diff ? (
                          <div className="min-h-0 flex-1 overflow-y-auto bg-diff-canvas">
                            <FileDiff key={diff.path} change={diff} />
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
                              <FileDiff key={diff.path} change={diff} />
                            ) : diffLoading ? (
                              <p className="px-4 pt-4 text-sm text-muted-foreground">
                                Loading diff…
                              </p>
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
                          onHoverPath={path => openCommit && prefetchDiff(openCommit.hash, path)}
                          hasCommits={commits.length > 0}
                        />
                      )}
                    </div>
                  </div>
                ) : null}
                {/* Kept mounted behind a prompt opened from it, so Back finds the open batch. */}
                {(batchesOpen || (promptOpen && promptFrom === 'batches')) && (
                  <div
                    className={cn(
                      'min-h-0 min-w-0 flex-1 flex-col',
                      batchesOpen ? 'flex' : 'hidden'
                    )}
                  >
                    <BatchesPane
                      key={project.id}
                      projectId={project.id}
                      others={projects.filter(p => p.id !== project.id)}
                      onOpenPrompt={openPromptFromBatch}
                      onChanged={() => {
                        // Captures and the sidebar's counts: a prompt changed batch or project.
                        onPromptReverted();
                        setPitRev(n => n + 1);
                      }}
                      toolbar={batchesBar}
                    />
                  </div>
                )}
                {/* Kept mounted behind a prompt opened from it, so Back finds its filters. */}
                {(usageOpen || (promptOpen && promptFrom === 'usage')) && (
                  <div
                    className={cn('min-h-0 min-w-0 flex-1 flex-col', usageOpen ? 'flex' : 'hidden')}
                  >
                    <UsagePane
                      key={project.id}
                      projectId={project.id}
                      onOpenPrompt={openPromptFromUsage}
                      checkedOut={captureBatch}
                      toolbar={usageBar}
                    />
                  </div>
                )}
                {skillsOpen && (
                  <div className="min-h-0 min-w-0 flex-1 overflow-y-auto overscroll-none">
                    <div className={settingsPageClass}>
                      <header className="px-1">
                        <h1 className="text-xl font-semibold tracking-tight">Skills</h1>
                        <p className="mt-1 text-sm text-muted-foreground">
                          Instructions every agent tool follows in {project.name}.
                        </p>
                      </header>
                      <IdeIndexNotice key={project.id} />
                      <ProjectSkills
                        project={project}
                        onChange={s => setSkillsOn(s.filter(x => x.enabled).length)}
                      />
                    </div>
                  </div>
                )}
                {/* Kept mounted behind a prompt opened from it, so Back finds its place. */}
                <div
                  className={cn(
                    'min-h-0 min-w-0 flex-1 flex-col overflow-hidden',
                    capturesOpen ? 'flex' : 'hidden'
                  )}
                >
                  {silentTool ? (
                    <PaneEmpty
                      title={`No prompts from ${sourceMeta(silentTool.id).label} yet`}
                      description={
                        !silentTool.found
                          ? `${sourceMeta(silentTool.id).label} is not installed on this computer.`
                          : !silentTool.on
                            ? `Capture is off for ${sourceMeta(silentTool.id).label}. Turn it on in the Monitoring menu.`
                            : `Prompts you send in ${sourceMeta(silentTool.id).label} for this project show up here.`
                      }
                    />
                  ) : captureTurns && ideTurnOrder.length === 0 ? (
                    <PaneEmpty {...noCaptures} />
                  ) : captureTurns ? (
                    <>
                      {captureBar}
                      <CaptureThread newestFirst={newestFirst}>{captureTurns}</CaptureThread>
                    </>
                  ) : (
                    <PaneEmpty
                      title="No captures yet"
                      description="Prompts from your AI tools show up here."
                    >
                      <Button variant="outline" size="sm" disabled={scanning} onClick={onRescan}>
                        <RefreshCwIcon className={`size-3.5 ${scanning ? 'animate-spin' : ''}`} />
                        {scanning ? 'Checking…' : 'Check for prompts'}
                      </Button>
                    </PaneEmpty>
                  )}
                </div>
              </>
            )}
          </div>
        </div>

        <AlertDialog
          open={confirmCaptureDelete !== null}
          onOpenChange={o => !o && setConfirmCaptureDelete(null)}
        >
          <AlertDialogContent className="data-[size=default]:sm:max-w-md">
            <AlertDialogHeader>
              <AlertDialogTitle>{captureDelete.title}?</AlertDialogTitle>
              <AlertDialogDescription>{captureDelete.description}</AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9 bg-destructive text-white hover:bg-destructive/90"
                onClick={e => {
                  e.preventDefault();
                  const target = captureSessions.find(x => x.id === confirmCaptureDelete);
                  setConfirmCaptureDelete(null);
                  // Only the batch the pane shows: the others' prompts are not in sight here.
                  if (!target || batchCaptures.length === 0) return;
                  deletePrompts(batchCaptures.map(x => x.id))
                    .then(() => {
                      setSelectedPrompt(null);
                      onPromptReverted();
                      toast('Captures deleted');
                    })
                    .catch(e => toast.error(String(e)));
                }}
              >
                Delete
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={newBranch !== null} onOpenChange={o => !o && setNewBranch(null)}>
          <AlertDialogContent className="data-[size=default]:sm:max-w-md">
            <AlertDialogHeader>
              <AlertDialogTitle>New branch</AlertDialogTitle>
              <AlertDialogDescription>
                Branch off {newBranch?.from || 'the current branch'}.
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
                Renames {rename?.from} on this machine only.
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
                Bring another branch's commits into {branch}.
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

        {confirmDialog}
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
                Their changes are lost. This cannot be undone.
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
        {menu ? <ActionMenu at={menu.at} entries={menu.entries} onClose={closeMenu} /> : null}

        <AlertDialog open={rebaseOnto !== null} onOpenChange={o => !o && setRebaseOnto(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                Rebase {branch} onto {rebaseOnto}?
              </AlertDialogTitle>
              <AlertDialogDescription>
                Rewrites {branch}&apos;s history. A published branch needs a force-push.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                onClick={() => {
                  const onto = rebaseOnto;
                  setRebaseOnto(null);
                  if (!onto) return;
                  run(
                    'rebase',
                    () => gitAction(folder, 'rebase', { name: onto }),
                    `Rebased onto ${onto}`
                  );
                }}
              >
                Rebase
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={compare !== null} onOpenChange={o => !o && setCompare(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                {compare && compare !== 'loading'
                  ? `${compare.head} compared with ${compare.base}`
                  : 'Comparing…'}
              </AlertDialogTitle>
              <AlertDialogDescription>
                {compare && compare !== 'loading'
                  ? `${compare.head} is ${compare.ahead} commit${compare.ahead === 1 ? '' : 's'} ahead and ${compare.behind} behind ${compare.base}.`
                  : 'Counting the commits each branch has that the other does not.'}
              </AlertDialogDescription>
            </AlertDialogHeader>
            {compare && compare !== 'loading' && compare.commits.length > 0 ? (
              <div className="max-h-64 overflow-y-auto rounded-md border bg-card text-sm">
                {compare.commits.map(c => (
                  <div key={c.short} className="flex gap-2 border-b px-3 py-1.5 last:border-b-0">
                    <span className="shrink-0 font-mono text-xs text-muted-foreground">
                      {c.short}
                    </span>
                    <span className="min-w-0 truncate">{c.subject}</span>
                  </div>
                ))}
              </div>
            ) : null}
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Close</AlertDialogCancel>
              {compare && compare !== 'loading' && compare.ahead > 0 ? (
                <AlertDialogAction
                  className="h-9"
                  onClick={() => {
                    const name = compare.head;
                    setCompare(null);
                    setMergeFrom(name);
                  }}
                >
                  <GitMergeIcon />
                  Merge into {branch}…
                </AlertDialogAction>
              ) : null}
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={resetTarget !== null} onOpenChange={o => !o && setResetTarget(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                Reset {branch} to {resetTarget?.sha.slice(0, 7)}
              </AlertDialogTitle>
              <AlertDialogDescription>
                Moves the branch back to this commit. Later commits leave the branch history; what
                happens to their changes depends on the mode.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <div className="space-y-1.5" role="radiogroup" aria-label="Reset mode">
              {(
                [
                  ['soft', 'Soft', 'Keep the changes staged, ready to commit again.'],
                  ['mixed', 'Mixed', 'Keep the changes in the working tree, unstaged.'],
                  ['hard', 'Hard', 'Throw the changes away. This cannot be undone.'],
                ] as const
              ).map(([mode, label, hint]) => (
                <button
                  key={mode}
                  type="button"
                  role="radio"
                  aria-checked={resetTarget?.mode === mode}
                  className={`flex w-full items-start gap-2 rounded-md border px-3 py-2 text-left text-sm ${
                    resetTarget?.mode === mode ? 'border-ring bg-muted/60' : 'hover:bg-muted/40'
                  }`}
                  onClick={() => setResetTarget(r => r && { ...r, mode })}
                >
                  <span className={`w-14 shrink-0 ${mode === 'hard' ? 'text-destructive' : ''}`}>
                    {label}
                  </span>
                  <span className="text-muted-foreground">{hint}</span>
                </button>
              ))}
            </div>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                variant={resetTarget?.mode === 'hard' ? 'destructive' : undefined}
                onClick={() => {
                  const t = resetTarget;
                  setResetTarget(null);
                  if (!t) return;
                  run(
                    'reset',
                    () => gitAction(folder, 'reset', { name: t.sha, from: t.mode }),
                    `Reset to ${t.sha.slice(0, 7)} (${t.mode})`
                  );
                }}
              >
                Reset
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={tagTarget !== null} onOpenChange={o => !o && setTagTarget(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Tag {tagTarget?.sha.slice(0, 7)}</AlertDialogTitle>
              <AlertDialogDescription>
                A name for this commit, like <span className="font-mono">v1.2.0</span>. With a
                message it becomes an annotated tag. Tags are pushed with{' '}
                <span className="font-mono">git push --tags</span>.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <div className="space-y-2">
              <Input
                autoFocus
                className="h-9"
                placeholder="v1.0.0"
                value={tagTarget?.name ?? ''}
                onChange={e => setTagTarget(t => t && { ...t, name: e.target.value })}
              />
              <Input
                className="h-9"
                placeholder="Message (optional)"
                value={tagTarget?.message ?? ''}
                onChange={e => setTagTarget(t => t && { ...t, message: e.target.value })}
              />
            </div>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                disabled={!tagTarget?.name.trim()}
                onClick={() => {
                  const t = tagTarget;
                  setTagTarget(null);
                  if (!t?.name.trim()) return;
                  run(
                    'tag',
                    () =>
                      gitAction(folder, 'tag', {
                        name: t.name.trim(),
                        from: t.sha,
                        message: t.message.trim() || undefined,
                      }),
                    `Tagged ${t.name.trim()}`
                  );
                }}
              >
                Create tag
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>

        <AlertDialog open={cherry !== null} onOpenChange={o => !o && setCherry(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Cherry-pick {cherry?.sha.slice(0, 7)}</AlertDialogTitle>
              <AlertDialogDescription>
                Copies this commit onto another branch and switches to it. Uncommitted changes come
                along; a pick that conflicts is aborted.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <Button
                    variant="outline"
                    className="h-9 w-full justify-between gap-1.5 px-2.5 text-sm font-normal"
                    aria-label="Target branch"
                  />
                }
              >
                <span className="truncate">{cherry?.branch || 'Select a branch…'}</span>
                <ChevronDownIcon className="size-3.5 shrink-0 opacity-50" />
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" className="max-h-72 overflow-y-auto">
                {(branches?.local ?? [])
                  .filter(b => b.name !== branch)
                  .map(b => (
                    <DropdownMenuItem
                      key={b.name}
                      className="flex items-center justify-between"
                      onClick={() => setCherry(c => c && { ...c, branch: b.name })}
                    >
                      <span className="truncate">{b.name}</span>
                      {cherry?.branch === b.name ? (
                        <CheckIcon className="size-3.5 shrink-0" />
                      ) : null}
                    </DropdownMenuItem>
                  ))}
              </DropdownMenuContent>
            </DropdownMenu>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9"
                disabled={!cherry?.branch}
                onClick={() => {
                  const c = cherry;
                  setCherry(null);
                  if (!c?.branch) return;
                  run(
                    'cherry-pick',
                    () => gitAction(folder, 'cherry-pick', { name: c.sha, from: c.branch }),
                    `Picked ${c.sha.slice(0, 7)} onto ${c.branch}`
                  );
                }}
              >
                Cherry-pick
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
    </div>
  );
}

/**
 * One bar button for the capture filters: search, favourites, source, and sort.
 */
/** The checked-out batch, as the Git side shows its branch: switch here, manage in Batches. */
function BatchMenu({
  pit,
  current,
  onCheckout,
  onManage,
}: {
  pit: PitStatus;
  current: PitBatch;
  onCheckout: (b: PitBatch) => void;
  onManage: () => void;
}) {
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger
        render={
          <button
            type="button"
            className={topBarCellClass}
            title="pit checkout: the batch new prompts join"
          />
        }
      >
        <ToolbarSegment label="Current batch" className="pointer-events-none w-full">
          <LayersIcon className="size-4 shrink-0 opacity-70" />
          <span className="min-w-0 flex-1 truncate">{current.title}</span>
          <ChevronDownIcon className="size-4 shrink-0 opacity-50" />
        </ToolbarSegment>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        sideOffset={0}
        className="h-(--available-height) w-(--anchor-width) rounded-t-none"
      >
        <DropdownMenuItem onClick={onManage}>
          <PlusIcon />
          New batch…
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuGroup>
          <DropdownMenuLabel>Batches</DropdownMenuLabel>
          {[pit.main, ...pit.batches].map(b => (
            <DropdownMenuItem
              key={b.id ?? 'main'}
              onClick={() => b.id !== current.id && onCheckout(b)}
            >
              <LayersIcon className={b.id === current.id ? 'opacity-100' : 'opacity-30'} />
              <span className="min-w-0 flex-1 truncate">{b.title}</span>
              {b.uncommitted > 0 && (
                <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                  {b.uncommitted}
                </span>
              )}
            </DropdownMenuItem>
          ))}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Newest first or oldest first: the capture list's order, kept across restarts. */
function CaptureSortMenu({
  dateSort,
  onDateSort,
}: {
  dateSort: DateSort;
  onDateSort: (d: DateSort) => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            variant="ghost"
            size="sm"
            className="h-7 gap-1.5 rounded-sm px-2 text-sm font-normal text-muted-foreground"
            title="Show the newest or the oldest prompts first"
          />
        }
      >
        {dateSort === 'newest' ? (
          <ArrowDownIcon className="size-3.5" />
        ) : (
          <ArrowUpIcon className="size-3.5" />
        )}
        {SORT_LABELS[dateSort]}
        <ChevronDownIcon className="size-3.5 opacity-60" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-44">
        {SORT_OPTIONS.map(o => (
          <DropdownMenuItem
            key={o}
            onClick={() => onDateSort(o)}
            className={dateSort === o ? 'font-medium' : ''}
          >
            {o === 'newest' ? <ArrowDownIcon /> : <ArrowUpIcon />}
            <span className="min-w-0 flex-1 truncate">{SORT_LABELS[o]}</span>
            {dateSort === o && <CheckIcon className="size-3.5 shrink-0" />}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function CaptureViewMenu({
  sourceFilter,
  onSourceFilter,
  query,
  onQuery,
  favOnly,
  onFavOnly,
}: {
  sourceFilter: SourceFilter;
  onSourceFilter: (s: SourceFilter) => void;
  query: string;
  onQuery: (q: string) => void;
  favOnly: boolean;
  onFavOnly: (v: boolean) => void;
}) {
  const narrowed = sourceFilter !== 'all' || query.trim() !== '' || favOnly;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <button
            type="button"
            className={cn(topBarCellClass, narrowed && 'bg-row-selected hover:bg-row-selected')}
            title="Search, favourites, and source"
          />
        }
      >
        <ToolbarSegment label="View" active={narrowed} className="pointer-events-none">
          <FilterIcon className="size-4 shrink-0 opacity-70" />
          <span className="min-w-0 truncate">View</span>
          <ChevronDownIcon className="size-4 shrink-0 opacity-50" />
        </ToolbarSegment>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-64">
        <div className="p-1">
          <Input
            className="h-8 text-sm"
            placeholder="Search prompts"
            value={query}
            autoFocus
            onKeyDown={e => e.stopPropagation()}
            onChange={e => onQuery(e.target.value)}
          />
        </div>
        <DropdownMenuSeparator />
        <DropdownMenuItem onClick={() => onFavOnly(!favOnly)}>
          <StarIcon className={favOnly ? 'fill-yellow-400 text-yellow-400' : undefined} />
          <span className="min-w-0 flex-1 truncate">Favourites</span>
          {favOnly && <CheckIcon className="size-3.5 shrink-0" />}
        </DropdownMenuItem>
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <LayersIcon />
            <span className="min-w-0 flex-1 truncate">Source</span>
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent className="w-56">
            {SOURCE_OPTIONS.map(o => (
              <DropdownMenuItem
                key={o}
                onClick={() => onSourceFilter(o)}
                className={sourceFilter === o ? 'font-medium' : ''}
              >
                <SourceMark source={o} />
                <span className="min-w-0 flex-1 truncate">{sourceFilterLabel(o)}</span>
                {sourceFilter === o && <CheckIcon className="size-3.5 shrink-0" />}
              </DropdownMenuItem>
            ))}
          </DropdownMenuSubContent>
        </DropdownMenuSub>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** A tool's own mark in menus; "All" has none of its own. */
function SourceMark({ source }: { source: SourceFilter }) {
  if (source === 'all') return <FilterIcon className="size-4 shrink-0 opacity-70" />;
  return <SourceLogo source={source} />;
}

const captureThreadContentClass = 'mx-auto flex w-full max-w-3xl flex-col gap-4 px-4 pt-2 pb-12';

/**
 * The capture thread. Oldest first it reads as a log: it opens on the newest
 * prompt at the bottom and stays there as new ones arrive, unless the reader
 * has scrolled up. Newest first it opens at the top, where new ones arrive.
 */
function CaptureThread({
  newestFirst,
  children,
}: {
  newestFirst: boolean;
  children: React.ReactNode;
}) {
  if (newestFirst) return <CaptureThreadNewestFirst>{children}</CaptureThreadNewestFirst>;
  return (
    <StickToBottom
      className="relative min-h-0 flex-1 overflow-y-hidden"
      initial="smooth"
      resize="smooth"
      role="log"
    >
      <StickToBottom.Content className={captureThreadContentClass}>
        {children}
      </StickToBottom.Content>
      <ScrollToNewest />
    </StickToBottom>
  );
}

/** Newest first: a plain list from the top, with a way back up once scrolled away. */
function CaptureThreadNewestFirst({ children }: { children: React.ReactNode }) {
  const ref = React.useRef<HTMLDivElement>(null);
  const [atTop, setAtTop] = React.useState(true);
  return (
    <div className="relative min-h-0 flex-1">
      <div
        ref={ref}
        role="log"
        className="absolute inset-0 overflow-y-auto"
        onScroll={e => setAtTop(e.currentTarget.scrollTop < 8)}
      >
        <div className={captureThreadContentClass}>{children}</div>
      </div>
      {!atTop && (
        <ScrollToNewestButton
          direction="up"
          onClick={() => ref.current?.scrollTo({ top: 0, behavior: 'smooth' })}
        />
      )}
    </div>
  );
}

function ScrollToNewest() {
  const { isAtBottom, scrollToBottom } = useStickToBottomContext();
  if (isAtBottom) return null;
  return <ScrollToNewestButton direction="down" onClick={() => void scrollToBottom()} />;
}

function ScrollToNewestButton({
  direction,
  onClick,
}: {
  direction: 'up' | 'down';
  onClick: () => void;
}) {
  return (
    <Button
      type="button"
      variant="outline"
      size="icon"
      aria-label="Scroll to the newest prompt"
      className={cn(
        'absolute left-[50%] translate-x-[-50%] rounded-full dark:bg-background dark:hover:bg-muted',
        direction === 'up' ? 'top-4' : 'bottom-4'
      )}
      onClick={onClick}
    >
      {direction === 'up' ? (
        <ArrowUpIcon className="size-4" />
      ) : (
        <ArrowDownIcon className="size-4" />
      )}
    </Button>
  );
}

/** The "…" at the end of a branch row - the same menu right-click opens. */
function BranchRowMenuButton({ onOpen }: { onOpen: (at: MenuAt) => void }) {
  return (
    <button
      type="button"
      aria-label="Branch actions"
      className="ml-1 flex size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:bg-muted hover:text-foreground"
      onPointerDown={e => e.stopPropagation()}
      onClick={e => {
        e.stopPropagation();
        e.preventDefault();
        onOpen(menuAtElement(e.currentTarget));
      }}
    >
      <MoreHorizontalIcon className="size-3.5" />
    </button>
  );
}

function pathParts(path: string) {
  return path.split(/[/\\]/).filter(Boolean);
}

/** Match a folder to git status across slash style and Windows case. */
function pathKey(path: string) {
  return pathParts(path).join('/').toLowerCase();
}

/**
 * Repository name for each folder. A parent hint is added only when another
 * folder has the same name, and only enough of it to tell them apart.
 */
function repoLabels(folders: string[]) {
  const parts = folders.map(pathParts);
  return folders.map((path, i) => {
    const mine = parts[i];
    const name = mine[mine.length - 1] || path;
    const twins = parts.filter(p => (p[p.length - 1] || '') === name);
    if (twins.length < 2) return { path, name, hint: null as string | null };
    for (let n = 2; n <= mine.length; n++) {
      const tail = mine.slice(-n);
      const key = tail.join('\0');
      const clashes = twins.filter(p => p.slice(-n).join('\0') === key);
      if (clashes.length === 1) {
        const hint = tail.slice(0, -1).join(' / ');
        return { path, name, hint: hint || null };
      }
    }
    return { path, name, hint: null as string | null };
  });
}

function changeLabel(count: number, conflicted: boolean) {
  const changes = count === 1 ? '1 uncommitted change' : `${count} uncommitted changes`;
  return conflicted ? `${changes}, including conflicts` : changes;
}

/** Count of uncommitted files. Stays put when the repository name is long. */
function ChangeBadge({ count, conflicted }: { count: number; conflicted?: boolean }) {
  if (count <= 0) return null;
  return (
    <span
      className={cn(
        'inline-flex shrink-0 items-center gap-1 self-center rounded-full px-1.5 py-0.5 text-xs font-semibold whitespace-nowrap tabular-nums leading-none',
        conflicted ? 'bg-destructive/15 text-destructive!' : 'bg-gh-modified/15 text-gh-modified!'
      )}
    >
      <span
        className={cn('size-2 rounded-full', conflicted ? 'bg-destructive' : 'bg-gh-modified')}
        aria-hidden
      />
      {count > 99 ? '99+' : count}
    </span>
  );
}

/** The Repos tab: every repository on the list. Git works in whichever is picked. */
function RepoList({
  repos,
  folder,
  statuses,
  current,
  projects,
  collapsed,
  onFolder,
  onMenu,
  onAdd,
}: {
  repos: string[];
  folder: string;
  statuses: RepoMenuStatus[];
  /** Live status of the open repository, ahead of the list's snapshot. */
  current: GitInfo | null;
  projects: Project[];
  collapsed: boolean;
  onFolder: (f: string) => void;
  /** Right-click or "…" on a repository: reveal, open in an editor, add to a project. */
  onMenu: (folder: string, at: MenuAt) => void;
  onAdd: () => void;
}) {
  const statusOf = (path: string): RepoMenuStatus | undefined => {
    const key = pathKey(path);
    if (current && pathKey(current.folder) === key) {
      return {
        folder: current.folder,
        changed: current.isRepo ? current.changed : 0,
        conflicted: current.conflicted ?? 0,
        missing: current.missing === true,
      };
    }
    return statuses.find(s => pathKey(s.folder) === key);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-px px-2 pt-2">
      {repoLabels(repos).map(r => {
        const selected = pathKey(r.path) === pathKey(folder);
        const status = statusOf(r.path);
        const owner = projectOfRepo(projects, r.path);
        const changes =
          status && status.changed > 0 ? changeLabel(status.changed, status.conflicted > 0) : null;
        const title = [
          r.name,
          r.hint ? `in ${r.hint}` : null,
          owner ? `monitored by ${owner.name}` : 'not in a project',
          status?.missing ? 'Folder is missing' : null,
          changes,
        ]
          .filter(Boolean)
          .join(' · ');
        return (
          <div key={r.path} className="flex items-center">
            <button
              type="button"
              title={title}
              aria-pressed={selected}
              className={cn(
                sidebarItemClass,
                'min-w-0 flex-1',
                selected && 'bg-sidebar-accent font-medium hover:bg-sidebar-accent'
              )}
              onClick={() => onFolder(r.path)}
              onContextMenu={e => {
                e.preventDefault();
                onMenu(r.path, { x: e.clientX, y: e.clientY });
              }}
            >
              <FolderGit2Icon className="size-4 shrink-0 opacity-70" />
              <span className="flex min-w-0 flex-1 items-baseline gap-1.5">
                <span className="truncate">{r.name}</span>
                <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
                  {owner ? owner.name : 'No project'}
                  {r.hint ? ` · in ${r.hint}` : ''}
                </span>
              </span>
              {status?.missing ? (
                <span className="shrink-0 text-[11px] font-medium text-destructive">Missing</span>
              ) : (
                <ChangeBadge
                  count={status?.changed ?? 0}
                  conflicted={(status?.conflicted ?? 0) > 0}
                />
              )}
            </button>
            {!collapsed && <BranchRowMenuButton onOpen={at => onMenu(r.path, at)} />}
          </div>
        );
      })}
      <button
        type="button"
        title="Add a repository"
        className={cn(sidebarItemClass, 'text-muted-foreground')}
        onClick={onAdd}
      >
        <PlusIcon className="size-4 shrink-0 opacity-70" />
        <span className="min-w-0 flex-1 truncate">Add repository</span>
      </button>
    </div>
  );
}

/** The Repos side's prompt while GitHub is not connected: push, fetch and clone need it. */
function GithubConnectNotice({ github }: { github: ReturnType<typeof useGithubConnect> }) {
  return (
    <div className="m-2 flex shrink-0 flex-col gap-2 rounded-lg border bg-muted/30 p-3">
      <div>
        <p className="text-sm font-medium">Connect GitHub</p>
        <p className="text-xs text-muted-foreground">
          Push, fetch and clone private repositories with your GitHub account.
        </p>
      </div>
      {github.device ? (
        <div className="flex items-center gap-2">
          <code
            className="rounded border bg-background px-2 py-1 font-mono text-xs tracking-wider"
            title="Enter this code on GitHub - it is on your clipboard"
          >
            {github.device.userCode}
          </code>
          <Button variant="ghost" size="sm" onClick={github.cancelOauth}>
            Cancel
          </Button>
        </div>
      ) : (
        <Button size="sm" disabled={github.busy} onClick={() => void github.startOauth()}>
          {github.busy ? 'Opening browser…' : 'Connect GitHub'}
        </Button>
      )}
    </div>
  );
}
