// The app in a browser, with no Rust behind it: the real UI, with every Tauri
// command answered from a data.json beside the page (demo/main.ts).
//
//   npm run demo:dev   work on the UI in a browser, with hot reload
//   npm run demo       build it into dist-demo/, to host as a static page
//
// It is what the OpenPrompt website shows on its landing page, and the fastest
// way to try a UI change: nothing to compile, no permissions to grant.
//
// DEMO_BASE is the path the build is served from (default /desktop-demo/).
// demo/data.json is the sample data; a host may put its own beside the build.
// The tools' logos are asked for at the site's root (/sources/*.svg), as the
// app does: host public/sources there, or build with DEMO_BASE=/.
import fs from 'fs';
import path from 'path';
import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

/** Serve demo/data.json beside the page, and put it in the build. */
function demoData(): Plugin {
  const file = path.resolve(__dirname, 'demo/data.json');
  return {
    name: 'openprompt-demo-data',
    configureServer(server) {
      const base = server.config.base;
      const publicDir = server.config.publicDir;
      server.middlewares.use((req, res, next) => {
        const url = req.url?.split('?')[0] ?? '';
        if (url.endsWith('/data.json')) {
          res.setHeader('Content-Type', 'application/json');
          res.end(fs.readFileSync(file));
          return;
        }
        // A public file asked for at the root (the logos): it is under the base here.
        const inPublic = path.join(publicDir, decodeURIComponent(url));
        if (
          !url.startsWith(base) &&
          inPublic.startsWith(publicDir + path.sep) &&
          fs.existsSync(inPublic) &&
          fs.statSync(inPublic).isFile()
        ) {
          req.url = base + req.url!.slice(1);
        }
        next();
      });
    },
    generateBundle() {
      this.emitFile({ type: 'asset', fileName: 'data.json', source: fs.readFileSync(file) });
    },
  };
}

export default defineConfig({
  // src/lib/demo.ts: no ways into Settings or Project settings.
  mode: 'demo',
  plugins: [react(), tailwindcss(), demoData()],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
  base: process.env.DEMO_BASE ?? '/desktop-demo/',
  build: {
    outDir: 'dist-demo',
    emptyOutDir: true,
    rollupOptions: { input: path.resolve(__dirname, 'demo.html') },
  },
});
