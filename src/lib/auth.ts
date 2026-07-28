import {
  refreshToken,
  signIn,
  signOut,
  type TokenResponse,
} from '@choochmeque/tauri-plugin-google-auth-api';

const STORAGE_KEY = 'aipub-google-auth';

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
    successHtmlResponse: `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Signed in · Openprompt</title>
  <style>
    :root {
      color-scheme: light dark;
      --bg: #fafafa;
      --fg: #171717;
      --muted: #737373;
      --card: #ffffff;
      --ring: #e5e5e5;
      --ok: #16a34a;
      --ok-bg: #f0fdf4;
    }
    @media (prefers-color-scheme: dark) {
      :root {
        --bg: #0a0a0a;
        --fg: #fafafa;
        --muted: #a3a3a3;
        --card: #171717;
        --ring: #262626;
        --ok: #4ade80;
        --ok-bg: #052e16;
      }
    }
    * { box-sizing: border-box; }
    html, body { height: 100%; margin: 0; }
    body {
      font-family: ui-sans-serif, system-ui, -apple-system, Segoe UI, Roboto, Helvetica, Arial, sans-serif;
      background:
        radial-gradient(ellipse at 50% 0%, rgba(35, 115, 252, 0.14), transparent 55%),
        radial-gradient(ellipse at 80% 100%, rgba(169, 36, 255, 0.08), transparent 45%),
        var(--bg);
      color: var(--fg);
      display: grid;
      place-items: center;
      padding: 24px;
    }
    .card {
      width: min(100%, 380px);
      background: color-mix(in srgb, var(--card) 88%, transparent);
      border: 1px solid var(--ring);
      border-radius: 16px;
      padding: 36px 28px 32px;
      text-align: center;
      box-shadow: 0 1px 2px rgba(0,0,0,0.04), 0 12px 40px rgba(0,0,0,0.06);
      backdrop-filter: blur(12px);
      animation: in 420ms ease-out both;
    }
    @keyframes in {
      from { opacity: 0; transform: translateY(8px) scale(0.98); }
      to { opacity: 1; transform: none; }
    }
    .badge {
      width: 56px; height: 56px; margin: 0 auto 20px;
      border-radius: 999px; display: grid; place-items: center;
      background: var(--ok-bg); color: var(--ok);
    }
    h1 { margin: 0 0 8px; font-size: 1.35rem; font-weight: 600; letter-spacing: -0.02em; }
    p { margin: 0; font-size: 0.925rem; line-height: 1.55; color: var(--muted); }
    .brand {
      margin-top: 28px; padding-top: 20px;
      border-top: 1px solid var(--ring);
      font-size: 0.75rem; color: var(--muted); letter-spacing: 0.02em;
    }
  </style>
</head>
<body>
  <main class="card">
    <div class="badge" aria-hidden="true">
      <svg width="28" height="28" viewBox="0 0 24 24" fill="none">
        <path d="M20 6L9 17l-5-5" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>
      </svg>
    </div>
    <h1>You're signed in</h1>
    <p>Authentication complete. You can close this tab and return to Openprompt.</p>
    <div class="brand">Openprompt</div>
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
