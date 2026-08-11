/** Build-time public identifiers. Override via VITE_* in `.env`. Not for secrets. */

/** Safe when `import.meta.env` is undefined (vite.config.ts imports this from Node). */
const env = (key: keyof ImportMetaEnv): string | undefined =>
  (import.meta.env?.[key] as string | undefined)?.trim() || undefined;

/** GitHub OAuth app client ID (device flow). Override: `VITE_GITHUB_CLIENT_ID`. */
export const GITHUB_CLIENT_ID = env('VITE_GITHUB_CLIENT_ID') ?? '';
