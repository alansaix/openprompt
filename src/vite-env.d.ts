/// <reference types="vite/client" />

/**
 * Build-time overrides. All of them are read in one place — `src/app-config.ts`
 * — which also documents what is and isn't safe to ship. Don't read
 * `import.meta.env` directly elsewhere.
 */
interface ImportMetaEnv {
  readonly VITE_GITHUB_CLIENT_ID: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}
