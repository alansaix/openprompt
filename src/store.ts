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
  /** The name of the batch it is in; none while it is in main. */
  batch?: string | null;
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
  /** When false, Enhance and agents skip this project's saved context. Missing means on. */
  contextOn?: boolean;
  /** When false, Enhance skips indexed files. Missing means on. */
  indexOn?: boolean;
  /** User-added file/folder roots for the project index. */
  indexPaths?: string[];
  /** When its usage was last started over (Settings → App); the Usage tab counts from then. */
  usageResetAt?: number;
  /**
   * Account-wide id (src-tauri/src/identity.rs): what Pithub knows the project
   * by. A project brought from another device keeps that device's. `id` stays
   * this device's own.
   */
  uid?: string;
  /** Folder → repository id: `g…` from git history, or a UUID outside git. */
  repos?: Record<string, string>;
  /** The team it is shared with (`team-<uuid>`) and that team's name; none is private. */
  team?: string | null;
  teamName?: string | null;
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

/** Changes when the open project's prompts or files do. */
export const storeRevision = (projectId: string) =>
  invoke<string>('store_revision', { forProject: projectId });

// -- the app itself (commands/system.rs) --

/** `macos`, `windows` or `linux`: macOS-only UI is hidden elsewhere. */
export const getPlatform = () => invoke<string>('platform');
/** Whether the app has the macOS Accessibility permission Enhance needs. */
export const axTrusted = () => invoke<boolean>('ax_trusted');
/** Opens Privacy & Security → Accessibility on macOS; does nothing elsewhere. */
export const openAccessibilitySettings = () => invoke<void>('open_accessibility_settings');
/** For when granting that permission did not restart the app by itself. */
export const restartApp = () => invoke<void>('restart_app');

// -- permissions: what the user has agreed to (see permissions.rs) --

/** Grants, keyed as `project:<projectId>` / `ide`. */
export type PermissionState = { granted: Record<string, { grantedAt: number }> };
export const permissionStatus = () => invoke<PermissionState>('permission_status');
export const grantPermission = (key: string) =>
  invoke<PermissionState>('permission_grant', { key }).then(captureChanged);
export const revokePermission = (key: string) =>
  invoke<PermissionState>('permission_revoke', { key }).then(captureChanged);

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

/** Which capture tools look installed, by source id (`CAPTURE_SOURCES`). */
export const detectIdes = () => invoke<Record<string, boolean>>('detect_ides');
/**
 * Look for tools again from scratch, for one installed while the app was open:
 * re-reads the PATH and, with IDE sharing on, adds the index to new IDEs.
 */
export const rescanIdes = () =>
  invoke<{
    tools: Record<string, boolean>;
    index: IdeIndexStatus;
    labels: Record<string, string>;
  }>('rescan_ides').then(captureChanged);
/**
 * Tool names that depend on what is installed, by source id: `cursor` is
 * "Grok Build" where the renamed app is. See `lib/tool-labels.ts`.
 */
export const toolLabels = () => invoke<Record<string, string>>('tool_labels');

/** Patch app settings. Only the keys passed here change; the backend keeps the rest. */
export const saveSettings = (patch: Partial<Settings>) =>
  invoke<Store>('set_settings', patch).then(captureChanged);
/** Onboarding's choices: which tools capture, and the setup steps left for later. */
export const completeOnboarding = (sources: Record<string, boolean>, skipped: string[]) =>
  invoke<Store>('complete_onboarding', { sources, skipped });

/** Folders a project owns, tolerating the pre-multi-folder `path` field. */
export const projectFolders = (p: Project): string[] =>
  p.folders?.length ? p.folders : p.path ? [p.path] : [];

export const createProject = (name: string, folders: string[]) =>
  invoke<Store>('create_project', { name, folders });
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
export const isActive = (p: Project) => p.active !== false;
export const setProjectActive = (id: string, active: boolean) =>
  invoke<Store>('set_project_active', { id, active });
export const renameProject = (id: string, name: string) =>
  invoke<Store>('rename_project', { id, name });
/** Delete a project and everything it owns. Its repositories stay on the list. */
export const deleteProject = (id: string) => invoke<Store>('delete_project', { id });

// "Load older": prompts older than the cursor, newest first, 200 per page.
/** The size of that page, and of the one `get_store` opens a project with (commands/projects.rs). */
export const PROMPT_PAGE = 200;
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
export const setFavorite = (id: string, favorite: boolean) =>
  invoke<Store>('set_favorite', { id, favorite });
export const getChanges = (promptId: string) => invoke<FileChange[]>('get_changes', { promptId });
export const revertPrompt = (id: string) =>
  invoke<{ reverted: string[]; skipped: string[] }>('revert_prompt', { id });
/** Per-file discard: undo a single change row of one prompt. */
export const revertChange = (changeId: string) =>
  invoke<{ reverted: string[]; skipped: string[] }>('revert_change', { changeId });

// Usage tab (usage.rs): every prompt of a project as a compact row - tokens,
// file changes, its pit batch and pit commit. Nothing of git's.
/** `[path index, folder index, lines added, lines removed, reverted]` */
export type UsageFile = [number, number | null, number, number, 0 | 1];
export type UsagePrompt = {
  id: string;
  source: string;
  at: number;
  /** The prompt's opening characters. */
  text: string;
  /** Index into `UsageReport.folders`. */
  folder: number | null;
  model: string | null;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  requests: number;
  /** The tool reported tokens for this prompt; false = none known. */
  tallied: boolean;
  /** The name of the pit batch it is in. Null is the project's main. */
  batch: string | null;
  files: UsageFile[];
  /** The pit commit it is in; null = not committed. */
  commit: string | null;
};
export type UsageReport = {
  generatedAt: number;
  /** When usage last started over (epoch ms); only prompts since count. Null if never. */
  countedFrom: number | null;
  folders: string[];
  paths: string[];
  prompts: UsagePrompt[];
};
export const getUsage = (projectId: string) => invoke<UsageReport>('get_usage', { projectId });

/**
 * The connection to Pithub and what a push sends to it - pithub.rs,
 * pithub_sync.rs. It is the app's one sync, and it sends prompts and code.
 */
export type PithubStatus = {
  /** Pithub's address: the one connected to, else the one to offer. */
  url: string;
  connected: boolean;
  email: string | null;
  lastSyncAt: number | null;
  lastError: string | null;
  /** Parts of the snapshot Pithub has from this device. */
  parts: number;
  syncing: boolean;
};
export const pithubStatus = () => invoke<PithubStatus>('pithub_status');
/** Opens the browser and resolves when the user has signed in to Pithub. */
export const connectPithub = () => invoke<PithubStatus>('pithub_connect');
/** The sidebar's bug report, sent to the team through the site (pithub.rs `report_bug`). */
export const reportBug = (summary: string, details: string, email: string) =>
  invoke<void>('report_bug', { summary, details, email });
export const cancelPithubConnect = () => invoke<void>('pithub_cancel_connect');
export const disconnectPithub = () => invoke<PithubStatus>('pithub_disconnect');
/** Delete the Pithub account, there and here (uninstall.rs); the app then restarts signed out. */
export const deletePithubAccount = () =>
  invoke<{ deleted: boolean; rows: number; failed: UninstallFailure[] }>('pithub_delete_account');

/** One thing an uninstall or account deletion could not remove. */
export type UninstallFailure = { what: string; error: string };
/** Take OpenPrompt off this computer (uninstall.rs). `finishUninstall` then quits. */
export const uninstallApp = () => invoke<{ failed: UninstallFailure[] }>('uninstall_app');
export const finishUninstall = () => invoke<void>('uninstall_finish');

/** One of the account's projects against this device - pithub_sync.rs `account`. */
export type AccountProject = {
  uid: string;
  name: string;
  prompts: number;
  /** The project here with this uid, if there is one. */
  localId: string | null;
  /** Set when it is a team's project. */
  team?: string | null;
  teamName?: string | null;
  repos: {
    id: string;
    name: string;
    /** `github.com/owner/repo`, or empty when it has no remote. */
    remote: string;
    /** Where it is on this device, if it is here. */
    folder: string | null;
  }[];
};
export type PithubAccount = { projects: AccountProject[]; github: boolean };
export const pithubAccount = () => invoke<PithubAccount>('pithub_account');
/** Clone what is missing into `destDir`, make the project here, copy its earlier prompts. */
/**
 * Teams on the hub, as pithub.rs `teams` reads them (docs/api-contract.md).
 * Using OpenPrompt alone is free; every member of a team is a seat.
 */
/** `github`: the login they linked; the owner's app adds it to the project's GitHub repositories. */
export type TeamMember = {
  id: string;
  sub: string;
  email: string;
  owner: boolean;
  github?: string;
};
/** A team plan's terms, as the hub sends them; a team keeps the ones it was made with. */
export type TeamPlan = {
  price: number;
  members: number;
  extraMember: number;
  yearlyPrice: number;
  yearlyExtraMember: number;
};
/** A team is one project's: made for it, and shares only it. */
export type Team = {
  id: string;
  name: string;
  /** The caller owns it. */
  owner: boolean;
  ownerEmail: string;
  project: { uid: string; name: string } | null;
  members: TeamMember[];
  invited: string[];
  plan: TeamPlan;
  /** Members added to the plan. */
  extra: { members: number };
  /** What the plan and its add-ons allow. */
  limits: { members: number };
  /** US dollars a month, plan and add-ons. */
  monthly: number;
  /** US dollars a year, paid yearly. */
  yearly: number;
  /** False where billing is not enabled: teams are then free. */
  billingOn: boolean;
  /** The plan is paid, so the team can invite and be joined. */
  paid: boolean;
  /** Its subscription: status, and when it renews (unix seconds). */
  billing: TeamBilling | null;
};
/** A team's subscription, as the hub reports it. */
export type TeamBilling = {
  status: string;
  renews: number;
  period: 'month' | 'year';
  ends: boolean;
};
export type Teams = {
  teams: Team[];
  invites: { id: string; name: string; ownerEmail: string }[];
  /** The plan a new team gets. */
  plan: TeamPlan;
  /** The caller's linked GitHub login, as OpenPrompt web has it. */
  github?: string;
  /** What this app could not do for its teams' GitHub access (`pithub_sync::share_repos`). */
  githubProblems?: string[];
};
/** The caller's teams, invitations and plan, read only: teams are managed on OpenPrompt web. */
export const myTeams = () => invoke<Teams>('my_teams');
export const restoreFromPithub = (uid: string, destDir: string) =>
  invoke<{ cloned: string[]; skipped: string[]; prompts: number }>('pithub_restore', {
    uid,
    destDir,
  });

/** Count usage from now on this device. Prompts stay. */
/** Start one project's usage over on this device. Its prompts and batches stay. */
export const resetUsage = (projectId: string) =>
  invoke<{ countedFrom: number }>('usage_reset', { projectId });

// -- pit: a project's prompts in batches, and the commits made in them (pit.rs).
// -- A pit commit is a message over some prompts. Nothing of git's is here.

export type PitPrompt = {
  id: string;
  /** Its first 240 characters. */
  text: string;
  source: string;
  at: number;
  model: string | null;
  tokens: number;
  files: number;
  /** False for one another device captured, copied here by a fetch. */
  own: boolean;
  /** The pit commit it is in. Null while it is in none. */
  commit: string | null;
};

export type PitUsage = {
  model: string;
  input: number;
  output: number;
  cached: number;
  requests: number;
  prompts: number;
};

/** What a set of prompts adds up to. */
export type PitTotals = {
  prompts: number;
  files: number;
  added: number;
  removed: number;
  tokens: number;
  usage: PitUsage[];
};

/** A batch. Main is every prompt in no other batch: its `id` is null. */
export type PitBatch = PitTotals & {
  id: string | null;
  title: string;
  /** New prompts join the current batch. */
  current: boolean;
  createdAt?: number;
  /** When the project was last pushed with it. Main goes by the project's. */
  pushedAt?: number | null;
  /** How many commits it has, and how many of its prompts are in none. */
  commits: number;
  uncommitted: number;
};

/** A pit commit: a message over the prompts of a batch that were in no commit yet. */
export type PitCommit = PitTotals & { id: string; message: string; at: number };

/** A file a batch's prompts changed: its repository's name and its path there. */
export type PitFile = {
  repo: string;
  path: string;
  added: number;
  removed: number;
  prompts: number;
};

export type PitStatus = {
  project: string;
  /** Whether the app is connected to Pithub, so a push can go. */
  pithub: boolean;
  main: PitBatch;
  /** The made batches, newest first: `pit log`. */
  batches: PitBatch[];
  /** When this device last pushed the project to Pithub, if ever. */
  pushedAt: number | null;
  /** This device's prompts captured since then. */
  waiting: number;
};

export const pitStatus = (projectId: string) => invoke<PitStatus>('pit_status', { projectId });
/** `pit batch <name>`: make a batch, and check it out if `current`. */
export const pitCreateBatch = (projectId: string, title: string, current: boolean) =>
  invoke<{ batch: string; prompts: number }>('pit_create_batch', { projectId, title, current });
/**
 * Fired in every window when a batch was made, switched or deleted - the
 * notch can switch one. The payload is the project id, or null when unknown.
 */
export const PIT_CHANGED_EVENT = 'pit-changed';
/** `pit checkout`: the batch new prompts join. Null is main. */
export const pitCheckout = (projectId: string, batchId: string | null) =>
  invoke<void>('pit_checkout', { projectId, batchId });
/** Move prompts into a batch of their project. Null is main. */
export const pitMoveToBatch = (projectId: string, ids: string[], batchId: string | null) =>
  invoke<number>('pit_move_to_batch', { projectId, ids, batchId });
/** Delete a made batch. Its prompts go back to main. */
export const pitDeleteBatch = (batchId: string) => invoke<number>('pit_delete_batch', { batchId });
/** `pit push`: send the project to OpenPrompt web. It pushes no code. */
export const pitPush = (projectId: string) =>
  invoke<{ sent: number; pushedAt: number }>('pit_push', { projectId });
/** `pit pull`: what the account's other devices pushed for the project. */
export const pitPull = (projectId: string) =>
  invoke<{ prompts: number }>('pit_fetch', { projectId });
/** `pit show`: one batch with its commits, prompts and files. Null is main. */
export const pitShow = (projectId: string, batchId: string | null) =>
  invoke<PitBatch & { commitList: PitCommit[]; promptList: PitPrompt[]; fileList: PitFile[] }>(
    'pit_show',
    { projectId, batchId }
  );
/** `pit commit`: the batch's prompts in no commit yet, under one message. Null is main. */
export const pitCommit = (projectId: string, batchId: string | null, message: string) =>
  invoke<{ commit: string; prompts: number }>('pit_commit', { projectId, batchId, message });
/**
 * A `pit commit` message from the batch's prompts in no commit yet and what they
 * changed: by the model on Pithub, or the first of those prompts. Null is main.
 */
export const pitSuggestCommit = (projectId: string, batchId: string | null) =>
  invoke<{ message: string; prompts: number; source: 'api' | 'prompts'; error?: string }>(
    'pit_suggest_commit',
    { projectId, batchId }
  );
/** Undo a commit. Returns how many prompts are in no commit again. */
export const pitUndoCommit = (commitId: string) => invoke<number>('pit_undo_commit', { commitId });
export const pitMovePrompts = (ids: string[], projectId: string) =>
  invoke<number>('pit_move_prompts', { ids, projectId });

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
/** Start an installed editor (`editors()` ids) with nothing open. */
export const openEditor = (editor: string) => invoke<void>('open_editor', { editor });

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
/** Commit message for selected files: from the model on Pithub, or from the prompts that changed them. */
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

// ---- Project skills: instructions every agent tool follows in a project (see src-tauri/src/skills.rs) ----

/** One project skill, as the Skills page shows it. Not part of `getStore`. */
export type Skill = {
  id: string;
  /** What agents call it: lower case, words joined by hyphens (`skillSlug`). */
  name: string;
  /** The tasks it is for. Agents decide when to apply it from this. */
  description: string;
  instructions: string;
  /** Off: no agent gets it, and it stays on the page. */
  enabled: boolean;
  /** Applied to every task, not only to tasks matching the description. */
  always: boolean;
  createdAt: number;
  updatedAt: number;
};
/** A skill to save: without `id`, a new one. */
export type SkillDraft = Pick<Skill, 'name' | 'description' | 'instructions'> & {
  id?: string;
  enabled?: boolean;
  always?: boolean;
};

/** Keep in sync with the limits in src-tauri/src/skills.rs. */
export const MAX_SKILLS = 30;
export const MAX_SKILL_NAME = 64;
export const MAX_SKILL_DESCRIPTION = 300;
export const MAX_SKILL_INSTRUCTIONS = 20_000;

/** The name agents will call a skill by: the same rule as `skills::slug`. */
export const skillSlug = (name: string) =>
  name
    .replace(/[^A-Za-z0-9]+/g, '-')
    .toLowerCase()
    .replace(/^-+|-+$/g, '');

export const getSkills = (projectId: string) => invoke<Skill[]>('get_skills', { projectId });
/** Add or change a skill; every skill of the project after. */
export const saveSkill = (projectId: string, skill: SkillDraft) =>
  invoke<Skill[]>('save_skill', { projectId, skill });
export const deleteSkill = (projectId: string, skillId: string) =>
  invoke<Skill[]>('delete_skill', { projectId, skillId });

// ---- Usage notch: the pill pinned to the screen edge (see src-tauri/src/notch) ----

export type NotchSize = 'small' | 'medium' | 'large';
export type NotchEdge = 'left' | 'right';
export type NotchConfig = {
  visible: boolean;
  /** Centre of the pill as a share of the display height. */
  y: number;
  size: NotchSize;
  /** Screen edge the pill sits on. */
  edge: NotchEdge;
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
  /** The project being worked in and its pit batches; null with no project. */
  batch: NotchBatch | null;
};
/**
 * The notch's batch cell: the project of the newest session that names one,
 * else the one a prompt was last captured in.
 */
export type NotchBatch = {
  projectId: string;
  project: string;
  /** The current batch's title - `main` when no made batch is checked out. */
  current: string;
  /** Main first (`id` null), then the made batches, newest first. */
  batches: { id: string | null; title: string; current: boolean }[];
  /**
   * Every project on this device, the most recently used first, to show
   * another's batches (`notchBatches`). Only on the snapshot's batch.
   */
  projects?: NotchProject[];
};
/** A project in the batch card's list: its current batch, and how many it has with main. */
export type NotchProject = { id: string; name: string; current: string; batches: number };
export const NOTCH_EVENT = 'notch-state';
/** Main window: the notch asked to open a project or a Settings section. */
export const NOTCH_OPEN_EVENT = 'notch-open';
export type NotchOpenRequest = { projectId: string | null; section: string | null };

export const notchState = () => invoke<NotchSnapshot>('notch_state');
/** The notch page has painted; Rust can show the window without a white flash. */
export const notchReady = () => invoke<void>('notch_ready');
/** Another project's batches for the notch's batch card; null when it is gone. */
export const notchBatches = (projectId: string) =>
  invoke<NotchBatch | null>('notch_batches', { projectId });
export const setNotchConfig = (config: NotchConfig) =>
  invoke<NotchConfig>('notch_set_config', { config });
export const refreshNotch = () => invoke<void>('notch_refresh');
/** Show the main window, on this project when one is given (`NOTCH_OPEN_EVENT`). */
export const notchOpen = (projectId: string | null) => invoke<void>('notch_open', { projectId });
/** Take a session off the notch's list. */
export const notchDismiss = (id: string) => invoke<void>('notch_dismiss', { id });
/**
 * Where the notch takes the pointer: `[x, y, width, height]` in physical pixels
 * for the pill and, with a card open, its tail and card. `provider` is the cell
 * the card is for.
 */
export const notchSetHot = (rects: number[][], expanded: boolean, provider: string | null) =>
  invoke<void>('notch_set_hot', { rects, expanded, provider });
/** The pill is being dragged along its edge; Rust follows the pointer until release. */
export const notchDragBegin = () => invoke<void>('notch_drag_begin');
export const notchDragEnd = () => invoke<void>('notch_drag_end');
/** The notch's right-click menu. */
export const notchMenu = () => invoke<void>('notch_menu');
