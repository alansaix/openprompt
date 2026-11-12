import * as React from 'react';
import { toast } from 'sonner';
import {
  ArrowDownToLineIcon,
  BookOpenIcon,
  ChartColumnIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  GitBranchIcon,
  GitMergeIcon,
  GitPullRequestIcon,
  FileText,
  FilterIcon,
  FolderIcon,
  InboxIcon,
  WaypointsIcon,
  LockIcon,
  MoreHorizontalIcon,
  PlusIcon,
  RefreshCwIcon,
  StarIcon,
  Trash2Icon,
  UploadIcon,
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
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { FileDiff } from '@/components/diff-sheet';
import { LockedProject } from '@/components/locked-project';
import { NotchCard } from '@/components/notch-card';
import { UpdateCard } from '@/components/update-card';
import { SetupProgressRing } from '@/components/setup-progress';
import { AppUserMenu, type AppUser } from '@/components/app-user-menu';
import { GetProButton } from '@/components/get-pro-button';
import {
  ProjectListPanel,
  ProjectPickerTrigger,
  ResizableToolbarSegment,
  ToolbarSegment,
  ToolbarSegmentCell,
  topBarCellClass,
  useToolbarGitSegmentWidths,
  useCollapsedNavWidth,
  useWorkspaceSidebarWidth,
  useGitFilesWidth,
} from '@/components/project-picker';
import type { GuideTab } from '@/lib/guide-steps';
import { openChat } from '@/lib/terminals';
import { useDraft } from '@/lib/use-draft';
import { modelLabel } from '@/lib/usage';
import { capturePromptIsWide } from '@/lib/prompt-format';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { cn } from '@/lib/utils';
import type { View } from '@/components/app-sidebar';
import { AgentChatsPane, AgentCliRail } from '@/components/workspace/agent-chats-pane';
import { AgentTabs } from '@/components/workspace/agent-terminals';
import { ConnectionsNav } from '@/components/workspace/connections-nav';
import { CapturePromptPreview } from '@/components/workspace/capture-prompt-text';
import { CAPTURES_PANE_NAME, groupCaptures } from '@/components/workspace/capture-sessions';
import { ChangesPane } from '@/components/workspace/changes-pane';
import {
  AgentModePane,
  CommitDetailPane,
  PromptDiffPane,
} from '@/components/workspace/detail-panes';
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
  type MenuEntry,
} from '@/components/workspace/git-actions';
import { UsagePane } from '@/components/workspace/usage-pane';
import {
  SORT_LABELS,
  SORT_OPTIONS,
  SOURCE_LABELS,
  SOURCE_OPTIONS,
} from '@/components/workspace/prompts-pane';
import { Message, MessageContent } from '@/components/ai-elements/message';
import {
  PaneEmpty,
  folderBasename,
  sidebarItemClass,
  sourceMeta,
  type DateSort,
  type SourceFilter,
} from '@/components/workspace/shared';
import {
  getChanges,
  gitAction,
  gitBranches,
  gitCompare,
  gitCommitFileDiff,
  gitFileDiff,
  gitInitExisting,
  gitInfo,
  gitLog,
  gitProject,
  githubStatus,
  deletePrompts,
  openUrl,
  projectFolders,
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
  type GitHubStatus,
  type GitInfo,
  type Project,
  type Prompt,
  type Store,
  type UsagePrompt,
} from '@/store';

/**
 * Popups that live in a body portal, so a click in one lands outside whatever
 * opened it. Dialogs and sheets come in on `role="dialog"`.
 */
const PORTALED_POPUP = [
  '[role="dialog"]',
  '[role="menu"]',
  '[role="listbox"]',
  '[data-slot="select-content"]',
  '[data-slot="dropdown-menu-content"]',
  '[data-slot="dropdown-menu-sub-content"]',
  '[data-slot="hover-card-content"]',
  '[data-slot="tooltip-content"]',
].join(',');

export type WorkspaceTab = 'changes' | 'history';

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
  project: Project;
  projects: Project[];
  user?: AppUser;
  onView: (v: View) => void;
  /** Opens Settings on the section where agent CLIs are connected. */
  onOpenAgentSettings: () => void;
  onSignOut: () => void | Promise<void>;
  onSelectProject: (id: string) => void;
  onCreateProject: (name: string, folders: string[]) => void;
  onDeleteProject: (id: string) => void;
  onOpenContext: (id: string) => void;
  prompts: (Prompt & { project: string })[];
  /** Unfiltered - the chat history must not shrink when the thread is filtered. */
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
  /** Over the plan's project cap — Git, Agent, and settings are blocked. */
  locked?: boolean;
  store: Store;
  onResumeOnboarding: () => void;
  /** The tab the welcome guide is on, if it is on one. */
  guideTab?: GuideTab;
};

/** GitHub Desktop–style workspace: branch bar, Prompts/Changes, and a full diff. */
export function ProjectWorkspace({
  project,
  projects,
  user,
  onView,
  onOpenAgentSettings,
  onSignOut,
  onSelectProject,
  onCreateProject,
  onDeleteProject,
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
  locked = false,
  store,
  onResumeOnboarding,
  guideTab,
}: Props) {
  const folders = React.useMemo(() => projectFolders(project), [project]);
  const rules = useTeamRules();
  const [folder, setFolder] = React.useState(folders[0] ?? '');
  const [info, setInfo] = React.useState<GitInfo | null>(null);
  const [repoStatuses, setRepoStatuses] = React.useState<RepoMenuStatus[]>([]);
  const repoStatusGen = React.useRef(0);
  const repoProject = React.useRef(project.id);
  const [branches, setBranches] = React.useState<GitBranches | null>(null);
  const [commits, setCommits] = React.useState<GitCommit[]>([]);
  const [unticked, setUnticked] = React.useState<ReadonlySet<string>>(new Set());
  const [openPath, setOpenPath] = React.useState('');
  const [diff, setDiff] = React.useState<GitFileDiffResult | null>(null);
  const [diffLoading, setDiffLoading] = React.useState(false);
  const [openCommit, setOpenCommit] = React.useState<GitCommit | null>(null);
  const [selectedPrompt, setSelectedPrompt] = React.useState<Prompt | null>(null);
  const [selectedAgentChatId, setSelectedAgentChatId] = React.useState<string | null>(null);
  const [viewingCaptures, setViewingCaptures] = React.useState(true);
  const [agentChatsRefresh, setAgentChatsRefresh] = React.useState(0);
  const [agentLiveClearKey, setAgentLiveClearKey] = React.useState(0);
  const [agentForgetChatId, setAgentForgetChatId] = React.useState<string | null>(null);
  const [agentShowUsage, setAgentShowUsage] = React.useState(false);
  const [agentShowSettings, setAgentShowSettings] = React.useState(false);
  const [promptChanges, setPromptChanges] = React.useState<FileChange[]>([]);
  const [promptBusy, setPromptBusy] = React.useState(false);
  // Kept across tab switches, per project folder - same reason as the composer.
  const [summary, setSummary] = useDraft(`commit-summary:${project.id}:${folder}`);
  const [description, setDescription] = useDraft(`commit-body:${project.id}:${folder}`);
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
  const [gh, setGh] = React.useState<GitHubStatus | null>(null);
  const [projectPickerOpen, setProjectPickerOpen] = React.useState(false);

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
  const { width: collapsedNavWidth, onResizePointerDown: onCollapsedNavResize } =
    useCollapsedNavWidth();
  const navWidth = navOpen ? sidebarWidth : collapsedNavWidth;
  const onNavResize = navOpen ? onResizePointerDown : onCollapsedNavResize;
  const { width: gitFilesWidth, onResizePointerDown: onGitFilesResize } =
    useGitFilesWidth(navWidth);
  const { branchWidth, fetchWidth, actionWidth, onBranchResize, onFetchResize, onActionResize } =
    useToolbarGitSegmentWidths();

  const projectPickerProps = {
    projects,
    selectedId: project.id,
    open: projectPickerOpen,
    onOpenChange: setProjectPickerOpen,
    onSelect: onSelectProject,
    onCreate: onCreateProject,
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

  React.useEffect(() => {
    setViewingCaptures(true);
  }, [project.id]);

  React.useEffect(() => {
    if (viewingCaptures) setAgentShowSettings(false);
    else setAgentShowUsage(false);
  }, [viewingCaptures]);

  React.useEffect(() => {
    setSelectedPrompt(null);
    setSelectedAgentChatId(null);
    setOpenPath('');
    setOpenCommit(null);
    setDiff(null);
    setUnticked(new Set());
  }, [project.id, folder]);

  // Passed to the Agent Mode pane, which keys effects off them. The 2s store
  // poll re-renders this component; an inline closure would re-run those effects
  // on every tick, reloading the open chat behind a spinner each time.
  /**
   * A saved chat picked in the sidebar, or the agent settings (which live in the
   * chat), open the chat tab. Nothing else does: it is not open by default.
   */
  const showChatTab = React.useCallback(() => openChat(project.id), [project.id]);
  const selectAgentChat = React.useCallback(
    (id: string | null) => {
      setSelectedAgentChatId(id);
      setViewingCaptures(false);
      setPane('chat');
      showChatTab();
    },
    [showChatTab]
  );
  const agentContextChanged = React.useCallback(() => setAgentChatsRefresh(n => n + 1), []);

  /** Which pane fills the main column. The sidebar buttons switch between them. */
  // The usage and agent-settings panels overlay the chat, so a click anywhere
  // else dismisses them - they are panels, not a mode you have to exit.
  React.useEffect(() => {
    if (!agentShowUsage && !agentShowSettings) return;
    const close = () => {
      setAgentShowUsage(false);
      setAgentShowSettings(false);
    };
    const onDown = (e: PointerEvent) => {
      const el = e.target as Element | null;
      if (el?.closest('[data-agent-panel],[data-agent-panel-toggle]')) return;
      // A popup opened from inside the panel is not "outside": it is portaled to
      // the body, so closing on it unmounts the control before it commits the
      // pick - which is how choosing a pipeline model saved nothing.
      if (el?.closest(PORTALED_POPUP)) return;
      close();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') close();
    };
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('pointerdown', onDown, true);
      document.removeEventListener('keydown', onKey);
    };
  }, [agentShowUsage, agentShowSettings]);

  const [pane, setPane] = React.useState<'chat' | 'git' | 'usage' | 'prompt'>('chat');
  const gitOpen = pane === 'git';
  const togglePane = (next: 'git' | 'usage') => setPane(p => (p === next ? 'chat' : next));
  const usageOpen = pane === 'usage';
  /** Where the prompt pane's Back goes: the chat, or the Usage tab it was opened from. */
  const [promptFrom, setPromptFrom] = React.useState<'chat' | 'usage'>('chat');
  // Switching project or folder drops the open prompt; go back rather than show nothing.
  React.useEffect(() => {
    if (pane === 'prompt' && !selectedPrompt) setPane(promptFrom);
  }, [pane, selectedPrompt, promptFrom]);
  const capturesOpen = viewingCaptures && !gitOpen && !usageOpen;
  // The welcome guide describes a tab with that tab open behind it.
  React.useEffect(() => {
    if (!guideTab) return;
    setViewingCaptures(guideTab === 'captures');
    setPane(guideTab === 'git' || guideTab === 'usage' ? guideTab : 'chat');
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
          branch: u.branch ?? undefined,
          commit: u.head ?? undefined,
        }
      );
      setPromptFrom('usage');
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
    if (folderKey.split('\0').filter(Boolean).length < 2) return;
    const ticket = ++repoStatusGen.current;
    gitProject(project.id)
      .then(g => {
        if (ticket !== repoStatusGen.current) return;
        setRepoStatuses(
          (g.repos ?? []).map(r => ({
            folder: r.folder,
            changed: r.isRepo ? r.changed : 0,
            conflicted: r.conflicted ?? 0,
            missing: r.missing === true,
          }))
        );
      })
      .catch(() => {});
  }, [folderKey, project.id]);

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
    // Git status is a handful of console programs. Running them on Captures,
    // Notes, or Usage flashed those windows and turned the pointer into the
    // busy cursor. The Git tab is the one that shows this.
    if (!gitOpen) return;
    refresh();
    const t = setInterval(() => void windowOnScreen().then(on => on && refresh()), 5000);
    return () => clearInterval(t);
  }, [refresh, gitOpen]);

  React.useEffect(() => {
    if (repoProject.current === project.id) return;
    repoProject.current = project.id;
    setRepoStatuses([]);
  }, [project.id]);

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
  /** Only while Captures is the open pane, so it does not sit on top of a chat. */
  const activeSession = viewingCaptures ? (captureSessions[0] ?? null) : null;

  /** The session's captures, narrowed by the filter - the session list stays whole. */
  const shownIds = React.useMemo(() => new Set(prompts.map(p => p.id)), [prompts]);
  const ideTurnOrder = React.useMemo(
    () => (activeSession?.items ?? []).filter(p => shownIds.has(p.id)),
    [activeSession, shownIds]
  );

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
  const openFolderMenu = (f: string, at: MenuAt) =>
    openMenu(
      at,
      projectFolderEntries(f, editorRows, {
        isRepo: f === folder ? isRepo : true,
        onInitRepo: () => run('init', () => gitInitExisting(f), 'Repository initialized'),
        onManage: () => onOpenContext(project.id),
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
      gitCompare(folder, branch, name)
        .then(setCompare)
        .catch(e => {
          setCompare(null);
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

  const captureCount = captureSessions[0]?.items.length ?? 0;

  /** IDE captures as conversation turns - the same thread, never a second window. */
  const idePromptTurns =
    locked || !activeSession ? null : (
      <>
        <div className="flex justify-end">
          <Button
            variant="ghost"
            size="sm"
            className="h-7 gap-1.5 rounded-sm px-2 text-sm font-normal text-muted-foreground hover:text-destructive"
            title={rules.can('deletePrompts') ? 'Delete all captures' : LOCKED_BY_TEAM}
            disabled={!rules.can('deletePrompts')}
            onClick={() => setConfirmCaptureDelete(activeSession.id)}
          >
            <Trash2Icon className="size-3.5" />
            Delete
          </Button>
        </div>
        {ideTurnOrder.length === 0 && (
          <p className="text-xs text-muted-foreground">No captures match this filter.</p>
        )}
        {ideTurnOrder.length > 0 && hasOlder && (
          <div className="flex justify-center pb-1">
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
        )}
        {ideTurnOrder.map(p => {
          const wide = capturePromptIsWide(p.text);
          return (
            <React.Fragment key={p.id}>
              <Message from="user" className="mr-auto ml-0 justify-start">
                <MessageContent className={cn('group-[.is-user]:ml-0', wide && 'w-full')}>
                  <span className="mb-1 flex items-center gap-2 text-xs text-muted-foreground">
                    <span className="flex min-w-0 items-center gap-1.5">
                      <SourceMark source={(p.source || '').trim().toLowerCase() as SourceFilter} />
                      <span className="font-medium text-foreground">
                        {sourceMeta(p.source).label}
                      </span>
                      {p.model && (
                        <span className="max-w-48 shrink-0 truncate" title={p.model}>
                          {modelLabel(p.model)}
                        </span>
                      )}
                      <span className="truncate">{new Date(p.at).toLocaleString()}</span>
                    </span>
                    <button
                      type="button"
                      aria-pressed={!!p.favorite}
                      aria-label={p.favorite ? 'Unfavourite' : 'Favourite'}
                      className={p.favorite ? 'text-foreground' : 'hover:text-foreground'}
                      onClick={() => onToggleFavorite(p.id, !p.favorite)}
                    >
                      {p.favorite ? '★' : '☆'}
                    </button>
                  </span>
                  {/* Always stated, and above the prompt, so a long capture cannot hide it. */}
                  <button
                    type="button"
                    title="Open the file changes"
                    className={cn(
                      'flex w-full items-center gap-2 rounded-md border px-2.5 py-1.5 text-left text-xs transition-colors',
                      (p.changes ?? 0) > 0
                        ? 'border-border bg-background text-foreground hover:bg-muted'
                        : 'border-transparent text-muted-foreground hover:bg-background/80 hover:text-foreground'
                    )}
                    onClick={() => {
                      setSelectedPrompt(p);
                      setPromptFrom('chat');
                      setPane('prompt');
                    }}
                  >
                    <FileText className="size-3.5 shrink-0" />
                    <span className="min-w-0">
                      <span className={(p.changes ?? 0) > 0 ? 'font-medium' : undefined}>
                        {p.changes ?? 0} file{p.changes === 1 ? '' : 's'} changed
                      </span>
                      {p.revertedChanges ? (
                        <span className="font-normal text-muted-foreground">
                          {' '}
                          · {p.revertedChanges} reverted
                        </span>
                      ) : null}
                    </span>
                  </button>
                  <CapturePromptPreview text={p.text} />
                </MessageContent>
              </Message>
            </React.Fragment>
          );
        })}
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
            <div className="z-10 flex w-full min-w-0 shrink-0 items-stretch border-r bg-sidebar sm:w-[var(--workspace-sidebar-width)] sm:min-w-[var(--workspace-sidebar-width)]">
              <div className={cn('min-w-0 flex-1', !navOpen && 'sm:hidden')}>
                <ProjectPickerTrigger {...projectPickerProps} />
              </div>
              {!navOpen && (
                <button
                  type="button"
                  title={project.name}
                  aria-label={project.name}
                  className="mx-auto hidden size-8 items-center justify-center rounded-md text-sidebar-foreground hover:bg-sidebar-accent sm:flex"
                  onClick={() => {
                    setNavOpen(true);
                    setProjectPickerOpen(true);
                  }}
                >
                  <BookOpenIcon className="size-4 opacity-70" />
                </button>
              )}
            </div>
          </div>

          {/* One bar: git on the left, surface and account on the right. */}
          <div className="flex min-w-0 flex-1 items-stretch border-t sm:border-t-0">
            <div
              className={
                'min-w-0 flex-1 items-stretch overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden ' +
                (gitOpen && !locked ? 'flex' : 'hidden')
              }
            >
              {/* The first cell sits over the file list and shares its width. */}
              {folders.length > 1 && (
                <ResizableToolbarSegment
                  segmentWidth={gitFilesWidth}
                  onResizePointerDown={onGitFilesResize}
                  className="hidden sm:block"
                >
                  <FolderPicker
                    folders={folders}
                    folder={folder}
                    statuses={repoStatuses}
                    current={info}
                    onOpen={loadRepoStatuses}
                    onFolder={setFolder}
                    onMenu={openFolderMenu}
                  />
                </ResizableToolbarSegment>
              )}

              {folders.length > 0 && isRepo ? (
                <>
                  <ResizableToolbarSegment
                    segmentWidth={folders.length > 1 ? branchWidth : gitFilesWidth}
                    onResizePointerDown={folders.length > 1 ? onBranchResize : onGitFilesResize}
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
                          compact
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
                      <DropdownMenuContent align="start" className="max-h-96 w-72 overflow-y-auto">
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
                                  <span className="truncate">{b.name}</span>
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
                      title="git fetch --all --prune"
                      onClick={() => run('fetch', () => gitAction(folder, 'fetch'), 'Fetched')}
                    >
                      <ToolbarSegment
                        compact
                        label="Fetch origin"
                        className="pointer-events-none w-full"
                      >
                        <RefreshCwIcon
                          className={`size-4 shrink-0 opacity-70 ${busy === 'fetch' ? 'animate-spin' : ''}`}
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
                        <ToolbarSegment
                          compact
                          label="Pull origin"
                          className="pointer-events-none w-full"
                        >
                          <ArrowDownToLineIcon className="size-4 shrink-0 opacity-70" />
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
                          compact
                          label="Push origin"
                          className="pointer-events-none w-full"
                        >
                          <UploadIcon className="size-4 shrink-0 opacity-70" />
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
                          compact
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
                  <ToolbarSegment compact label="Repository" className="pointer-events-none w-full">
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
            {pane === 'chat' && !locked && (
              <div className="flex min-w-0 flex-1 items-stretch overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
                {viewingCaptures ? (
                  <>
                    <ConnectionsNav showAgents={false} onOpenSettings={onOpenAgentSettings} />
                    <CaptureViewMenu
                      sourceFilter={sourceFilter}
                      onSourceFilter={onSourceFilter}
                      dateSort={dateSort}
                      onDateSort={onDateSort}
                      query={query}
                      onQuery={onQuery}
                      favOnly={favOnly}
                      onFavOnly={onFavOnly}
                      usageOpen={agentShowUsage}
                      onToggleUsage={() => {
                        setAgentShowUsage(v => !v);
                        setAgentShowSettings(false);
                      }}
                    />
                    <button
                      type="button"
                      disabled={scanning}
                      className={topBarCellClass}
                      title="Read your IDE sessions again and add any prompts, file changes or usage that were missed"
                      onClick={onRescan}
                    >
                      <ToolbarSegment compact label="Rescan" className="pointer-events-none">
                        <RefreshCwIcon
                          className={cn('size-4 shrink-0 opacity-70', scanning && 'animate-spin')}
                        />
                        <span className="min-w-0 truncate">
                          {scanning ? 'Scanning…' : 'Rescan'}
                        </span>
                      </ToolbarSegment>
                    </button>
                  </>
                ) : (
                  <ConnectionsNav showIdes={false} onOpenSettings={onOpenAgentSettings} />
                )}
              </div>
            )}
            {/* ml-auto: the roster and git chrome come and go, this cluster never moves. */}
            <div className="ml-auto flex shrink-0 items-center gap-2 px-2">
              <SetupProgressRing store={store} onResume={onResumeOnboarding} />
              <GetProButton />
              <AppUserMenu user={user} onView={onView} onSignOut={onSignOut} align="end" />
            </div>
          </div>
        </div>

        {/* Sidebar stays mounted when locked so the project list isn't covered. */}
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
                !navOpen &&
                  !projectPickerOpen &&
                  'sm:px-1 sm:[&_button]:justify-center sm:[&_button]:px-0 sm:[&_span]:hidden'
              )}
            >
              {projectPickerOpen && navOpen ? (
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
              ) : (
                <AgentChatsPane
                  showHistory={false}
                  entrySelected={!viewingCaptures && pane === 'chat'}
                  onOpen={() => {
                    setViewingCaptures(false);
                    setPane('chat');
                  }}
                  captureSelected={capturesOpen}
                  actions={
                    <>
                      <button
                        type="button"
                        aria-pressed={capturesOpen}
                        className={cn(
                          sidebarItemClass,
                          capturesOpen && 'bg-sidebar-accent hover:bg-sidebar-accent'
                        )}
                        title={
                          capturesOpen
                            ? 'Hide captures'
                            : 'Prompts from Agent Mode, Cursor, Claude, and other IDEs'
                        }
                        onClick={() => {
                          if (capturesOpen) {
                            setViewingCaptures(false);
                            setPane('chat');
                          } else {
                            setViewingCaptures(true);
                            setSelectedAgentChatId(null);
                            setPane('chat');
                          }
                        }}
                      >
                        <InboxIcon className="size-4 shrink-0 opacity-70" />
                        <span className="min-w-0 flex-1 truncate">{CAPTURES_PANE_NAME}</span>
                        {captureCount > 0 ? (
                          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                            {captureCount}
                          </span>
                        ) : null}
                      </button>
                      <button
                        type="button"
                        aria-pressed={gitOpen}
                        className={cn(
                          sidebarItemClass,
                          gitOpen && 'bg-sidebar-accent hover:bg-sidebar-accent'
                        )}
                        title={gitOpen ? 'Hide changes' : 'Changes and history'}
                        onClick={() => togglePane('git')}
                      >
                        <GitBranchIcon className="size-4 shrink-0 opacity-70" />
                        <span className="min-w-0 flex-1 truncate">Git</span>
                        {isRepo && files.length > 0 ? (
                          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                            {files.length}
                          </span>
                        ) : null}
                      </button>
                      <button
                        type="button"
                        aria-pressed={usageOpen || (pane === 'prompt' && promptFrom === 'usage')}
                        className={cn(
                          sidebarItemClass,
                          (usageOpen || (pane === 'prompt' && promptFrom === 'usage')) &&
                            'bg-sidebar-accent hover:bg-sidebar-accent'
                        )}
                        title={
                          usageOpen
                            ? 'Hide usage'
                            : 'AI tool usage across this project - by tool, branch and commit'
                        }
                        onClick={() => togglePane('usage')}
                      >
                        <ChartColumnIcon className="size-4 shrink-0 opacity-70" />
                        <span className="min-w-0 flex-1 truncate">Usage</span>
                      </button>
                    </>
                  }
                  projectId={project.id}
                  selectedId={selectedAgentChatId}
                  onSelect={selectAgentChat}
                  refreshKey={agentChatsRefresh}
                  onLiveCleared={() => {
                    setAgentForgetChatId(null);
                    setAgentLiveClearKey(n => n + 1);
                  }}
                  onDeleted={id => {
                    setSelectedAgentChatId(cur => (cur === id ? null : cur));
                    setAgentForgetChatId(id);
                    setAgentLiveClearKey(n => n + 1);
                  }}
                />
              )}
            </div>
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
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label="Resize sidebar"
              title="Drag to resize sidebar"
              className="absolute top-0 -right-1 z-20 hidden h-full w-2 cursor-col-resize touch-none hover:bg-primary/25 active:bg-primary/40 sm:block"
              onPointerDown={onNavResize}
            />
          </div>

          {/* Right: locked notice, agent pipeline, prompts, or git detail */}
          <div className="hidden min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background sm:flex">
            {locked ? (
              <LockedProject project={project} onDelete={onDeleteProject} />
            ) : (
              <>
                {pane === 'prompt' && selectedPrompt ? (
                  <div className="flex min-h-0 flex-1 flex-col">
                    <PromptDiffPane
                      prompt={selectedPrompt}
                      changes={promptChanges}
                      busy={promptBusy}
                      backLabel={promptFrom === 'usage' ? 'Usage' : 'Captures'}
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
                {/* Kept mounted behind a prompt opened from it, so Back finds its filters. */}
                {(usageOpen || (pane === 'prompt' && promptFrom === 'usage')) && (
                  <div
                    className={cn('min-h-0 min-w-0 flex-1 flex-col', usageOpen ? 'flex' : 'hidden')}
                  >
                    <UsagePane projectId={project.id} onOpenPrompt={openPromptFromUsage} />
                  </div>
                )}
                <div
                  className={cn(
                    'min-h-0 min-w-0 flex-1 flex-col overflow-hidden',
                    pane === 'chat' ? 'flex' : 'hidden'
                  )}
                >
                  {/* The Workbench: the chat and agent CLIs, each opened as a tab from the
                      strip. Captures shares this pane and does not show those tabs. */}
                  <AgentTabs
                    projectId={project.id}
                    cwd={folder || folders[0] || ''}
                    terminals={!viewingCaptures}
                    onOpenAgentSettings={onOpenAgentSettings}
                    showSettings={!viewingCaptures && agentShowSettings}
                    onToggleSettings={
                      viewingCaptures
                        ? undefined
                        : () => {
                            setAgentShowSettings(v => !v);
                            setAgentShowUsage(false);
                            showChatTab();
                          }
                    }
                    chat={
                      viewingCaptures && !activeSession && !agentShowUsage ? (
                        <PaneEmpty
                          title="No captures yet"
                          description="Prompts you send in Cursor, Claude, VS Code, Codex, and Antigravity show up here."
                        >
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={scanning}
                            onClick={onRescan}
                          >
                            <RefreshCwIcon
                              className={`size-3.5 ${scanning ? 'animate-spin' : ''}`}
                            />
                            {scanning ? 'Checking…' : 'Check for prompts'}
                          </Button>
                        </PaneEmpty>
                      ) : viewingCaptures ? (
                        <AgentModePane
                          idePrompts={idePromptTurns}
                          captureOnly
                          onOpenAgentSettings={onOpenAgentSettings}
                          projectId={project.id}
                          projectName={project.name}
                          folder={folder || folders[0] || ''}
                          selectedChatId={selectedAgentChatId}
                          onSelectChat={selectAgentChat}
                          onContextChanged={agentContextChanged}
                          liveClearKey={agentLiveClearKey}
                          forgetChatId={agentForgetChatId}
                          showUsage={agentShowUsage}
                          showSettings={agentShowSettings}
                        />
                      ) : (
                        <div className="@container/chat relative flex min-h-0 min-w-0 flex-1">
                          {/* Narrow pane: the list overlays the chat so the composer keeps a full line. */}
                          <div className="absolute inset-y-0 left-0 z-20 flex min-h-0 @min-[40rem]/chat:static @min-[40rem]/chat:z-auto">
                            <AgentCliRail
                              projectId={project.id}
                              folder={folder || folders[0] || ''}
                              selectedId={selectedAgentChatId}
                              onSelect={selectAgentChat}
                              refreshKey={agentChatsRefresh}
                              onLiveCleared={() => {
                                setAgentForgetChatId(null);
                                setAgentLiveClearKey(n => n + 1);
                              }}
                              onDeleted={id => {
                                setSelectedAgentChatId(cur => (cur === id ? null : cur));
                                setAgentForgetChatId(id);
                                setAgentLiveClearKey(n => n + 1);
                              }}
                            />
                          </div>
                          <div className="flex min-h-0 min-w-0 flex-1 flex-col pl-12 @min-[40rem]/chat:pl-0">
                            <AgentModePane
                              onOpenAgentSettings={onOpenAgentSettings}
                              projectId={project.id}
                              projectName={project.name}
                              folder={folder || folders[0] || ''}
                              selectedChatId={selectedAgentChatId}
                              onSelectChat={selectAgentChat}
                              onContextChanged={agentContextChanged}
                              liveClearKey={agentLiveClearKey}
                              forgetChatId={agentForgetChatId}
                              showUsage={agentShowUsage}
                              showSettings={agentShowSettings}
                            />
                          </div>
                        </div>
                      )
                    }
                  />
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
              <AlertDialogTitle>Delete all captures?</AlertDialogTitle>
              <AlertDialogDescription>
                Removes every captured prompt - from your IDEs and from Agent Mode - and the file
                changes recorded against them. The files themselves are untouched, but you can no
                longer revert those prompts. Agent Mode chats stay, without their file lists.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="h-9 bg-destructive text-white hover:bg-destructive/90"
                onClick={e => {
                  e.preventDefault();
                  const target = captureSessions.find(x => x.id === confirmCaptureDelete);
                  setConfirmCaptureDelete(null);
                  if (!target) return;
                  deletePrompts(target.items.map(x => x.id))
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
        {menu ? <ActionMenu at={menu.at} entries={menu.entries} onClose={closeMenu} /> : null}

        <AlertDialog open={rebaseOnto !== null} onOpenChange={o => !o && setRebaseOnto(null)}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>
                Rebase {branch} onto {rebaseOnto}?
              </AlertDialogTitle>
              <AlertDialogDescription>
                Replays {branch}&apos;s commits on top of {rebaseOnto}, rewriting their history. If
                the branch is already published you will need to force-push it. A rebase that hits
                conflicts is aborted and nothing changes.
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
 * One bar button for the capture tools that used to each take a cell:
 * source, sort, search, favourites, and usage.
 */
function CaptureViewMenu({
  sourceFilter,
  onSourceFilter,
  dateSort,
  onDateSort,
  query,
  onQuery,
  favOnly,
  onFavOnly,
  usageOpen,
  onToggleUsage,
}: {
  sourceFilter: SourceFilter;
  onSourceFilter: (s: SourceFilter) => void;
  dateSort: DateSort;
  onDateSort: (d: DateSort) => void;
  query: string;
  onQuery: (q: string) => void;
  favOnly: boolean;
  onFavOnly: (v: boolean) => void;
  usageOpen: boolean;
  onToggleUsage: () => void;
}) {
  const narrowed =
    sourceFilter !== 'all' || dateSort !== 'newest' || query.trim() !== '' || favOnly;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <button
            type="button"
            data-agent-panel-toggle
            className={cn(
              topBarCellClass,
              (narrowed || usageOpen) && 'bg-row-selected hover:bg-row-selected'
            )}
            title="Source, sort, search, favourites, and usage"
          />
        }
      >
        <ToolbarSegment
          compact
          label="View"
          active={narrowed || usageOpen}
          className="pointer-events-none"
        >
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
        <DropdownMenuItem data-agent-panel-toggle onClick={onToggleUsage}>
          <ChartColumnIcon className="opacity-70" />
          <span className="min-w-0 flex-1 truncate">Usage</span>
          {usageOpen && <CheckIcon className="size-3.5 shrink-0" />}
        </DropdownMenuItem>
        <DropdownMenuItem onClick={() => onFavOnly(!favOnly)}>
          <StarIcon
            className={cn(
              'size-4 shrink-0',
              favOnly ? 'fill-yellow-400 text-yellow-400' : 'opacity-70'
            )}
          />
          <span className="min-w-0 flex-1 truncate">Favourites</span>
          {favOnly && <CheckIcon className="size-3.5 shrink-0" />}
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <SourceMark source={sourceFilter} />
            <span className="min-w-0 flex-1 truncate">Source</span>
            <span className="shrink-0 text-xs text-muted-foreground">
              {sourceFilter === 'all' ? 'All' : SOURCE_LABELS[sourceFilter]}
            </span>
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent className="w-56">
            {SOURCE_OPTIONS.map(o => (
              <DropdownMenuItem
                key={o}
                onClick={() => onSourceFilter(o)}
                className={sourceFilter === o ? 'font-medium' : ''}
              >
                <SourceMark source={o} />
                <span className="min-w-0 flex-1 truncate">{SOURCE_LABELS[o]}</span>
                {sourceFilter === o && <CheckIcon className="size-3.5 shrink-0" />}
              </DropdownMenuItem>
            ))}
          </DropdownMenuSubContent>
        </DropdownMenuSub>
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <span className="min-w-0 flex-1 truncate">Sort</span>
            <span className="shrink-0 text-xs text-muted-foreground">{SORT_LABELS[dateSort]}</span>
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent className="w-44">
            {SORT_OPTIONS.map(o => (
              <DropdownMenuItem
                key={o}
                onClick={() => onDateSort(o)}
                className={dateSort === o ? 'font-medium' : ''}
              >
                <span className="min-w-0 flex-1 truncate">{SORT_LABELS[o]}</span>
                {dateSort === o && <CheckIcon className="size-3.5 shrink-0" />}
              </DropdownMenuItem>
            ))}
          </DropdownMenuSubContent>
        </DropdownMenuSub>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** The IDE's own mark in menus - Agent Mode and "All" have no logo of their own. */
function SourceMark({ source }: { source: SourceFilter }) {
  if (source === 'all') return <FilterIcon className="size-4 shrink-0 opacity-70" />;
  if (source === 'agent') return <WaypointsIcon className="size-4 shrink-0 opacity-70" />;
  const meta = sourceMeta(source);
  if (!meta.logo) return <span className="size-4 shrink-0" aria-hidden />;
  return (
    <img
      src={meta.logo}
      alt=""
      className={meta.invertDark ? 'size-4 shrink-0 dark:invert' : 'size-4 shrink-0'}
    />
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

function FolderPicker({
  folders,
  folder,
  statuses,
  current,
  onOpen,
  onFolder,
  onMenu,
}: {
  folders: string[];
  folder: string;
  statuses: RepoMenuStatus[];
  /** Live status of the open repository, ahead of the menu snapshot. */
  current: GitInfo | null;
  onOpen?: () => void;
  onFolder: (f: string) => void;
  /** Right-click or "…" on a folder: reveal, open in an editor, copy path. */
  onMenu?: (folder: string, at: MenuAt) => void;
}) {
  const [query, setQuery] = React.useState('');
  const nameRef = React.useRef<HTMLSpanElement>(null);
  const [nameCut, setNameCut] = React.useState(false);
  const repoName = folderBasename(folder);

  const statusOf = React.useCallback(
    (path: string): RepoMenuStatus | undefined => {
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
    },
    [current, statuses]
  );

  React.useLayoutEffect(() => {
    const el = nameRef.current;
    if (!el) return;
    let live = true;
    const measure = () => {
      if (!live) return;
      const cut = el.scrollWidth > el.clientWidth + 1;
      setNameCut(prev => (prev === cut ? prev : cut));
    };
    measure();
    const obs = new ResizeObserver(measure);
    obs.observe(el);
    document.fonts?.ready.then(measure).catch(() => {});
    return () => {
      live = false;
      obs.disconnect();
    };
  }, [repoName]);

  if (folders.length === 0) {
    return (
      <div className="flex h-full w-full items-center px-2 sm:px-3">
        <ToolbarSegment compact label="Repository" className="pointer-events-none w-full min-w-0">
          <span className="min-w-0 flex-1 truncate text-muted-foreground">No repositories</span>
        </ToolbarSegment>
      </div>
    );
  }

  const currentStatus = statusOf(folder);
  const currentChanges =
    currentStatus && currentStatus.changed > 0
      ? changeLabel(currentStatus.changed, currentStatus.conflicted > 0)
      : null;
  const triggerTitle =
    [nameCut ? repoName : null, currentStatus?.missing ? 'Folder is missing' : null, currentChanges]
      .filter(Boolean)
      .join(' · ') || undefined;
  const triggerLabel = [
    'Repository',
    repoName,
    currentStatus?.missing ? 'folder is missing' : null,
    currentChanges,
  ]
    .filter(Boolean)
    .join(', ');

  const labels = repoLabels(folders);
  const q = query.trim().toLowerCase();
  const shown = q
    ? labels.filter(r => `${r.name} ${r.hint ?? ''}`.toLowerCase().includes(q))
    : labels;
  const dirty = labels.reduce((n, r) => n + ((statusOf(r.path)?.changed ?? 0) > 0 ? 1 : 0), 0);

  return (
    <DropdownMenu
      onOpenChange={open => {
        if (open) onOpen?.();
        else setQuery('');
      }}
    >
      <DropdownMenuTrigger
        render={
          <button
            type="button"
            title={triggerTitle}
            aria-label={triggerLabel}
            className="h-full w-full border-r-0 text-left outline-none transition-colors hover:bg-muted/80"
          />
        }
      >
        <ToolbarSegment compact label="Repository" className="pointer-events-none w-full min-w-0">
          <FolderIcon className="size-4 shrink-0 opacity-70" />
          <span ref={nameRef} className="min-w-0 flex-1 truncate">
            {repoName}
          </span>
          {currentStatus?.missing ? (
            <span className="shrink-0 text-[11px] font-medium text-destructive">Missing</span>
          ) : (
            <ChangeBadge
              count={currentStatus?.changed ?? 0}
              conflicted={(currentStatus?.conflicted ?? 0) > 0}
            />
          )}
          <ChevronDownIcon className="size-4 shrink-0 opacity-50" />
        </ToolbarSegment>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="max-h-96 overflow-y-auto"
        style={{
          width: 'max-content',
          minWidth: 'max(18rem, min(var(--anchor-width, 18rem), 28rem))',
          maxWidth: 'min(28rem, calc(100vw - 1rem))',
        }}
      >
        {folders.length > 6 && (
          <>
            <div className="p-1">
              <Input
                className="h-8 text-sm"
                placeholder="Filter repositories"
                value={query}
                autoFocus
                onKeyDown={e => {
                  if (e.key !== 'Escape') e.stopPropagation();
                }}
                onChange={e => setQuery(e.target.value)}
              />
            </div>
            <DropdownMenuSeparator />
          </>
        )}
        <DropdownMenuGroup>
          <DropdownMenuLabel className="flex items-center gap-2">
            <span className="min-w-0 flex-1 truncate">Repositories</span>
            {dirty > 0 ? (
              <span className="shrink-0 font-normal text-gh-modified">
                {dirty === 1 ? '1 with changes' : `${dirty} with changes`}
              </span>
            ) : null}
          </DropdownMenuLabel>
          {shown.length === 0 ? (
            <p className="px-2 py-3 text-center text-sm text-muted-foreground">
              No matching repositories
            </p>
          ) : (
            shown.map(r => {
              const selected = pathKey(r.path) === pathKey(folder);
              const status = statusOf(r.path);
              const changes =
                status && status.changed > 0
                  ? changeLabel(status.changed, status.conflicted > 0)
                  : null;
              const rowTitle = [
                r.name,
                r.hint ? `in ${r.hint}` : null,
                status?.missing ? 'Folder is missing' : null,
                changes,
              ]
                .filter(Boolean)
                .join(' · ');
              const rowLabel = selected ? `${rowTitle}, current repository` : rowTitle;
              return (
                <DropdownMenuItem
                  key={r.path}
                  title={rowTitle}
                  aria-label={rowLabel}
                  className={cn('min-w-0 gap-2 py-2', selected && 'bg-row-selected')}
                  onClick={() => !selected && onFolder(r.path)}
                  onPointerDown={e => {
                    if (e.button === 2) e.stopPropagation();
                  }}
                  onContextMenu={e => {
                    if (!onMenu) return;
                    e.preventDefault();
                    e.stopPropagation();
                    onMenu(r.path, { x: e.clientX, y: e.clientY });
                  }}
                >
                  <span
                    aria-hidden
                    className="flex size-4 shrink-0 items-center justify-center self-center"
                  >
                    {selected ? <CheckIcon className="size-3.5" /> : null}
                  </span>
                  <FolderIcon className="size-4 shrink-0 self-center opacity-70" />
                  <span className="min-w-0 flex-1 text-left">
                    <span className="line-clamp-2 font-medium break-words leading-snug">
                      {r.name}
                    </span>
                    {r.hint ? (
                      <span className="mt-0.5 block truncate text-xs font-normal leading-tight text-muted-foreground">
                        in {r.hint}
                      </span>
                    ) : null}
                  </span>
                  {status?.missing ? (
                    <span className="shrink-0 self-center text-[11px] font-medium text-destructive">
                      Missing
                    </span>
                  ) : (
                    <ChangeBadge
                      count={status?.changed ?? 0}
                      conflicted={(status?.conflicted ?? 0) > 0}
                    />
                  )}
                  {onMenu ? (
                    <span className="self-center">
                      <BranchRowMenuButton onOpen={at => onMenu(r.path, at)} />
                    </span>
                  ) : null}
                </DropdownMenuItem>
              );
            })
          )}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
