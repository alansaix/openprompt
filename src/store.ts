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
  // folder whose file changes are tracked per prompt; empty/missing = off
  path?: string;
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
  activeProjectId?: string | null;
  settings?: Settings;
};

export const getStore = () => invoke<Store>('get_store');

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
export const setProjectPath = (id: string, path: string) =>
  invoke<Store>('set_project_path', { id, path });
export const scanProject = (id: string) => invoke<Store>('scan_project', { id });
export const getChanges = (promptId: string) => invoke<FileChange[]>('get_changes', { promptId });
export const revertPrompt = (id: string) =>
  invoke<{ reverted: string[]; skipped: string[] }>('revert_prompt', { id });
