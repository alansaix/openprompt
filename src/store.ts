import { invoke } from '@tauri-apps/api/core';

export type Prompt = {
  id: string;
  text: string;
  source: string;
  at: number;
  favorite?: boolean;
  // file-change tracking (projects with a linked folder)
  changes?: number;
  revertedChanges?: number;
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
};
export type Store = {
  projects: Project[];
  settings?: Settings;
  /** Post-signup onboarding has run. Root-level on purpose: set_settings
   * rewrites the whole settings object and would drop it. */
  onboarded?: boolean;
};

export const getStore = () => invoke<Store>('get_store');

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
};
export const scanProject = (id: string) => invoke<Store>('scan_project', { id });
export const getChanges = (promptId: string) => invoke<FileChange[]>('get_changes', { promptId });
export const revertPrompt = (id: string) =>
  invoke<{ reverted: string[]; skipped: string[] }>('revert_prompt', { id });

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
