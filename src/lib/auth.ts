import {
  refreshToken,
  signIn,
  signOut,
  type TokenResponse,
} from '@choochmeque/tauri-plugin-google-auth-api';
// inlined into the OAuth success page: it's served standalone to the external
// browser, so it can't reference the app's own assets by URL
import logoSvg from '../assets/logo.svg?raw';

const STORAGE_KEY = 'aipub-google-auth';
/** Fixed redirect so Cancel can unblock the desktop OAuth listener. */
const REDIRECT_PORT = 17890;
const REDIRECT_URI = `http://localhost:${REDIRECT_PORT}`;

export type GoogleProfile = {
  sub?: string;
  email?: string;
  emailVerified?: boolean;
  name?: string;
  givenName?: string;
  familyName?: string;
  picture?: string;
  locale?: string;
  hd?: string;
};

export type AuthSession = GoogleProfile & {
  accessToken: string;
  refreshToken?: string;
  idToken?: string;
  expiresAt?: number;
};

function clientId() {
  return import.meta.env.VITE_GOOGLE_CLIENT_ID as string | undefined;
}

function clientSecret() {
  return import.meta.env.VITE_GOOGLE_CLIENT_SECRET as string | undefined;
}

export function authConfigured() {
  return Boolean(clientId() && clientSecret());
}

function decodeJwtPayload(idToken?: string): Record<string, unknown> | null {
  if (!idToken) return null;
  try {
    return JSON.parse(atob(idToken.split('.')[1] ?? '')) as Record<string, unknown>;
  } catch {
    return null;
  }
}

function profileFromClaims(claims: Record<string, unknown> | null): GoogleProfile {
  if (!claims) return {};
  return {
    sub: typeof claims.sub === 'string' ? claims.sub : undefined,
    email: typeof claims.email === 'string' ? claims.email : undefined,
    emailVerified:
      typeof claims.email_verified === 'boolean'
        ? claims.email_verified
        : claims.email_verified === 'true'
          ? true
          : claims.email_verified === 'false'
            ? false
            : undefined,
    name: typeof claims.name === 'string' ? claims.name : undefined,
    givenName: typeof claims.given_name === 'string' ? claims.given_name : undefined,
    familyName: typeof claims.family_name === 'string' ? claims.family_name : undefined,
    picture: typeof claims.picture === 'string' ? claims.picture : undefined,
    locale: typeof claims.locale === 'string' ? claims.locale : undefined,
    hd: typeof claims.hd === 'string' ? claims.hd : undefined,
  };
}

async function fetchGoogleProfile(accessToken: string): Promise<GoogleProfile> {
  try {
    const res = await fetch('https://www.googleapis.com/oauth2/v3/userinfo', {
      headers: { Authorization: `Bearer ${accessToken}` },
    });
    if (!res.ok) return {};
    const data = (await res.json()) as Record<string, unknown>;
    return profileFromClaims(data);
  } catch {
    return {};
  }
}

async function toSession(tokens: TokenResponse): Promise<AuthSession> {
  const fromId = profileFromClaims(decodeJwtPayload(tokens.idToken));
  const fromApi = await fetchGoogleProfile(tokens.accessToken);
  return {
    accessToken: tokens.accessToken,
    refreshToken: tokens.refreshToken,
    idToken: tokens.idToken,
    expiresAt: tokens.expiresAt,
    ...fromId,
    ...fromApi,
  };
}

export function loadSession(): AuthSession | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return null;
    const session = JSON.parse(raw) as AuthSession;
    return session.accessToken ? session : null;
  } catch {
    return null;
  }
}

export function saveSession(session: AuthSession) {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(session));
}

export function clearSession() {
  localStorage.removeItem(STORAGE_KEY);
}

/** Unblocks a pending desktop Google sign-in (local redirect server). */
export async function cancelGoogleSignIn() {
  try {
    await fetch(`${REDIRECT_URI}/?error=access_denied`, {
      mode: 'no-cors',
      cache: 'no-store',
    });
  } catch {
    // listener may already be closed
  }
}

export function isGoogleSignInCancelled(error: unknown): boolean {
  const msg = String(error).toLowerCase();
  return (
    msg.includes('authorization code not found') ||
    msg.includes('access_denied') ||
    msg.includes('user cancelled') ||
    msg.includes('canceled') ||
    msg.includes('cancelled')
  );
}

export async function googleSignIn(): Promise<AuthSession> {
  const id = clientId();
  const secret = clientSecret();
  if (!id || !secret) {
    throw new Error('Missing VITE_GOOGLE_CLIENT_ID / VITE_GOOGLE_CLIENT_SECRET in .env');
  }
  const tokens = await signIn({
    clientId: id,
    clientSecret: secret,
    scopes: ['openid', 'email', 'profile'],
    redirectUri: REDIRECT_URI,
    successHtmlResponse: `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <meta name="color-scheme" content="dark" />
  <title>Signed in · OpenPrompt</title>
  <style>
    :root {
      color-scheme: dark;
      --bg: oklch(0.145 0.005 250);
      --fg: oklch(0.985 0.002 250);
      --muted: oklch(0.7 0.01 250);
      --ring: oklch(1 0 0 / 0.12);
    }
    * { box-sizing: border-box; }
    html, body { height: 100%; margin: 0; }
    body {
      font-family: ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto, Helvetica, Arial, sans-serif;
      background: var(--bg);
      color: var(--fg);
      display: grid;
      place-items: center;
      padding: 24px;
      position: relative;
      overflow: auto;
    }
    /* Same soft light washes as the app onboarding dark background */
    .glow {
      pointer-events: none;
      position: absolute;
      inset: 0;
      background:
        radial-gradient(ellipse at 50% 0%, oklch(0.45 0.04 250 / 0.35), transparent 55%),
        radial-gradient(ellipse at 20% 100%, oklch(0.35 0.03 80 / 0.25), transparent 45%),
        radial-gradient(ellipse at 50% 40%, oklch(1 0 0 / 0.06), transparent 50%);
    }
    .grid {
      pointer-events: none;
      position: absolute;
      inset: 0;
      opacity: 0.2;
      background-image:
        linear-gradient(to right, oklch(1 0 0 / 0.08) 1px, transparent 1px),
        linear-gradient(to bottom, oklch(1 0 0 / 0.08) 1px, transparent 1px);
      background-size: 48px 48px;
      mask-image: radial-gradient(ellipse at center, black 20%, transparent 70%);
      -webkit-mask-image: radial-gradient(ellipse at center, black 20%, transparent 70%);
    }
    .wrap {
      position: relative;
      width: min(100%, 360px);
      text-align: center;
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 32px;
      animation: in 500ms ease-out both;
    }
    @keyframes in {
      from { opacity: 0; transform: scale(0.95); }
      to { opacity: 1; transform: none; }
    }
    .brand {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 16px;
    }
    .logo {
      width: 48px; height: 48px;
      border-radius: 999px; overflow: hidden;
      border: 1px solid var(--ring);
      box-shadow: 0 0 24px oklch(1 0 0 / 0.08);
    }
    .logo svg { display: block; width: 100%; height: 100%; }
    h1 {
      margin: 0 0 6px;
      font-size: 1.5rem;
      font-weight: 600;
      letter-spacing: -0.025em;
      line-height: 1.2;
    }
    p {
      margin: 0;
      font-size: 0.875rem;
      line-height: 1.6;
      color: var(--muted);
    }
  </style>
</head>
<body>
  <div class="glow" aria-hidden="true"></div>
  <div class="grid" aria-hidden="true"></div>
  <main class="wrap">
    <div class="brand">
      <div class="logo" aria-hidden="true">${logoSvg.replace(/<\?xml[\s\S]*?\?>/, '')}</div>
      <div>
        <h1>You're signed in</h1>
        <p>You can close this tab — OpenPrompt will continue your setup.</p>
      </div>
    </div>
  </main>
</body>
</html>`,
  });
  const session = await toSession(tokens);
  saveSession(session);
  return session;
}

export async function googleSignOut(session?: AuthSession | null) {
  try {
    await signOut(session?.accessToken ? { accessToken: session.accessToken } : undefined);
  } catch {
    // local clear still wins
  }
  clearSession();
}

/** Returns a valid session, refreshing if needed. Null if logged out / refresh failed. */
export async function restoreSession(): Promise<AuthSession | null> {
  const session = loadSession();
  if (!session) return null;

  const skew = 60;
  const expired =
    typeof session.expiresAt === 'number' && session.expiresAt * 1000 < Date.now() + skew * 1000;

  if (!expired) {
    // backfill richer Google profile for older sessions
    if (!session.sub || !session.givenName) {
      const profile = await fetchGoogleProfile(session.accessToken);
      if (profile.sub || profile.email) {
        const next = { ...session, ...profile };
        saveSession(next);
        return next;
      }
    }
    return session;
  }

  const id = clientId();
  const secret = clientSecret();
  if (!session.refreshToken || !id || !secret) {
    clearSession();
    return null;
  }

  try {
    const tokens = await refreshToken({
      refreshToken: session.refreshToken,
      clientId: id,
      clientSecret: secret,
    });
    const next = {
      ...session,
      ...(await toSession({
        ...tokens,
        refreshToken: tokens.refreshToken ?? session.refreshToken,
      })),
    };
    saveSession(next);
    return next;
  } catch {
    clearSession();
    return null;
  }
}
