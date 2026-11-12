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
  // per-project context (see src-tauri/src/context.rs); missing = "" / on
  instructions?: string;
  contextOn?: boolean;
  /** When false, Enhance skips indexed files (instructions/prompts still apply). */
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
  /** Connected agent roster written by `connectAgent`. */
  agents?: AgentBinding[];
  /** Legacy single binding - still read until migrated into `agents`. */
  agent?: AgentBinding;
  /** Jobs connected agents do. Absent = on if anyone is connected; else hosted API. */
  enhanceAgent?: boolean;
  commitAgent?: boolean;
  /** Agent Mode: preferred Build/Test agents and quota failover. */
  agentMode?: AgentModeSettings;
};
/**
 * The stages of a run, in order: Plan reads the repo and writes the plan, Build
 * implements it, Test verifies. All three run together unless switched off.
 */
export type AgentWorkStage = 'plan' | 'build' | 'test';
/** The brief the agents work under - set by which stages are on. */
export type AgentWorkMode = AgentWorkStage;
export const AGENT_WORK_STAGES: { id: AgentWorkStage; label: string; hint: string }[] = [
  { id: 'plan', label: 'Plan', hint: 'Read the repo and write the plan the next stages follow.' },
  { id: 'build', label: 'Build', hint: 'Implement the plan: edit the real files.' },
  { id: 'test', label: 'Test', hint: 'Run and write tests, report pass or fail.' },
];
export type AgentModeSettings = {
  /** Default stages for the composer's next run. Missing = Plan and Build. */
  stages?: AgentWorkStage[];
  /** Pre-stages default mode, still honoured when `stages` is missing. */
  workMode?: AgentWorkMode;
  /** Rounds a team may take to reach the goal (1–8). Missing = 4. */
  teamRounds?: number;
  /**
   * Preferred Plan agent — the one that reads the repo and decides what the
   * sub-tasks are. Empty = Automatic. May be `agent:model`.
   */
  planAgent?: string | null;
  /** Preferred Build agent. Empty = Automatic. May be `agent:model`. */
  build?: string | null;
  /** Set per run from the Test stage; kept for older settings files. */
  test?: boolean;
  /** Preferred Test agent. Empty = Automatic. May be `agent:model`. */
  testAgent?: string | null;
  /** Continue on the next connected model when quota runs out. Missing = on. */
  failover?: boolean;
  /**
   * Pro and Team: Enhance and commit messages go to OpenPrompt's hosted models
   * before the connected agents. Missing = on. Agent Mode never uses them.
   */
  preferOpenPrompt?: boolean;
};
export type AgentBinding = {
  /** The validated command, e.g. `npx -y @agentclientprotocol/claude-agent-acp`. */
  command: string;
  /** Which row of the agent table this is - `claude`, `gemini`, `codex`… */
  agentId: string;
  label?: string | null;
  /** ACP protocol version the agent negotiated. */
  protocol: number;
  /** What the agent called itself during `initialize`. */
  agent?: string | null;
  agentVersion?: string | null;
  /** Version of the underlying CLI, when it is on PATH. */
  cliVersion?: string | null;
  /** Models this agent offered at connect time — empty if it offers no choice. */
  models?: { id: string; label: string }[];
  /** The one the user picked, or absent for the CLI's own default. */
  model?: string | null;
  /**
   * The CLI's own words when it refused for want of a sign-in. Present means
   * the agent is connected but has no account behind it, so prompts will fail;
   * absent means no evidence of a problem, not proof of a good session.
   */
  authError?: string | null;
  /** Why the last health probe got no answer from it (not a sign-in), if it didn't. */
  problem?: string | null;
  /** When the handshake last succeeded. */
  at: number;
};
/** An agent OpenPrompt can launch. Commands come from the ACP registry. */
export type AgentRow = {
  id: string;
  label: string;
  /** The CLI it fronts - what you install and sign in to. */
  cli: string;
  cliFound: boolean;
  cliPath: string | null;
  /** What to run to install this CLI - shown when it isn't on PATH. */
  install: string;
  cliVersion?: string | null;
  /** How it would start here, or null when there is no way to. */
  command: string | null;
  via: 'path' | 'npx' | null;
  /**
   * What is missing before it can connect: the CLI itself, or only the adapter
   * that drives it (Claude, Codex), which Connect downloads on its own.
   */
  setup?: 'cli' | 'adapter' | null;
  /**
   * That next step needs Node.js, there is none here, and OpenPrompt has no
   * build of it to fetch for this kind of computer. Rare: the user installs it.
   */
  needsNode?: boolean;
  /**
   * Install / Connect will first download OpenPrompt's own Node.js (about 50 MB,
   * once): this machine has none, or one too old. Nothing for the user to do.
   */
  fetchesNode?: boolean;
  /** The team does not allow this agent: it cannot be connected, and never runs. */
  blocked?: boolean;
  /** Its CLI refused Connect's flags (too old, or another program by that name). */
  outdated?: boolean;
  connected: boolean;
  /** Handshake metadata when this row is connected. */
  binding?: Partial<AgentBinding> | null;
  /** Connected, but its usage needs something only the user can do (open the app). */
  usageHint?: string | null;
};
export type Store = {
  projects: Project[];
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

/** Grants, keyed as `project:<projectId>` / `cli:<agentId>` / `ide`. */
export type PermissionState = { granted: Record<string, { grantedAt: number }> };
export const permissionStatus = () => invoke<PermissionState>('permission_status');
export const grantPermission = (key: string) =>
  invoke<PermissionState>('permission_grant', { key });
export const revokePermission = (key: string) =>
  invoke<PermissionState>('permission_revoke', { key });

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
  /** Named agents a project may define; `null` is unlimited. */
  teamAgents?: { limit: number | null };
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

/** Debounced plan check - same path the app uses on project/git/agent events. */
export const ACCOUNT_EVENT = 'account';
/** A background probe changed what is known about an agent's sign-in or health. */
export const AGENT_HEALTH_EVENT = 'agent-health';
export const syncAccount = () => invoke<AccountState>('account_sync');

/** Patch app settings. Only the keys passed here change; the backend keeps the rest. */
export const SETTINGS_CHANGED = 'openprompt:settings-changed';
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

export const saveSettings = (patch: Partial<Settings>) =>
  invoke<Store>('set_settings', patch).then(s => {
    window.dispatchEvent(new CustomEvent<Store>(SETTINGS_CHANGED, { detail: s }));
    return s;
  });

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

export type NoteListItem = { id: string; title: string; updatedAt: number };
export type Note = {
  id: string;
  projectId: string;
  title: string;
  delta: string;
  text: string;
  updatedAt: number;
};
export const listNotes = (projectId: string) => invoke<NoteListItem[]>('list_notes', { projectId });
export const getNote = (id: string) => invoke<Note>('get_note', { id });
export const createNote = (projectId: string) => invoke<Note>('create_note', { projectId });
export const saveNote = (id: string, title: string, delta: string, text: string) =>
  invoke<Note>('save_note', { id, title, delta, text });
export const renameNote = (id: string, title: string) => invoke<Note>('rename_note', { id, title });
export const deleteNote = (id: string) => invoke<void>('delete_note', { id });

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
/** A running Agent Mode turn's changes so far, refreshed from its mini-git window. */
export const syncChanges = (promptId: string) => invoke<FileChange[]>('sync_changes', { promptId });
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
  | 'deleteChats'
  | 'deletePrompts'
  | 'deleteNotes'
  | 'deleteProjects'
  | 'createChats'
  | 'createNotes'
  | 'manageTeamAgents'
  | 'connectAgents'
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
  /** Agent ids that may run; null = any. */
  agents: string[] | null;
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
/** Start an installed editor (`editors()` ids) with nothing open. */
export const openEditor = (editor: string) => invoke('open_editor', { editor });
export type EditorRow = { id: string; label: string };
export const editors = () => invoke<EditorRow[]>('editors');

/**
 * True while this window is up - not hidden to the tray, not minimized. A timer
 * whose refresh starts programs (git, agent CLIs) skips its tick otherwise, so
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
/** Agent setup on this machine: who can run, who is connected, and what is stored. */
export type AgentStatus = {
  /** At least one validated binding is stored. */
  bound: boolean;
  /** Every connected binding (the universal roster). */
  bindings: AgentBinding[];
  /** First connected binding, or `{}` - kept for older callers. */
  binding: Partial<AgentBinding>;
  /** Every agent OpenPrompt can launch, and its state on this machine. */
  agents: AgentRow[];
  /** Toggles: on while anyone is connected, unless off. Off if the roster is empty. */
  enhanceAgent: boolean;
  commitAgent: boolean;
  /** npx is available, so adapters can be fetched on demand. */
  npx: boolean;
};
/**
 * Window event carrying the newest AgentStatus, whoever fetched it - so a Connect
 * in Settings shows in the top bar without anything asking again.
 */
export const AGENT_STATUS_CHANGED = 'openprompt:agent-status';
let lastAgentStatus: AgentStatus | null = null;
let agentStatusInFlight: Promise<AgentStatus> | null = null;
/** The last status any screen received, so a screen can render it at once on return. */
export const cachedAgentStatus = () => lastAgentStatus;
/** Someone who can answer a prompt: connected, and signed in. */
export const anyAgentReady = (status: AgentStatus) =>
  status.agents.some(a => a.connected && !a.binding?.authError);
/** Keep `status` as the last known one and tell every open screen. */
export const rememberAgentStatus = (status: AgentStatus) => {
  lastAgentStatus = status;
  window.dispatchEvent(new CustomEvent<AgentStatus>(AGENT_STATUS_CHANGED, { detail: status }));
  return status;
};
/**
 * One request at a time: several open screens asking together share the answer.
 * `refresh` starts each CLI to recheck version and sign-in. A tab opening the
 * list passes false, so switching panes does not launch those programs.
 */
export const agentStatus = (refresh = false) => {
  if (!refresh && agentStatusInFlight) return agentStatusInFlight;
  const request = invoke<AgentStatus>('acp_status', { refresh })
    .then(rememberAgentStatus)
    .finally(() => {
      if (!refresh) agentStatusInFlight = null;
    });
  if (!refresh) agentStatusInFlight = request;
  return request;
};
/**
 * Look for the CLIs again without starting any: for a list that was left for a
 * terminal or a browser and is now back, so what was installed there shows up.
 */
export const rescanAgents = () =>
  invoke<AgentStatus>('acp_status', { refresh: false, rescan: true }).then(rememberAgentStatus);

// Agent Mode: CLIs on one task (agents.rs). Plan, route, fail over, persist.

export type AgentTaskKind =
  | 'plan'
  | 'reasoning'
  | 'review'
  | 'code'
  | 'test'
  | 'docs'
  | 'research'
  /** A conversational reply - one agent answers, nothing is planned or built. */
  | 'chat';
export type AgentAttempt = {
  agent: string;
  error: string;
  /** True when the error was a quota / rate / token limit - the failover case. */
  limit: boolean;
  at: number;
};
export type AgentSubTask = {
  id: number;
  title: string;
  kind: AgentTaskKind;
  instruction: string;
  /** Agent currently assigned (may change on failover), null before routing. */
  agent: string | null;
  /**
   * Model this step ran on when Automatic sized one (`model`) or a team agent
   * named one (`agent:model`); null for the agent's own default.
   */
  model?: string | null;
  /** Team-agent role description, set only on @mention runs. */
  role?: string;
  /** Team runs: the last round this member reported in. */
  round?: number;
  /** Set when this member is a remote A2A agent, to its base URL. */
  remote?: string | null;
  status: 'pending' | 'running' | 'done' | 'failed';
  output: string;
  attempts: AgentAttempt[];
  /** Bedrock tokens for this step. 0 when a local CLI ran it (they don't report). */
  inputTokens?: number;
  outputTokens?: number;
};
/** One entry of the agent-to-agent channel: hand-offs, failovers, plan notes. */
export type AgentPipelineMessage = {
  from: string;
  to: string;
  /** `request` = one team member asking another; `review` = the coordinator's verdict. */
  kind: 'plan' | 'handoff' | 'failover' | 'context' | 'error' | 'request' | 'review';
  text: string;
  at: number;
};
/** The whole pipeline run. */
export type AgentTask = {
  id: number;
  projectId: string;
  folder: string;
  goal: string;
  /**
   * The brief this turn ran under - or `chat` for a conversational reply that
   * planned and built nothing. Older saved chats have none (Build).
   */
  mode?: AgentWorkMode | 'chat';
  /** The stages this turn ran, in order. Older saved chats have none. */
  stages?: AgentWorkStage[];
  /** The Plan stage's words, when the planner wrote some ahead of its steps. */
  plan?: string | null;
  /** Team runs: rounds worked so far. */
  rounds?: number;
  /** Team runs: the coordinator's latest plain-language verdict. */
  summary?: string;
  /** Prompt row this turn was stored as; its file changes are the turn's diff. */
  promptId?: string | null;
  /** The tools a finished chat turn used, as its saved parts recorded them. */
  tools?: AgentLiveTool[];
  /** Earlier turns of this chat, oldest first. The task itself is the last one. */
  history?: AgentTask[];
  phase: 'planning' | 'running' | 'done' | 'error' | 'cancelled';
  planner: string | null;
  plannerInputTokens?: number;
  plannerOutputTokens?: number;
  startedAt: number;
  finishedAt: number | null;
  subtasks: AgentSubTask[];
  /** Names of the @mentioned team agents, when this run was one. */
  team?: string[];
  /** A2A contextId every member of this run files its task under. */
  a2aContextId?: string;
  /** Base URL of the local A2A server that served this run. */
  a2aBase?: string;
  messages: AgentPipelineMessage[];
  contextUri: string;
  error: string | null;
};
/** One provider-reported rate-limit gauge. */
export type AgentUsageWindow = {
  /** "5-hour", "current session", "monthly · auto", "Gemini · weekly"… */
  label: string;
  usedPercent: number;
  /** Epoch ms when the window resets, when the provider reported it. */
  resetsAt: number | null;
  /** A per-model or sub-pool window - running dry doesn't exhaust the agent. */
  soft?: boolean;
  /** Absolute tokens, when the meter is a pool rather than a provider percent. */
  used?: number;
  limit?: number;
};
/** Per-agent usage from the gateway: plan, provider windows, and our meters. */
export type AgentUsage = {
  id: string;
  label: string;
  installed: boolean;
  /** Subscription tier ("Pro", "Pro+", "Plus", "Max"…) or null if not signed in. */
  plan: string | null;
  /** Why a run on this agent would fail right now (sign-in gone), or null. */
  problem?: string | null;
  /** What kind of limit this provider meters, e.g. "5-hour + weekly windows". */
  limitKinds: string;
  windows: AgentUsageWindow[];
  /** No live gauges: Claude's session logs, or Copilot's turns run through OpenPrompt. */
  measured: MeasuredUsage | null;
  prompts24h: number;
  prompts7d: number;
  pipelineCalls24h: number;
  pipelineCalls7d: number;
  limitHits7d: number;
  /** Set while the agent sits out routing after a limit error. */
  cooldownUntil: number | null;
  /** Quota ≥95% used on a window — routing switches away before a call fails. */
  exhaustedUntil: number | null;
};
export type AgentContextItem = {
  id: string;
  at: number;
  goal: string;
  /** Name the user gave this chat; null means it is titled by its goal. */
  title?: string | null;
  mode?: 'plan' | 'build';
  cli?: string;
};

export type AgentSessionMode = 'plan' | 'build';
export type AgentSessionStatus = 'idle' | 'running' | 'error' | 'cancelled';
export type AgentSessionPart =
  | { type: 'text'; text: string }
  | {
      type: 'tool';
      id: string;
      kind:
        'read' | 'edit' | 'delete' | 'move' | 'search' | 'execute' | 'think' | 'fetch' | 'other';
      title: string;
      path: string | null;
      status: string;
    }
  | { type: 'todo'; text: string; status: string }
  | { type: 'error'; text: string }
  | { type: 'prompt'; id: string };
export type AgentSessionMessage = {
  id: string;
  role: 'user' | 'assistant';
  parts: AgentSessionPart[];
  createdAt: number;
};
export type AgentSession = {
  id: string;
  projectId: string;
  folder: string;
  title: string;
  mode: AgentSessionMode;
  cli: string;
  status: AgentSessionStatus;
  error: string | null;
  promptId?: string | null;
  createdAt: number;
  updatedAt: number;
  messages: AgentSessionMessage[];
};
export const AGENT_SESSION_EVENT = 'agent-session';

export const promptAgentSession = (
  projectId: string,
  folder: string,
  text: string,
  sessionId?: string | null,
  mode?: AgentSessionMode | null,
  cli?: string | null
) =>
  invoke<{ started: boolean; sessionId: string }>('agent_session_prompt', {
    projectId,
    folder,
    text,
    sessionId: sessionId ?? null,
    mode: mode ?? null,
    cli: cli ?? null,
  });
export const getAgentSession = (sessionId: string) =>
  invoke<AgentSession>('agent_session_get', { sessionId });
export const setAgentSessionMode = (sessionId: string, mode: AgentSessionMode) =>
  invoke<AgentSession>('agent_session_set_mode', { sessionId, mode });
export const setAgentSessionCli = (sessionId: string, cli: string) =>
  invoke<AgentSession>('agent_session_set_cli', { sessionId, cli });

export type AgentModeStatus = {
  running: boolean;
  task: AgentTask | null;
  session?: AgentSession | null;
  /** Agent ids installed on this machine - the pipeline's roster. */
  available: string[];
  /** Sub-task kind → agent preference order (first installed wins). */
  routes: { kind: AgentTaskKind; agents: string[] }[];
  stages: AgentWorkStage[];
  /** The stages the next run uses when the composer sends none. */
  activeStages: AgentWorkStage[];
  /** Per-agent plan, windows, activity and cooldown - the usage panel. */
  usage: AgentUsage[];
  /** Where the persistent context lives (OpenViking file-system paradigm). */
  contextUri: string;
  contextTasks: number;
  contextItems: AgentContextItem[];
  contextAbstract: string;
};

export const agentModeStatus = (projectId: string, refresh = false) =>
  invoke<AgentModeStatus>('agent_mode_status', { projectId, refresh });

/** One tool the running agent used: what, on which file, and whether it is done. */
export type AgentLiveTool = {
  id: string;
  /** ACP kinds: read, edit, delete, move, search, execute, think, fetch, other. */
  kind: 'read' | 'edit' | 'delete' | 'move' | 'search' | 'execute' | 'think' | 'fetch' | 'other';
  title: string;
  path: string | null;
  status: 'running' | 'done' | 'error';
  at: number;
};
/** The agent's own to-do list, when it keeps one. */
export type AgentLiveTodo = { text: string; status: 'pending' | 'running' | 'done' };
/**
 * Live view of one step while it runs - the payload of every `agent-stream`
 * event. Text is everything said so far; tools and files accumulate; `done`
 * marks the last snapshot before the step's result lands.
 */
export type AgentStream = {
  projectId: string;
  taskId: number;
  sessionId?: string;
  /** Sub-task id (1-based); 0 is a team run's coordinator. */
  step: number;
  agent: string;
  text: string;
  tools: AgentLiveTool[];
  files: string[];
  todos: AgentLiveTodo[];
  done: boolean;
  at: number;
};
export const AGENT_STREAM_EVENT = 'agent-stream';
export const cancelAgentTask = () => invoke<{ cancelled: boolean }>('agent_cancel_task');
/** Forget the project's persisted viking:// agent context. */
export const clearAgentContext = (projectId: string) =>
  invoke<{ cleared: number }>('agent_clear_context', { projectId });
export const deleteAgentContextTask = (projectId: string, taskId: string) =>
  invoke<{ deleted: boolean }>('agent_delete_context_task', { projectId, taskId });
/** Rename a saved chat. An empty title reverts to the goal-based one. */
export const renameAgentContextTask = (projectId: string, taskId: string, title: string) =>
  invoke<{ title: string | null }>('agent_rename_context_task', { projectId, taskId, title });
/** Clear the in-memory task. Viking context is kept; fails while a task runs. */
export const newAgentChat = () => invoke<{ cleared: boolean }>('agent_new_chat');
/** A named agent ("Frontend Developer") the composer can @mention. Per project. */
export type TeamAgent = {
  id: string;
  projectId: string;
  name: string;
  description: string;
  /** Set when this is a remote A2A agent we call rather than run locally. */
  url: string;
  /**
   * The agent this one runs on, optionally `agent:model` — the same shape the
   * pipeline roles use, and the equivalent of an agent definition naming its
   * model in front matter. Empty means the pipeline picks.
   */
  model: string;
  createdAt: number;
};
export const listTeamAgents = (projectId: string) =>
  invoke<TeamAgent[]>('list_team_agents', { projectId });
/** Create (no id) or update one named agent. Names are unique per project. */
export const saveTeamAgent = (
  projectId: string,
  name: string,
  description: string,
  url: string,
  id?: string,
  model?: string
) =>
  invoke<TeamAgent>('save_team_agent', {
    projectId,
    name,
    description,
    url,
    id: id ?? null,
    model: model ?? '',
  }).then(r => {
    notifyTeamAgentsChanged();
    return r;
  });

/** One team agent as an addressable A2A agent. */
export type A2AEndpoint = {
  name: string;
  /** True when the agent lives elsewhere and we only call it. */
  remote: boolean;
  url: string;
  card: string;
};
/** Start the local A2A server and report where each agent is reachable. */
export const a2aEndpoints = (projectId: string) =>
  invoke<{ base: string; agents: A2AEndpoint[] }>('a2a_endpoints', { projectId });
export const deleteTeamAgent = (id: string) =>
  invoke<void>('delete_team_agent', { id }).then(r => {
    notifyTeamAgentsChanged();
    return r;
  });

/** Fired after any team-agent write, so every list on screen reloads. */
export const TEAM_AGENTS_CHANGED = 'openprompt:team-agents-changed';
export const notifyTeamAgentsChanged = () =>
  window.dispatchEvent(new CustomEvent(TEAM_AGENTS_CHANGED));

/** Unmatched `@Name` tokens in the composer, mirrored as chips in the Agents list. */
export const PENDING_TEAM_AGENTS = 'openprompt:pending-team-agents';
export type PendingTeamAgentsDetail = { projectId: string; names: string[] };
export const notifyPendingTeamAgents = (projectId: string, names: string[]) => {
  window.dispatchEvent(
    new CustomEvent<PendingTeamAgentsDetail>(PENDING_TEAM_AGENTS, { detail: { projectId, names } })
  );
};
/** Smart Enhance for a role brief - rewritten as a role, not as a task to do. */
export const enhanceTeamAgent = (
  projectId: string,
  folder: string,
  name: string,
  description: string
) => invoke<{ text: string }>('enhance_team_agent', { projectId, folder, name, description });

/** Smart (project context) or Quick (draft alone) Enhance for the Agent Mode composer. */
export const enhanceAgentDraft = (projectId: string, folder: string, text: string, quick = false) =>
  invoke<{ text: string }>('agent_enhance_draft', { projectId, folder, text, quick });
export const cancelEnhanceAgentDraft = () => invoke<void>('agent_cancel_enhance');

/** rtk (github.com/rtk-ai/rtk): CLI proxy that compresses bash output agents read. */
export type RtkStatus = {
  installed: boolean;
  version: string | null;
  on: boolean;
  /** First lines of `rtk gain` - the savings dashboard. */
  gain: string | null;
};
export const rtkStatus = () => invoke<RtkStatus>('rtk_status');
export const rtkEnable = (folder: string | null) =>
  invoke<{ agents: Record<string, string>; status: RtkStatus }>('rtk_enable', { folder });
export const rtkDisable = () => invoke<{ status: RtkStatus }>('rtk_disable');
/** One output line from a running install: `{ agent, line }`. */
export const AGENT_INSTALL_EVENT = 'agent-install';
/** Install this agent's CLI (and adapter) with its row's command; `update` reinstalls it. */
export const installAgent = (agent: string, update = false) =>
  invoke<AgentStatus>('acp_install', { agent, update }).then(rememberAgentStatus);
/** Disconnect and remove this agent's CLI; `stillAt` is another copy left on PATH. */
export const uninstallAgent = (agent: string) =>
  invoke<AgentStatus & { stillAt?: string | null }>('acp_uninstall', { agent }).then(s => {
    rememberAgentStatus(s);
    return s;
  });
/** Run the ACP handshake and store the agent only if it answers. */
export const connectAgent = (agent: string) =>
  invoke<AgentStatus>('acp_bind', { agent, command: null }).then(rememberAgentStatus);
/**
 * Re-run the handshake for an already-connected agent and replace what is
 * stored. The same call as connecting: signing a CLI in happens outside this
 * app, so re-asking is the only way to notice that it worked — and the reason
 * disconnecting and reconnecting used to be the only cure.
 */
export const refreshAgent = (agent: string) =>
  invoke<AgentStatus>('acp_bind', { agent, command: null }).then(rememberAgentStatus);
/** Drop one agent from the shared roster (or every agent when omitted). */
export const disconnectAgent = (agent?: string) =>
  invoke<AgentStatus>('acp_unbind', { agent: agent ?? null }).then(rememberAgentStatus);
/** Run this agent's CLI on a model; '' hands the choice back to the CLI. */
export const setAgentModel = (agent: string, model: string) =>
  invoke<AgentStatus>('acp_set_model', { agent, model }).then(rememberAgentStatus);

/** Commit message for selected files, from a connected agent's CLI via their diff. */
export const suggestCommit = (folder: string, paths: string[]) =>
  invoke<{
    summary: string;
    description: string;
    prompts: number;
    source: 'agent' | 'prompts';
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

// -- per-project context: instructions + index (prompts/changes + user paths) --

export type IndexPath = { path: string; kind: 'file' | 'folder' };
export type ProjectContext = {
  instructions: string;
  enabled: boolean;
  indexOn: boolean;
  promptCount: number;
  changeFileCount: number;
  noteCount: number;
  paths: IndexPath[];
  fileCount: number;
  /** Agent Mode chats folded into the same universal index. */
  agentTaskCount: number;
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
  saved: { prompts: IndexSize; notes: IndexSize; chats: IndexSize; agentTasks: IndexSize };
  /** Prompts captured with no folder, or one outside every project folder. */
  unplacedPrompts: number;
  total: IndexSize & { chunks: number };
};
/** What the index holds, folder by folder. Walks each folder on disk. */
export const indexDetails = (projectId: string) =>
  invoke<IndexDetails>('index_details', { projectId });
export const setProjectContext = (
  id: string,
  patch: { instructions?: string; enabled?: boolean; indexOn?: boolean }
) => invoke<Store>('set_project_context', { id, ...patch });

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
  /** Agents that get a cell; empty means every connected one. */
  agents: string[];
  /** "Hide for 1 hour" - epoch ms, 0 when not hidden. */
  snoozedUntil: number;
  /** Collapsed to a tab, like a minimized window. */
  minimized?: boolean;
};
export type NotchWorkState = 'attention' | 'running' | 'done' | 'idle';
export type NotchWindow = {
  label: string;
  usedPercent: number;
  resetsAt?: number | null;
  /** A per-model or sub-pool window. */
  soft?: boolean;
  used?: number;
  limit?: number;
};
/** Tokens and requests over the last 5 hours / week, when no quota is reported. */
export type MeasuredUsage = {
  tokens5h: number;
  requests5h: number;
  tokens7d: number;
  requests7d: number;
  /** `chats`: our own turns through the agent (Copilot); absent: Claude session logs. */
  source?: 'chats';
};
export type NotchCell = {
  id: string;
  label: string;
  /** `stale` keeps the last reading; `none` has never read one. */
  status: 'ok' | 'stale' | 'none';
  windows: NotchWindow[];
  /** Index of the window the ring shows. */
  headline: number | null;
  /** Index of the weekly window, for the optional second ring. */
  weekly: number | null;
  /** Relay-measured usage when the provider reports no windows (Copilot). */
  measured: MeasuredUsage | null;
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
  /** Agent Mode runs: the agents the run is using right now. */
  agents: string[];
};
export type NotchSnapshot = {
  cells: NotchCell[];
  sessions: NotchSession[];
  config: NotchConfig;
  /** Every agent that can have a cell, for the Settings picker. */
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
