import { invoke } from '@tauri-apps/api/core';

/**
 * The OpenPrompt account, as the UI sees it.
 *
 * A thin wrapper over `src-tauri/src/auth.rs` — the OAuth flow, the tokens and
 * the refresh all live in Rust now. That move is what lets the hosted API be
 * authenticated at all: `hosted.rs` has to attach a bearer to every Enhance and
 * commit call, and it could never read the webview's `localStorage`, where the
 * old Google session was kept.
 *
 * Sign-in itself is unchanged from the user's side — still one Google button —
 * but it now goes through Cognito's hosted UI, so the identity is the same one
 * the website and its dashboard use.
 */

export type AuthSession = {
  /** Cognito `sub`. The same value the dashboard files usage under. */
  sub?: string;
  email?: string;
  name?: string;
  picture?: string;
};

type AuthStatus = AuthSession & { signedIn: boolean };

const clean = (status: AuthStatus | null): AuthSession | null => {
  if (!status?.signedIn) return null;
  return {
    sub: status.sub || undefined,
    email: status.email || undefined,
    name: status.name || undefined,
    picture: status.picture || undefined,
  };
};

/** The session on disk, refreshing nothing — Rust refreshes lazily on use. */
export async function restoreSession(): Promise<AuthSession | null> {
  try {
    return clean(await invoke<AuthStatus>('auth_status'));
  } catch {
    return null;
  }
}

/** Opens the browser and resolves when the user comes back. Rejects on cancel. */
export async function signIn(): Promise<AuthSession> {
  const status = await invoke<AuthStatus>('auth_sign_in');
  const session = clean(status);
  if (!session) throw new Error('Sign-in did not complete.');
  return session;
}

export async function signOut(): Promise<void> {
  try {
    await invoke('auth_sign_out');
  } catch {
    // the local session is cleared either way
  }
}

/** Unblocks a pending {@link signIn} so its loopback port is released. */
export async function cancelSignIn(): Promise<void> {
  try {
    await invoke('auth_cancel_sign_in');
  } catch {
    // listener may already be closed
  }
}

export function isSignInCancelled(error: unknown): boolean {
  return String(error).toLowerCase().includes('cancelled');
}
