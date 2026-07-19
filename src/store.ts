import { invoke } from '@tauri-apps/api/core';

export type Prompt = { id: string; text: string; source: string; at: number };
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
  // capture-engine toggles (ax = macOS accessibility, mcp = MCP server);
  // a missing key means "on"
  engines?: Record<string, boolean>;
};
export type Store = {
  projects: Project[];
  activeProjectId?: string | null;
  settings?: Settings;
};

export const getStore = () => invoke<Store>('get_store');
