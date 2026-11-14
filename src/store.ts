import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';

import { GITHUB_CLIENT_ID } from './app-config';

export type Prompt = {
  id: string;
  text: string;
  source: string;
  /** The model its turn ran on, once the tool's log names one (Cursor and Antigravity never do). */
  model?: string | null;
  at: number;
  favorite?: boolean;
  // file-change tracking (projects with a linked folder)
  changes?: number;
  revertedChanges?: number;
  /** Its turn is over and its file changes final. */
  sealed?: boolean;
  /** Workspace folder the prompt was typed in. */
  folder?: string;
  /** Git branch and short commit at the moment it was captured (see git.rs). */
  branch?: string;
  commit?: string;
};
export type Project = {
  id: string;
  name: string;
  createdAt: number;
  prompts: Prompt[];
  /** The workspace folders this project owns. */
  folders?: string[];
  /** Pre-multi-folder single path; read as `folders: [path]` if present. */
  path?: string;
  /** Whether this project is being monitored. */
  active?: boolean;
  /** Over the plan's project cap. Computed on `get_store`, never stored. */
  locked?: boolean;
  /** When false, Enhance and agents skip this project's saved context. Missing means on. */
  contextOn?: boolean;
  /** When false, Enhance skips indexed files. Missing means on. */
  indexOn?: boolean;
  /** User-added file/folder roots for the project index. */
  indexPaths?: string[];
  /**
   * Account-wide id (src-tauri/src/identity.rs): the same on every device that
   * holds this project, and what openprompt.tech counts its usage under. `id`
   * stays this device's own.
   */
  uid?: string;
  /** False once the user linked it, or kept it separate, by hand. */
  autoLink?: boolean;
  /** Folder → repository id: `g…` from git history, or a UUID outside git. */
  repos?: Record<string, string>;
};

/** Another device of this account, as its last usage sync described it. */
export type AccountDevice = {
  deviceId: string;
  os: string | null;
  appVersion: string | null;
  syncedAt: string | null;
};

/** A project on the account's other devices, against one on this device. */
export type ProjectMatch = {
  uid: string;
  name: string;
  devices: string[];
  repos: { id: string; name: string; git: boolean; devices: string[] }[];
  /** Folder names of the repositories it has in common with this one. */
  shared: string[];
  sameName: boolean;
  /** The same name and a repository in common: plainly the same project. */
  plain: boolean;
};

/** A project as the account's devices know it - its Devices settings. */
export type ProjectIdentity = {
  uid: string;
  since: number;
  autoLink: boolean;
  repos: { folder: string; name: string; id: string; git: boolean }[];
  device: { id: string; os: string };
  syncOn: boolean;
  /** Set when the other devices could not be read; the rest below is then missing. */
  error: string | null;
  devices?: AccountDevice[];
  /** The other devices holding this same project. */
  linked?: ProjectMatch | null;
  /** Projects there that may be this one. */
  suggestions?: ProjectMatch[];
  /** Every project there not already on this device, for linking by hand. */
  others?: { uid: string; name: string; devices: string[] }[];
};
export type Settings = {
  autostart: boolean;
  background: boolean;
  // per-IDE capture toggles; a missing key means "on"
  sources?: Record<string, boolean>;
  // capture-engine toggles (disk and ax); a missing key means "on"
  engines?: Record<string, boolean>;
};
export type Store = {
  projects: Project[];
  /**
   * Every repository on the list, by folder: the ones added on their own and
   * every project's folders. A repository is worked in with git; a project
   * monitors the repositories it is given.
   */
  repos?: string[];
  settings?: Settings;
  /** Post-signup onboarding has run. Root-level so set_settings cannot drop it. */
  onboarded?: boolean;
  /** Setup steps the user skipped, from `SETUP_SECTIONS`. Root-level for the same reason. */
  onboardingSkipped?: string[];
};

export const getStore = (projectId?: string) =>
  invoke<Store>('get_store', projectId ? { forProject: projectId } : {});

/** Prompt text is omitted unless this project was requested. Keep what we already have. */
export function absorbStore(prev: Store, next: Store): Store {
  const prevProjects = prev.projects ?? [];
  const projects = (next.projects ?? []).map(p => {
    if (p.prompts) return p;
    const old = prevProjects.find(x => x.id === p.id);
    return { ...p, prompts: old?.prompts ?? [] };
  });
  return { ...next, projects };
}

/** Keep prompt text for the open project and drop the rest. */
export function retainPrompts(prev: Store, next: Store, projectId: string): Store {
  const absorbed = absorbStore(prev, next);
  if (!projectId) return absorbed;
  return {
    ...absorbed,
    projects: absorbed.projects.map(p => (p.id === projectId ? p : { ...p, prompts: [] })),
  };
}

/** Changes when the open project's prompts, files, or plan do. */
export const storeRevision = (projectId: string) =>
  invoke<string>('store_revision', { forProject: projectId });

export { PRIVACY_URL, TERMS_URL } from '@/lib/legal';

/** Whether this build's policy was accepted; onboarding reruns if not. */
export const legalAccepted = (version: string) =>
  invoke<{ accepted: boolean; version: string; acceptedAt: number }>('legal_accepted', { version });

// -- permissions: what the user has agreed to (see permissions.rs) --

/** Grants, keyed as `project:<projectId>` / `ide`. */
export type PermissionState = { granted: Record<string, { grantedAt: number }> };
export const permissionStatus = () => invoke<PermissionState>('permission_status');
export const grantPermission = (key: string) =>
  invoke<PermissionState>('permission_grant', { key }).then(captureChanged);
export const revokePermission = (key: string) =>
  invoke<PermissionState>('permission_revoke', { key }).then(captureChanged);

/** The metered operations: a daily allowance each, whichever model writes it. */
export type MeteredOp = 'commit' | 'enhance' | 'wording';

/** Plan and quota from the website (see `lib/quota.ts` in openprompt-web). */
export type AccountState = {
  /** `team` is a seat on someone's team plan - or, for its root user, the team. */
  tier: 'free' | 'pro' | 'team';
  used: Record<MeteredOp, number>;
  limits: Record<MeteredOp, number | null>;
  remaining: Record<MeteredOp, number | null>;
  projects: { count: number; limit: number | null };
  features: { promptContext: boolean; codebaseIndexing: boolean };
  /** Set only on the team plan: which team, and whether this account runs it. */
  team?: { teamId: string; owner: boolean } | null;
  /** When the daily allowances start over; null offline, before any window began. */
  resetsAt: string | null;
  resetSeconds: number;
  stale?: boolean;
};

/** `refresh` forces a fetch rather than answering from the ~30s cache. */
export const accountState = (refresh = false) => invoke<AccountState>('account_state', { refresh });

/** Debounced plan check - same path the app uses on project and git events. */
export const ACCOUNT_EVENT = 'account';
export const syncAccount = () => invoke<AccountState>('account_sync');

/**
 * Fired in this window when what capture reads may have changed: a tool or
 * engine switched, or IDE monitoring granted or taken back.
 */
export const CAPTURE_CHANGED = 'openprompt:capture-changed';
function captureChanged<T>(value: T): T {
  window.dispatchEvent(new CustomEvent(CAPTURE_CHANGED));
  return value;
}

/** One tool capture can read, and what it has captured for the project asked about. */
export type MonitoredTool = {
  /** The capture source id prompts carry: `claude`, `cursor`, `copilot`… */
  id: string;
  /** The tool keeps its sessions on this machine. */
  found: boolean;
  /** Its capture switch (Settings → Capture). */
  on: boolean;
  /** Prompts captured from it for the project, and when the newest was. */
  prompts: number;
  lastAt: number | null;
};
export type Monitoring = {
  /** IDE monitoring is granted. Without it nothing is read. */
  granted: boolean;
  /** The engine that reads the tools' session files is on. */
  engine: boolean;
  tools: MonitoredTool[];
};
/** Which IDEs and CLI tools are monitored, with their activity in one project. */
export const monitoredTools = (projectId?: string) =>
  invoke<Monitoring>('monitored_tools', { projectId: projectId ?? null });

/** One IDE the project index MCP server can be registered with. */
export type IdeIndexRow = {
  id: string;
  label: string;
  /** Installed on this machine. */
  found: boolean;
  registered: boolean;
  /** Registered, but for another copy of OpenPrompt (repointed at next launch). */
  elsewhere: boolean;
  /** Its agents' last connection and tool call, as the server recorded them. */
  seen?: IdeIndexSeen | null;
};
export type IdeIndexSeen = {
  /** The name the client gave (`claude-code`, `cursor-vscode`…). */
  client: string;
  connectedAt?: number;
  callAt?: number;
  tool?: string;
  /** The project and folder the last call (or the connection) resolved to. */
  project?: string | null;
  folder?: string | null;
  /** Why the last call found no project. */
  error?: string | null;
};
export type IdeIndexStatus = {
  on: boolean;
  ides: IdeIndexRow[];
  /** Why this copy of the app can't be the server IDEs run (macOS: not in Applications). */
  problem?: string | null;
  failed?: { id: string; label: string; error: string }[];
};
export const ideIndexStatus = () => invoke<IdeIndexStatus>('ide_index_status');
export const ideIndexSet = (on: boolean) => invoke<IdeIndexStatus>('ide_index_set', { on });

/** Patch app settings. Only the keys passed here change; the backend keeps the rest. */
export const saveSettings = (patch: Partial<Settings>) =>
  invoke<Store>('set_settings', patch).then(captureChanged);

/** Folders a project owns, tolerating the pre-multi-folder `path` field. */
export const projectFolders = (p: Project): string[] =>
  p.folders?.length ? p.folders : p.path ? [p.path] : [];

/**
 * `link` is what the user chose about their other devices: the uid of the
 * project to join, `''` to keep this one separate, or undefined when there was
 * nothing to choose.
 */
export const createProject = (name: string, folders: string[], link?: string) =>
  invoke<Store>('create_project', { name, folders, link: link ?? null });
/** This project across the account's devices. `refresh` skips the last minute's copy. */
export const projectIdentity = (id: string, refresh = false) =>
  invoke<ProjectIdentity>('project_identity', { id, refresh });
/** Projects on the other devices a project about to be created may be. */
export const projectMatches = (name: string, folders: string[]) =>
  invoke<{ suggestions: ProjectMatch[]; devices: AccountDevice[]; error: string | null }>(
    'project_matches',
    { name, folders }
  );
export const linkProject = (id: string, uid: string) => invoke<Store>('link_project', { id, uid });
export const unlinkProject = (id: string) => invoke<Store>('unlink_project', { id });
/** What the New Repository form fills in, mirroring GitHub Desktop's dialog. */
export type NewRepository = {
  name: string;
  parentDir: string;
  description?: string;
  /** Write a README.md (with the description under the title). */
  readme?: boolean;
  /** A key from `gitRepositoryOptions().gitignore`, or '' for no file. */
  gitignore?: string;
  /** A key from `gitRepositoryOptions().licenses`, or '' for no file. */
  license?: string;
};
/** Start a repository: git init, the chosen files, and an initial commit. */
export const gitInitRepository = (spec: NewRepository) =>
  invoke<{
    path: string;
    name: string;
    committed: boolean;
    /** Set only when git had no identity and the signed-in account supplied one. */
    identity: string | null;
  }>('git_init_repository', {
    description: '',
    readme: true,
    gitignore: '',
    license: '',
    ...spec,
  });
/** `git init` a folder the project already watches but git doesn't track yet. */
export const gitInitExisting = (folder: string) =>
  invoke<{ path: string; branch: string }>('git_init_existing', { folder });
/** The templates and licences the form offers, and where its path field starts. */
export const gitRepositoryOptions = () =>
  invoke<{ gitignore: string[]; licenses: string[]; defaultPath: string }>(
    'git_repository_options'
  );
export const setProjectFolders = (id: string, folders: string[]) =>
  invoke<Store>('set_project_folders', { id, folders });
export const addRepo = (folder: string) => invoke<Store>('add_repo', { folder });
/** Off the list only: the folder stays on disk. Refused while a project monitors it. */
export const removeRepo = (folder: string) => invoke<Store>('remove_repo', { folder });
/** The project monitoring a repository, if one is. */
export const projectOfRepo = (projects: Project[], folder: string) =>
  projects.find(p => projectFolders(p).includes(folder));

/** Missing `active` means monitored - keeps pre-existing projects working. */
export const isActive = (p: Project) => p.active !== false && !p.locked;
/** Over the plan's cap: still listed, still on disk, but not workable. */
export const isLocked = (p: Project) => p.locked === true;
export const setProjectActive = (id: string, active: boolean) =>
  invoke<Store>('set_project_active', { id, active });

// "Load older": prompts older than the cursor, newest first, 200 per page.
export type PagedPrompt = Prompt & { projectId: string };
export const getPrompts = (projectId: string | null, beforeAt: number, beforeId: number) =>
  invoke<PagedPrompt[]>('get_prompts', { projectId, beforeAt, beforeId });

// -- per-prompt file change tracking --

// before null = file created, after null = file deleted
export type FileChange = {
  id: string;
  path: string;
  before: string | null;
  after: string | null;
  reverted: boolean;
  /** Workspace folder the path is relative to (see track.rs). */
  folder?: string | null;
};
export const scanProject = (id: string) => invoke<Store>('scan_project', { id });
/** Replay the project's transcripts and add the prompts, file changes and usage live capture missed. */
export const rescanCaptures = (id: string) =>
  invoke<{ prompts: number; changes: number; usage: number }>('rescan_captures', { id });
/** Delete captured prompts and the file changes they recorded. */
export const deletePrompts = (ids: string[]) => invoke<Store>('delete_prompts', { ids });
export const getChanges = (promptId: string) => invoke<FileChange[]>('get_changes', { promptId });
export const revertPrompt = (id: string) =>
  invoke<{ reverted: string[]; skipped: string[] }>('revert_prompt', { id });
/** Per-file discard: undo a single change row of one prompt. */
export const revertChange = (changeId: string) =>
  invoke<{ reverted: string[]; skipped: string[] }>('revert_change', { changeId });

// Usage tab (usage.rs): every prompt of a project as a compact row - tokens,
// file changes and the commit that carried them - plus each repo's branches.
/** `[path index, folder index, lines added, lines removed, reverted]` */
export type UsageFile = [number, number | null, number, number, 0 | 1];
export type UsagePrompt = {
  id: string;
  source: string;
  at: number;
  /** The prompt's opening characters. */
  text: string;
  /** Branch it was typed on (null outside a repo or before branches were stamped). */
  branch: string | null;
  /** Index into `UsageReport.folders`. */
  folder: number | null;
  /** Short HEAD commit when it was typed. */
  head: string | null;
  model: string | null;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  requests: number;
  /** The tool reported tokens for this prompt; false = none known. */
  tallied: boolean;
  files: UsageFile[];
  /** Full hash of the first commit after it that carried its files. */
  commit: string | null;
};
export type UsageBranch = {
  name: string;
  at: number;
  current: boolean;
  default: boolean;
  merged: boolean;
  /** Commits of its own (not on the default branch) since the first prompt. */
  commits: number;
  /** The newest of those, full hashes, newest first. */
  recent: string[];
};
export type UsageRepo = {
  folder: number;
  isRepo: boolean;
  current?: string | null;
  default?: string | null;
  branches: UsageBranch[];
};
export type UsageCommit = {
  short: string;
  subject: string;
  at: number;
  folder: number;
  files: number;
};
export type UsageReport = {
  generatedAt: number;
  /** When usage last started over (epoch ms); only prompts since count. Null if never. */
  countedFrom: number | null;
  folders: string[];
  paths: string[];
  prompts: UsagePrompt[];
  repos: UsageRepo[];
  commits: Record<string, UsageCommit>;
};
export const getUsage = (projectId: string) => invoke<UsageReport>('get_usage', { projectId });

/** Syncing those numbers (counts only) to openprompt.tech - usage_sync.rs. */
export type UsageSyncStatus = {
  enabled: boolean;
  signedIn: boolean;
  lastSyncAt: number | null;
  lastError: string | null;
  /** Project-days the website has from this device. */
  days: number;
  /** When usage last started over (epoch ms), here or for the whole account. Null if never. */
  countedFrom: number | null;
  /** Reset here, but the website's copy is still to be deleted on the next sync. */
  resetPending: boolean;
};
export const usageSyncStatus = () => invoke<UsageSyncStatus>('usage_sync_status');

/**
 * What a team owner lets this seat do (policy.rs; the contract is openprompt-web
 * lib/shared/team-rules.ts). Each rule is also enforced in its command.
 */
export type TeamRuleKey =
  | 'deletePrompts'
  | 'deleteProjects'
  | 'connectGitHub'
  | 'connectApps'
  | 'pauseProjects'
  | 'changeCapture'
  /** Enforced in the app (export is a download from this window), not a command. */
  | 'exportPrompts';
export type TeamRules = {
  /** A team's rules are in force on this app. */
  managed: boolean;
  deny: TeamRuleKey[];
  /** GitHub `owner/repo` a project folder must be a clone of; null = any folder. */
  repos: string[] | null;
  /** Email of the account whose team set them; only that account can lift them. */
  from: string | null;
};
export const teamRules = () => invoke<TeamRules>('team_rules');
/** Rejects with the reason when a folder is not a clone of a repository the team lists. */
export const teamCheckFolders = (folders: string[]) =>
  invoke<void>('team_check_folders', { folders });
export const setUsageSync = (on: boolean) => invoke<UsageSyncStatus>('usage_sync_set', { on });
export const syncUsageNow = () => invoke<UsageSyncStatus>('usage_sync_now');
/** Count usage from now on this device, and delete what it synced to openprompt.tech. */
export const resetUsage = () => invoke<UsageSyncStatus>('usage_reset');

// Git working-tree of watched folders (git.rs). Not FileChange — trees can differ.

export type GitFile = {
  /** Repo-root-relative, like `git status` reports it. */
  path: string;
  /** Previous path of a rename/copy. */
  from?: string | null;
  /** Raw porcelain index / worktree status letters. */
  x: string;
  y: string;
  status: 'added' | 'modified' | 'deleted' | 'renamed';
  staged: boolean;
  untracked: boolean;
  conflicted: boolean;
};
export type GitInfo = {
  folder: string;
  isRepo: boolean;
  /** The folder is gone from disk — deleted, moved, or on an unmounted drive. */
  missing?: boolean;
  root?: string;
  /** Path of `folder` inside the repo ('' when it is the root). */
  prefix?: string;
  branch?: string | null;
  upstream?: string | null;
  remote?: string | null;
  ahead?: number;
  behind?: number;
  changed: number;
  staged?: number;
  untracked?: number;
  conflicted?: number;
  files: GitFile[];
  /** How many `git stash` entries exist, so the UI can offer a restore. */
  stashes?: number;
  error?: string;
};
/** Per-folder repository state plus the project's aggregate totals. */
export type GitProject = {
  repos: GitInfo[];
  repoCount: number;
  changed: number;
  staged: number;
  untracked: number;
  ahead: number;
  behind: number;
};
export type GitCommit = {
  hash: string;
  short: string;
  author: string;
  email: string;
  at: number;
  refs: string;
  /** Full parent hashes, first-parent first - what the branch graph is drawn from. */
  parents: string[];
  subject: string;
  /** Commit message body (lines after the subject), if any. */
  body?: string;
  files: number;
  added: number;
  removed: number;
  changes: { path: string; added: number | null; removed: number | null }[];
};
export type GitBranch = { name: string; upstream?: string; at: string; subject: string };
export type GitBranches = {
  current?: string | null;
  /** Where GitHub Flow feature branches should be cut from. */
  default?: string | null;
  local: GitBranch[];
  remote: GitBranch[];
};
export type GitAction =
  | 'branch'
  | 'checkout'
  | 'commit'
  | 'pull'
  | 'push'
  | 'fetch'
  | 'discard'
  | 'merge'
  | 'stash'
  | 'stash-pop'
  | 'rename-branch'
  | 'delete-branch'
  // GitHub Desktop-style item actions
  | 'stage'
  | 'unstage'
  | 'ignore'
  | 'rebase'
  | 'revert'
  | 'cherry-pick'
  | 'reset'
  | 'checkout-commit'
  | 'tag'
  | 'amend';

/** Commits only on `head` (ahead) vs only on `base` (behind). */
export type GitCompare = {
  base: string;
  head: string;
  ahead: number;
  behind: number;
  commits: { short: string; subject: string }[];
};
export const gitCompare = (folder: string, base: string, head: string) =>
  invoke<GitCompare>('git_compare', { folder, base, head });

/** Show a file or folder in Finder / Explorer. Only paths inside a project folder. */
export const revealPath = (path: string) => invoke('reveal_path', { path });
/** Open in the OS default app, or in an installed editor (`editors()` ids). */
export const openPath = (path: string, editor?: string) =>
  invoke('open_path', { path, editor: editor ?? null });
export type EditorRow = { id: string; label: string };
export const editors = () => invoke<EditorRow[]>('editors');

/**
 * True while this window is up - not hidden to the tray, not minimized. A timer
 * whose refresh starts programs (git) skips its tick otherwise, so
 * an app sitting in the tray starts nothing.
 */
export async function windowOnScreen(): Promise<boolean> {
  try {
    const w = getCurrentWindow();
    const [visible, minimized] = await Promise.all([w.isVisible(), w.isMinimized()]);
    return visible && !minimized;
  } catch {
    return true;
  }
}

export const gitProject = (projectId: string) => invoke<GitProject>('git_project', { projectId });
export const gitInfo = (folder: string) => invoke<GitInfo>('git_info', { folder });
export const gitLog = (folder: string, limit = 50) =>
  invoke<GitCommit[]>('git_log', { folder, limit });
export const gitBranches = (folder: string) => invoke<GitBranches>('git_branches', { folder });
export type GitFileDiffResult = {
  path: string;
  before?: string | null;
  after?: string | null;
  binary?: boolean | 'image';
  mime?: string;
  beforeB64?: string | null;
  afterB64?: string | null;
  beforeSize?: number;
  afterSize?: number;
};

/** Committed vs on-disk content of one working-tree file. */
export const gitFileDiff = (folder: string, path: string) =>
  invoke<GitFileDiffResult>('git_file_diff', {
    folder,
    path,
  });
/** Parent vs commit content of one file, for the history diff view. */
export const gitCommitFileDiff = (folder: string, commit: string, path: string) =>
  invoke<GitFileDiffResult>('git_commit_file_diff', {
    folder,
    commit,
    path,
  });
/** One limit window a tool reports: 5-hour, weekly, per model… */
export type LimitWindow = {
  label: string;
  usedPercent: number;
  /** Epoch ms when the window resets, when the provider reported it. */
  resetsAt?: number | null;
  /** A per-model or sub-pool window. */
  soft?: boolean;
  /** Absolute amounts, when the meter is a pool rather than a provider percent. */
  used?: number;
  limit?: number;
};
/** Tokens and requests over the last 5 hours / week, counted from Claude's session logs. */
export type MeasuredUsage = {
  tokens5h: number;
  requests5h: number;
  tokens7d: number;
  requests7d: number;
};
/** A tool's own plan and limits, as it reports them on this machine (limits.rs). */
export type ToolLimits = {
  id: string;
  label: string;
  /** Subscription tier ("Pro", "Plus", "Max"…), or null when it names none. */
  plan: string | null;
  windows: LimitWindow[];
  /** Claude only, when its usage endpoint gave no windows. */
  measured: MeasuredUsage | null;
  /** Why there are no windows, when there are none. */
  note: string | null;
};
/** Every tool found on this machine. `refresh` reads the providers again. */
export const toolLimits = (refresh = false) => invoke<ToolLimits[]>('tool_limits', { refresh });

/** Commit message for selected files: hosted, or from the prompts that changed them. */
export const suggestCommit = (folder: string, paths: string[]) =>
  invoke<{
    summary: string;
    description: string;
    prompts: number;
    source: 'api' | 'prompts';
    error?: string;
  }>('suggest_commit', { folder, paths });
export const gitAction = (
  folder: string,
  action: GitAction,
  opts: { name?: string; from?: string; message?: string; paths?: string[] } = {}
) => invoke<Record<string, unknown>>('git_action', { folder, action, ...opts });

/** GitHub connection used for HTTPS fetch/push (Settings). */
export type GitHubStatus = {
  connected: boolean;
  login?: string | null;
  name?: string | null;
  avatar?: string | null;
  /** How the token was obtained: browser sign-in or a pasted token. */
  method?: 'oauth' | 'token' | null;
};
/** A device-flow sign-in in progress: show the code, open the URL, poll. */
export type GitHubDevice = {
  clientId: string;
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  interval: number;
  expiresIn: number;
};
export const githubStatus = () => invoke<GitHubStatus>('github_status');
export const githubConnect = (token: string) => invoke<GitHubStatus>('github_connect', { token });
export const githubDisconnect = () => invoke<GitHubStatus>('github_disconnect');

const githubClientId = () => GITHUB_CLIENT_ID || undefined;
export const githubDeviceAuthorize = () =>
  invoke<GitHubDevice>('github_device_authorize', { clientId: githubClientId() });
/** `pending` while the user is still in the browser. */
export const githubDevicePoll = (deviceCode: string) =>
  invoke<{ status: 'pending' | 'connected'; interval?: number; github?: GitHubStatus }>(
    'github_device_poll',
    { clientId: githubClientId(), deviceCode }
  );
export const openUrl = (url: string) => invoke('open_url', { url });

/** Clone a GitHub repo (`owner/repo` or URL) into `destDir`, using the token if set. */
export const githubClone = (repo: string, destDir: string) =>
  invoke<{ path: string; name: string }>('github_clone', { repo, destDir });

/** The notch's Enhance state - polled while it is open. */
export type EnhanceStatus = {
  available: boolean;
  busy: boolean;
  draft: string;
  source: string;
  /** `done`, `copied`, `failed`, or `off` for a moment after a run. */
  outcome: string;
};
export const enhanceStatus = () => invoke<EnhanceStatus>('enhance_status');
export const enhanceTrigger = (mode: 'full' | 'wording') =>
  invoke<void>('enhance_trigger', { mode });
/** Stop the running notch Enhance; the draft is left as typed. */
export const enhanceCancel = () => invoke<void>('enhance_cancel');

// -- per-project context: index (prompts/changes + user paths) --

export type IndexPath = { path: string; kind: 'file' | 'folder' };
export type ProjectContext = {
  enabled: boolean;
  indexOn: boolean;
  promptCount: number;
  changeFileCount: number;
  paths: IndexPath[];
  fileCount: number;
};
/** A path we couldn't add, with the reason shown to the user. */
export type SkippedFile = { path: string; why: string };
/** Live updates while a project index runs in the background. */
export type IndexProgress = {
  phase: 'scanning' | 'indexing' | 'done' | 'error';
  projectId?: string;
  scanned?: number;
  kept?: number;
  done?: number;
  total?: number;
  file?: string;
  step?: string;
  added?: number;
  prompts?: number;
  changeFiles?: number;
  paths?: number;
  files?: number;
  skipped?: SkippedFile[];
  contextFile?: { folder: string; written: string[] };
  error?: string;
};

export type IndexResult = {
  prompts: number;
  changeFiles: number;
  paths: number;
  files: number;
  added?: number;
  scanned?: number;
  skipped?: SkippedFile[];
  contextFile?: { folder: string; written: string[] };
};

export const getContext = (projectId: string) =>
  invoke<ProjectContext>('get_context', { projectId });

export type IndexCount = { name: string; files: number };
export type IndexSize = { files: number; chars: number };
/** A walk of a folder on disk, sorted by what the index makes of each file. */
export type IndexSurvey = {
  /** Text files the walk would index (at most `cap` of them). */
  source: number;
  large: number;
  binary: number;
  secret: number;
  generated: number;
  /** Dependency / build folders never walked, by name. */
  skippedDirs: string[];
  truncated: boolean;
};
/** What the index holds of one project folder. */
export type IndexRepo = {
  folder: string;
  name: string;
  missing: boolean;
  files: number;
  chars: number;
  chunks: number;
  lastIndexedAt: number;
  languages: IndexCount[];
  frameworks: string[];
  /** Top-level folders by indexed file count. */
  dirs: IndexCount[];
  prompts: number;
  lastPromptAt: number;
  sources: { source: string; prompts: number }[];
  changedFiles: number;
  hotspots: { path: string; changes: number }[];
  survey: IndexSurvey | null;
};
export type IndexDetails = {
  repos: IndexRepo[];
  /** Files the walk takes from one folder at most. */
  cap: number;
  maxFileKb: number;
  roots: (IndexSize & { path: string; kind: 'file' | 'folder' })[];
  /** Indexed files in no project folder and no added path. */
  outside: IndexSize & { sample: string[] };
  saved: { prompts: IndexSize };
  /** Prompts captured with no folder, or one outside every project folder. */
  unplacedPrompts: number;
  total: IndexSize & { chunks: number };
};
/** What the index holds, folder by folder. Walks each folder on disk. */
export const indexDetails = (projectId: string) =>
  invoke<IndexDetails>('index_details', { projectId });
export const setProjectContext = (id: string, patch: { enabled?: boolean; indexOn?: boolean }) =>
  invoke<Store>('set_project_context', { id, ...patch });

/** Start a background index job. Progress arrives on the `context-index` event. */
export const addContextFiles = (projectId: string, paths: string[]) =>
  invoke<{ started: boolean }>('add_context_files', { projectId, paths });

/** Remove user roots (background rebuild), or wipe with `clear: true`. */
export const removeContextFiles = (projectId: string, paths: string[], clear = false) =>
  invoke<{ started?: boolean; cleared?: number }>('remove_context_files', {
    projectId,
    paths,
    clear,
  });

/** Start a background sync/rebuild. Progress arrives on the `context-index` event. */
export const syncContext = (projectId: string) =>
  invoke<{ started: boolean }>('sync_context', { projectId });

// ---- Usage notch: the pill pinned to the screen edge (see src-tauri/src/notch) ----

export type NotchSize = 'small' | 'medium' | 'large';
export type NotchWeeklyRing = 'off' | 'inside' | 'outside';
export type NotchEdge = 'left' | 'right';
export type NotchConfig = {
  visible: boolean;
  /** Centre of the pill as a share of the display height. */
  y: number;
  size: NotchSize;
  /** Screen edge the pill sits on. */
  edge: NotchEdge;
  weeklyRing: NotchWeeklyRing;
  /** Tools that get a cell; empty means every one found on this machine. */
  agents: string[];
  /** "Hide for 1 hour" - epoch ms, 0 when not hidden. */
  snoozedUntil: number;
  /** Collapsed to a tab, like a minimized window. */
  minimized?: boolean;
};
export type NotchWorkState = 'attention' | 'running' | 'done' | 'idle';
export type NotchCell = {
  id: string;
  label: string;
  /** `stale` keeps the last reading; `none` has never read one. */
  status: 'ok' | 'stale' | 'none';
  windows: LimitWindow[];
  /** Index of the window the ring shows. */
  headline: number | null;
  /** Index of the weekly window, for the optional second ring. */
  weekly: number | null;
  fetchedAt: number;
  note: string;
  state: NotchWorkState;
};
export type NotchSession = {
  id: string;
  provider: string;
  title: string;
  state: NotchWorkState;
  started: number;
  detail: string;
  prompt: string;
  projectId: string | null;
};
export type NotchSnapshot = {
  cells: NotchCell[];
  sessions: NotchSession[];
  config: NotchConfig;
  /** Every tool that can have a cell, for the Settings picker. */
  roster: { id: string; label: string }[];
  enhance: EnhanceStatus;
  /** False while IDE monitoring is not granted - sessions cannot be read. */
  monitoring: boolean;
  platform: string;
};
export const NOTCH_EVENT = 'notch-state';
/** Main window: the notch asked to open a project or a Settings section. */
export const NOTCH_OPEN_EVENT = 'notch-open';
export type NotchOpenRequest = { projectId: string | null; section: string | null };

export const notchState = () => invoke<NotchSnapshot>('notch_state');
/** The notch page has painted; Rust can show the window without a white flash. */
export const notchReady = () => invoke<void>('notch_ready');
export const setNotchConfig = (config: NotchConfig) =>
  invoke<NotchConfig>('notch_set_config', { config });
export const refreshNotch = () => invoke<void>('notch_refresh');
