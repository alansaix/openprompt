import { invoke } from '@tauri-apps/api/core';

import { GITHUB_CLIENT_ID } from './github-app';

export type Prompt = {
  id: string;
  text: string;
  source: string;
  at: number;
  favorite?: boolean;
  // file-change tracking (projects with a linked folder)
  changes?: number;
  revertedChanges?: number;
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
  /**
   * The workspace folders this project owns. A prompt typed in an IDE is filed
   * under the project whose folder contains it — folders are the routing key,
   * so a project must have at least one. Longest match wins for nested repos.
   */
  folders?: string[];
  /** Pre-multi-folder single path; read as `folders: [path]` if present. */
  path?: string;
  /**
   * Whether this project is being monitored. All projects run in parallel and
   * a new one starts active; this is a per-project pause, not a selection.
   * Missing means active, so projects created before this keep working.
   */
  active?: boolean;
  // per-project context (see src-tauri/src/context.rs); missing = "" / on
  instructions?: string;
  contextOn?: boolean;
  /** When false, Enhance skips indexed files (instructions/prompts still apply). */
  indexOn?: boolean;
  /** User-added file/folder roots for the project index. */
  indexPaths?: string[];
};
export type Settings = {
  autostart: boolean;
  background: boolean;
  // per-IDE capture toggles; a missing key means "on"
  sources?: Record<string, boolean>;
  // capture-engine toggles (disk/ax default on; mcp default off);
  // a missing key means "on"
  engines?: Record<string, boolean>;
  /** The agent binding written by `connectAgent` once its handshake
   *  succeeded. Its presence is what makes later runs skip setup. */
  agent?: AgentBinding;
  /** Which jobs the connected agent does. Absent means "follow the
   *  connection": connecting opts you into both. The aipub.io API takes over
   *  whichever one is switched off — and covers the other if the agent fails. */
  enhanceAgent?: boolean;
  commitAgent?: boolean;
};
export type AgentBinding = {
  /** The validated command, e.g. `npx -y @agentclientprotocol/claude-agent-acp`. */
  command: string;
  /** Which row of the agent table this is — `claude`, `gemini`, `codex`… */
  agentId: string;
  label?: string | null;
  /** ACP protocol version the agent negotiated. */
  protocol: number;
  /** What the agent called itself during `initialize`. */
  agent?: string | null;
  agentVersion?: string | null;
  /** Version of the underlying CLI, when it is on PATH. */
  cliVersion?: string | null;
  /** When the handshake last succeeded. */
  at: number;
};
/** One agent OpenPrompt knows how to launch. Commands come from the official
 *  ACP registry, and are proven by the handshake before anything is stored. */
export type AgentRow = {
  id: string;
  label: string;
  /** The CLI it fronts — what you install and sign in to. */
  cli: string;
  cliFound: boolean;
  cliPath: string | null;
  cliVersion?: string | null;
  /** How it would start here, or null when there is no way to. */
  command: string | null;
  via: 'path' | 'npx' | null;
  connected: boolean;
};
export type Store = {
  projects: Project[];
  settings?: Settings;
  /** Post-signup onboarding has run. Root-level on purpose: set_settings
   * rewrites the whole settings object and would drop it. */
  onboarded?: boolean;
};

export const getStore = () => invoke<Store>('get_store');

/** Patch app settings. Only the keys passed here change — the backend keeps
 *  the rest, so a partial update can never drop the other toggles. */
export const saveSettings = (patch: Partial<Settings>) => invoke<Store>('set_settings', patch);

/** The index (embedding) model row for Settings. */
export type ModelStatus = {
  which: 'index';
  label: string;
  detail: string;
  downloaded: boolean;
  /** Partial cache after an interrupted download — not usable yet. */
  incomplete?: boolean;
  sizeMb: number;
  downloadMb: number;
  path: string;
};
/** `model-download` event payload streamed while a download runs. */
export type ModelDownloadEvent = {
  which: 'index';
  phase: 'downloading' | 'done' | 'error';
  file?: string;
  done?: number;
  total?: number;
  error?: string;
};
export const getModels = () => invoke<ModelStatus[]>('models_status');
export const downloadModel = (which: string) => invoke('download_model', { which });

/** Folders a project owns, tolerating the pre-multi-folder `path` field. */
export const projectFolders = (p: Project): string[] =>
  p.folders?.length ? p.folders : p.path ? [p.path] : [];

export const createProject = (name: string, folders: string[]) =>
  invoke<Store>('create_project', { name, folders });
export const setProjectFolders = (id: string, folders: string[]) =>
  invoke<Store>('set_project_folders', { id, folders });

/** Missing `active` means monitored — keeps pre-existing projects working. */
export const isActive = (p: Project) => p.active !== false;
export const setProjectActive = (id: string, active: boolean) =>
  invoke<Store>('set_project_active', { id, active });

// "Load older" pagination: prompts strictly older than the cursor, newest
// first, 200 per page; fewer than 200 back means there are no more.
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
export const getChanges = (promptId: string) => invoke<FileChange[]>('get_changes', { promptId });
export const revertPrompt = (id: string) =>
  invoke<{ reverted: string[]; skipped: string[] }>('revert_prompt', { id });

// -- git: repository state of the folders a project watches (see src-tauri/src/git.rs) --
//
// Deliberately separate from FileChange above. A FileChange is what one prompt
// did; a GitFile is what is uncommitted in the folder right now. A prompt's
// change can already be committed, and the working tree holds edits no prompt
// made — the UI never adds the two together.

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
  /** Full parent hashes, first-parent first — what the branch graph is drawn from. */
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
  | 'delete-branch';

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
/** Agent setup on this machine: which agents can run here, which one is
 *  connected, and what is stored. */
export type AgentStatus = {
  /** A validated command is stored — setup can be skipped. */
  bound: boolean;
  /** The stored binding, or `{}` when nothing is connected yet. */
  binding: Partial<AgentBinding>;
  /** Every agent OpenPrompt can launch, and its state on this machine. */
  agents: AgentRow[];
  /** Effective values of the feature toggles: connecting an agent turns both
   *  on unless the user has explicitly turned one off. */
  enhanceAgent: boolean;
  commitAgent: boolean;
  /** npx is available, so adapters can be fetched on demand. */
  npx: boolean;
};
export const agentStatus = () => invoke<AgentStatus>('acp_status');

// -- Agent Mode: the three connected CLIs collaborating on one task --
//
// A task is planned by the best available "reasoning" agent, its sub-tasks are
// routed to the agent whose model fits each kind (src-tauri/src/agents.rs),
// results are relayed agent-to-agent, quota errors fail over automatically,
// and the finished task is committed to an OpenViking-style viking:// context
// store so a brand-new session resumes with what was learned.

export type AgentTaskKind = 'plan' | 'reasoning' | 'review' | 'code' | 'test' | 'docs' | 'research';
export type AgentAttempt = {
  agent: string;
  error: string;
  /** True when the error was a quota / rate / token limit — the failover case. */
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
  status: 'pending' | 'running' | 'done' | 'failed';
  output: string;
  attempts: AgentAttempt[];
};
/** One entry of the agent-to-agent channel: hand-offs, failovers, plan notes. */
export type AgentPipelineMessage = {
  from: string;
  to: string;
  kind: 'plan' | 'handoff' | 'failover' | 'context' | 'error';
  text: string;
  at: number;
};
/** The whole pipeline run — also the payload of every `agent-pipeline` event. */
export type AgentTask = {
  id: number;
  projectId: string;
  folder: string;
  goal: string;
  phase: 'planning' | 'running' | 'done' | 'error' | 'cancelled';
  planner: string | null;
  startedAt: number;
  finishedAt: number | null;
  subtasks: AgentSubTask[];
  messages: AgentPipelineMessage[];
  contextUri: string;
  error: string | null;
};
/** One provider-reported rate-limit gauge. Every agent has a live source
 *  now: Codex's session snapshot, Claude's own usage endpoint, Cursor's
 *  dashboard summary, Antigravity's local language server. */
export type AgentUsageWindow = {
  /** "5-hour", "current session", "monthly · included usage", "Gemini · weekly"… */
  label: string;
  usedPercent: number;
  /** Epoch ms when the window resets, when the provider reported it. */
  resetsAt: number | null;
  /** A per-model or sub-pool window — running dry doesn't exhaust the agent. */
  soft?: boolean;
};
/** Per-agent usage as the gateway sees it (src-tauri/src/gateway.rs): the
 *  subscription plan when a local file names it, provider windows when
 *  reported, our own activity counts, and the limit-cooldown state routing
 *  steers around. */
export type AgentUsage = {
  id: string;
  label: string;
  installed: boolean;
  /** Subscription tier ("Pro", "Pro+", "Plus", "Max"…) or null when the
   *  agent isn't signed in. */
  plan: string | null;
  /** What kind of limit this provider meters, e.g. "5-hour + weekly windows". */
  limitKinds: string;
  windows: AgentUsageWindow[];
  /** Claude fallback when its live endpoint is unreachable (API-key sign-in,
   *  offline): actual tokens measured from its own local session logs. */
  measured: {
    tokens5h: number;
    requests5h: number;
    tokens7d: number;
    requests7d: number;
  } | null;
  prompts24h: number;
  prompts7d: number;
  pipelineCalls24h: number;
  pipelineCalls7d: number;
  limitHits7d: number;
  /** Set while the agent sits out routing after a limit error. */
  cooldownUntil: number | null;
  /** Set when the provider's own snapshot says the quota is over (≥95% of a
   *  window used) — routing switches away before a call ever fails. */
  exhaustedUntil: number | null;
};
export type AgentModeStatus = {
  running: boolean;
  task: AgentTask | null;
  /** Agent ids installed on this machine — the pipeline's roster. */
  available: string[];
  /** Sub-task kind → agent preference order (first installed wins). */
  routes: { kind: AgentTaskKind; agents: string[] }[];
  /** Per-agent plan, windows, activity and cooldown — the usage panel. */
  usage: AgentUsage[];
  /** Where the persistent context lives (OpenViking file-system paradigm). */
  contextUri: string;
  contextTasks: number;
  contextAbstract: string;
};

export const agentModeStatus = (projectId: string) =>
  invoke<AgentModeStatus>('agent_mode_status', { projectId });
/** Start a pipeline run. Progress streams on the `agent-pipeline` event. */
export const runAgentTask = (projectId: string, folder: string, goal: string) =>
  invoke<{ started: boolean }>('agent_run_task', { projectId, folder, goal });
export const cancelAgentTask = () => invoke<{ cancelled: boolean }>('agent_cancel_task');
/** Forget the project's persisted viking:// agent context. */
export const clearAgentContext = (projectId: string) =>
  invoke<{ cleared: number }>('agent_clear_context', { projectId });
/** Run the ACP handshake for one agent and store it only if the agent answers.
 *  Rejects with the reason when it doesn't. */
export const connectAgent = (agent: string) =>
  invoke<AgentStatus>('acp_bind', { agent, command: null });
export const disconnectAgent = () => invoke<AgentStatus>('acp_unbind');

/** Commit message for the selected files, written by the connected agent's CLI
 *  from their diff (staged + unstaged + new files). Falls back to the prompts
 *  whose tracked changes touched them — `source` says which one answered, and on
 *  the fallback `error` says why the agent didn't. Nothing leaves the machine. */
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

const githubClientId = () =>
  (import.meta.env.VITE_GITHUB_CLIENT_ID as string | undefined)?.trim() ||
  GITHUB_CLIENT_ID ||
  undefined;
export const githubDeviceAuthorize = () =>
  invoke<GitHubDevice>('github_device_authorize', { clientId: githubClientId() });
/** `pending` while the user is still in the browser. */
export const githubDevicePoll = (deviceCode: string) =>
  invoke<{ status: 'pending' | 'connected'; interval?: number; github?: GitHubStatus }>(
    'github_device_poll',
    { clientId: githubClientId(), deviceCode }
  );
export const openUrl = (url: string) => invoke('open_url', { url });

/** Clone a GitHub repo (`owner/repo` or a URL) into `destDir`, using the
 *  connected token when present so private repos work. Returns the path of
 *  the new clone, ready to attach as a project folder. */
export const githubClone = (repo: string, destDir: string) =>
  invoke<{ path: string; name: string }>('github_clone', { repo, destDir });

/** Tray enhance popup state — polled while the panel is open. */
export type EnhanceStatus = {
  available: boolean;
  busy: boolean;
  draft: string;
  source: string;
};
export const enhanceStatus = () => invoke<EnhanceStatus>('enhance_status');
export const enhanceTrigger = (mode: 'full' | 'wording') =>
  invoke<void>('enhance_trigger', { mode });
export const enhancePopupHide = () => invoke<void>('enhance_popup_hide');

// -- per-project context: instructions + index (prompts/changes + user paths) --

export type IndexPath = { path: string; kind: 'file' | 'folder' };
export type ProjectContext = {
  instructions: string;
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

/** Write (or remove) OpenPrompt.context.mdc in the project folder. */
export const syncIdeContext = (projectId: string, write: boolean) =>
  invoke<{ folder: string; written: string[] }>('sync_ide_context', { projectId, write });
