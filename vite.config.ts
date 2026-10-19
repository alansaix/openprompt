import path from 'path';
import { defineConfig, loadEnv } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// Node has no `import.meta.env`; GITHUB_CLIENT_ID is the baked-in default, .env is loadEnv below.
import { GITHUB_CLIENT_ID } from './src/app-config';

const host = process.env.TAURI_DEV_HOST;

/** Fail the build if GitHub OAuth is still a placeholder — the Connect button would silently fail. */
function requireGithubClientId(mode: string) {
  const fromEnv = loadEnv(mode, process.cwd(), '').VITE_GITHUB_CLIENT_ID?.trim();
  const id = fromEnv || GITHUB_CLIENT_ID.trim();
  if ((!id || id.endsWith('...')) && !process.env.ALLOW_NO_GITHUB_OAUTH) {
    throw new Error(
      `No GitHub OAuth client ID (${id ? 'still the placeholder' : 'empty'}) - Settings → ` +
        'Connect with GitHub would not work in this build.\n' +
        'Set GITHUB_CLIENT_ID in src/app-config.ts, or VITE_GITHUB_CLIENT_ID in .env, ' +
        'or pass ALLOW_NO_GITHUB_OAUTH=1 to ship token-only GitHub auth on purpose.'
    );
  }
}

// https://vite.dev/config/
export default defineConfig(async ({ command, mode }) => {
  if (command === 'build') requireGithubClientId(mode);
  return {
    plugins: [react(), tailwindcss()],
    resolve: {
      alias: {
        '@': path.resolve(__dirname, './src'),
      },
    },

    // Vite options for `tauri dev` / `tauri build`
    // 1. prevent Vite from obscuring rust errors
    clearScreen: false,
    // 2. tauri expects a fixed port, fail if that port is not available
    server: {
      port: 1420,
      strictPort: true,
      host: host || false,
      hmr: host
        ? {
            protocol: 'ws',
            host,
            port: 1421,
          }
        : undefined,
      watch: {
        // 3. tell Vite to ignore watching `src-tauri`
        ignored: ['**/src-tauri/**'],
      },
    },
  };
});
