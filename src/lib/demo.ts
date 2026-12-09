/**
 * The hosted demo (vite.demo.config.ts builds in `demo` mode; demo/main.ts mocks
 * the Tauri IPC): it shows what the app does, so the ways into Settings and
 * Project settings are left out.
 */
export const DEMO = import.meta.env.MODE === 'demo';
