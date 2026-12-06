// The Pit site's hero demo: this app's own UI, with every Tauri command answered
// from the data.json beside it (demo/main.ts). It lives in the pit repo at
// public/desktop-demo; rebuild it there after a UI change:
//
//   npm run demo
//
// data.json is the site's, not built here: the script keeps it across the build.
import path from 'path';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  // src/lib/demo.ts: no ways into Settings or Project settings.
  mode: 'demo',
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
  base: '/desktop-demo/',
  build: {
    rollupOptions: { input: path.resolve(__dirname, 'demo.html') },
  },
});
