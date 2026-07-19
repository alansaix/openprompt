import { invoke } from '@tauri-apps/api/core';

export type Prompt = {
  id: string;
  text: string;
  source: string;
  at: number;
  favorite?: boolean;
};
export type Project = {
  id: string;
  name: string;
  createdAt: number;
  prompts: Prompt[];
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
