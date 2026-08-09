import { invoke } from '@tauri-apps/api/core';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsPageClass,
} from '@/components/workspace/shared';
import { type AuthSession } from '@/lib/auth';

/**
 * The signed-in OpenPrompt account, and the only place to sign out.
 *
 * Fewer fields than this used to show: the app now signs in through Cognito
 * rather than reading Google's userinfo directly, so it sees the three
 * attributes Cognito maps (name, email, picture) instead of Google's full
 * profile. The identifier below is the Cognito `sub` — the same one the website
 * dashboard files this account's Enhance and commit usage under.
 */
export function ProfileView({ session }: { session: AuthSession }) {
  const initials = (() => {
    const label = session.name || session.email || '?';
    const parts = label.trim().split(/\s+/).filter(Boolean);
    if (parts.length >= 2) return (parts[0]![0]! + parts[1]![0]!).toUpperCase();
    return label.slice(0, 2).toUpperCase();
  })();

  const rows: { label: string; value: string }[] = [
    { label: 'Full name', value: session.name || '—' },
    { label: 'Email', value: session.email || '—' },
    { label: 'Account ID', value: session.sub || '—' },
  ];

  return (
    <div className={settingsPageClass}>
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Profile</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            The OpenPrompt account this app is signed in to.
          </CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col items-start gap-3 pt-(--card-spacing) sm:flex-row sm:items-center sm:gap-4">
          <div className="flex size-11 shrink-0 items-center justify-center overflow-hidden rounded-full bg-muted text-sm font-normal sm:size-12">
            {session.picture ? (
              <img
                src={session.picture}
                alt={session.name || session.email || 'Profile'}
                className="size-full object-cover"
                referrerPolicy="no-referrer"
              />
            ) : (
              initials
            )}
          </div>
          <div className="min-w-0 flex-1 space-y-0.5">
            <p className="truncate text-sm font-normal leading-relaxed">{session.name || '—'}</p>
            <p className="truncate text-xs text-muted-foreground sm:text-sm">
              {session.email || '—'}
            </p>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Account</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Signed in with Google through OpenPrompt. Enhance and commit messages that run on the
            hosted API are billed to this account and listed on your dashboard.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-6 pt-(--card-spacing)">
          <div className="grid gap-4 sm:grid-cols-2 sm:gap-x-10 sm:gap-y-4 lg:grid-cols-3">
            {rows.map(row => (
              <div key={row.label} className="min-w-0 space-y-1">
                <span className="text-xs text-muted-foreground sm:text-sm">{row.label}</span>
                <p className="break-all text-sm font-normal leading-relaxed">{row.value}</p>
              </div>
            ))}
          </div>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void invoke('open_url', { url: 'https://openprompt.tech/dashboard' })}
          >
            Open dashboard
          </Button>
        </CardContent>
      </Card>
    </div>
  );
}
