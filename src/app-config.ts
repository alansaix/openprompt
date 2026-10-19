/** Build-time public identifiers. Override via VITE_* in `.env`. Not for secrets. */

/** Safe when `import.meta.env` is undefined (vite.config.ts imports this from Node). */
const env = (key: keyof ImportMetaEnv): string | undefined =>
  (import.meta.env?.[key] as string | undefined)?.trim() || undefined;

/**
 * GitHub OAuth app client ID (device flow). Public — it is compiled into the
 * app. `.env`'s `VITE_GITHUB_CLIENT_ID` overrides this for a fork or staging app.
 */
const DEFAULT_GITHUB_CLIENT_ID = 'Ov23liNufQ6GyutFmUW3';

export const GITHUB_CLIENT_ID = env('VITE_GITHUB_CLIENT_ID') ?? DEFAULT_GITHUB_CLIENT_ID;
