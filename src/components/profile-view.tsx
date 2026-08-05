import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsPageClass,
} from '@/components/workspace/shared';
import { type AuthSession } from '@/lib/auth';

/** The signed-in Google account, and the only place to sign out. */
export function ProfileView({ session }: { session: AuthSession }) {
  const initials = (() => {
    const label = session.name || session.email || '?';
    const parts = label.trim().split(/\s+/).filter(Boolean);
    if (parts.length >= 2) return (parts[0]![0]! + parts[1]![0]!).toUpperCase();
    return label.slice(0, 2).toUpperCase();
  })();

  const rows: { label: string; value: string }[] = [
    { label: 'Full name', value: session.name || '—' },
    { label: 'Given name', value: session.givenName || '—' },
    { label: 'Family name', value: session.familyName || '—' },
    { label: 'Email', value: session.email || '—' },
    {
      label: 'Email verified',
      value: session.emailVerified === true ? 'Yes' : session.emailVerified === false ? 'No' : '—',
    },
    { label: 'Google account ID', value: session.sub || '—' },
    { label: 'Locale', value: session.locale || '—' },
    { label: 'Hosted domain', value: session.hd || '—' },
    {
      label: 'Session expires',
      value: session.expiresAt ? new Date(session.expiresAt * 1000).toLocaleString() : '—',
    },
  ];

  return (
    <div className={settingsPageClass}>
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Profile</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Account details from your Google sign-in.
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
            {session.hd ? (
              <p className="truncate text-xs text-muted-foreground">Workspace · {session.hd}</p>
            ) : null}
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Google account</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Fields returned by Google OpenID / userinfo.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <div className="grid gap-4 sm:grid-cols-2 sm:gap-x-10 sm:gap-y-4 lg:grid-cols-3">
            {rows.map(row => (
              <div key={row.label} className="min-w-0 space-y-1">
                <span className="text-xs text-muted-foreground sm:text-sm">{row.label}</span>
                <p className="break-all text-sm font-normal leading-relaxed">{row.value}</p>
              </div>
            ))}
          </div>
        </CardContent>
      </Card>
    </div>
  );
}

/** Index model: status and one-click download. Lives under
 * ~/.openprompt/models; embedding runs on-device. */
