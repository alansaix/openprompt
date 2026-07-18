import { invoke } from '@tauri-apps/api/core';

export type Prompt = { id: string; text: string; source: string; at: number };
export type Project = {
  id: string;
  name: string;
  createdAt: number;
  prompts: Prompt[];
};
export type Settings = { autostart: boolean; background: boolean };
export type Store = {
  projects: Project[];
  activeProjectId?: string | null;
  settings?: Settings;
};

export const getStore = () => invoke<Store>('get_store');
