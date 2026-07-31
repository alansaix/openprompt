/**
 * OpenPrompt's GitHub OAuth app — the identity behind Settings → Connect with
 * GitHub. Paste the Client ID from https://github.com/settings/developers here
 * once and every build has working browser sign-in, with no per-machine setup.
 *
 * A client ID is a public identifier, not a secret: it ships inside the app the
 * same way the GitHub CLI ships its own. There is no client secret anywhere —
 * the device flow doesn't use one, which is why a desktop app can use it.
 *
 * Each user still signs in with their own account; this only says *which app*
 * is asking. `VITE_GITHUB_CLIENT_ID` overrides it for forks and staging apps.
 */
export const GITHUB_CLIENT_ID = 'Ov23liNufQ6GyutFmUW3';
