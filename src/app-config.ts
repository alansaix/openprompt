/**
 * Every build-time identifier the app ships with, in one place.
 *
 * ## Read this before adding anything here
 *
 * Vite **inlines** `import.meta.env.VITE_*` into the JavaScript bundle at build
 * time. A `.env` file is a convenience for the person running the build — it is
 * not a hiding place. Whatever lands here is readable by anyone who unzips the
 * distributed app:
 *
 *     unzip -p OpenPrompt.app/Contents/Resources/... | grep -o 'GOCSPX[^"]*'
 *
 * So a `.env` value and a value typed straight into this file are exactly as
 * public as each other. Only ever put credentials here that are *designed* to
 * be public:
 *
 * - OAuth **client IDs** — public identifiers. `gh` ships its own the same way.
 *
 * Never put here: an OAuth client *secret* of any kind, an API key that
 * bills you, a database URL, a signing key. Those belong behind the hosted API
 * (`src-tauri/src/hosted.rs`), where the user's machine never sees them.
 *
 * Signing in to OpenPrompt needs nothing here at all: `src-tauri/src/auth.rs`
 * asks the website for the Cognito domain and app client it should use, and PKCE
 * means there is no client secret to ship. The Google credentials this file used
 * to carry now live only in the Amplify backend.
 *
 * Each value can be overridden at build time by the matching `VITE_…` variable
 * in `.env`, so forks and staging builds need no source edit.
 */

/**
 * Optional-chained on purpose: `vite.config.ts` imports this module from Node
 * to validate the release build, and there `import.meta.env` is undefined.
 * Reading it defensively means Node sees the baked-in defaults instead of
 * throwing, which is exactly what that check wants to inspect.
 */
const env = (key: keyof ImportMetaEnv): string | undefined =>
  (import.meta.env?.[key] as string | undefined)?.trim() || undefined;

/**
 * OpenPrompt's GitHub OAuth app — the identity behind Settings → Connect with
 * GitHub. From https://github.com/settings/developers.
 *
 * Safe to ship: a client ID is a public identifier, and the device flow this
 * app uses has no client secret at all. Each user still signs in with their own
 * account; this only says *which app* is asking.
 *
 * Override: `VITE_GITHUB_CLIENT_ID`.
 */
export const GITHUB_CLIENT_ID = env('VITE_GITHUB_CLIENT_ID') ?? '';
