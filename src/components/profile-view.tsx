import { invoke } from '@tauri-apps/api/core';
import { Button } from '@/components/ui/button';
import { SettingsSection, settingsPageClass } from '@/components/workspace/shared';
import { type AuthSession } from '@/lib/auth';

/** The signed-in OpenPrompt account, and the only place to sign out. */
export function ProfileView({ session }: { session: AuthSession }) {
  const initials = (() => {
    const label = session.name || session.email || '?';
    const parts = label.trim().split(/\s+/).filter(Boolean);
    if (parts.length >= 2) return (parts[0]![0]! + parts[1]![0]!).toUpperCase();
    return label.slice(0, 2).toUpperCase();
  })();

  const rows: { label: string; value: string }[] = [
    { label: 'Full name', value: session.name || '-' },
    { label: 'Email', value: session.email || '-' },
    { label: 'Account ID', value: session.sub || '-' },
  ];

  return (
    <div className={settingsPageClass}>
      <SettingsSection
        title="Profile"
        description="The OpenPrompt account this app is signed in to."
      >
        <div className="flex flex-col items-start gap-3 sm:flex-row sm:items-center sm:gap-4">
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
            <p className="truncate text-sm font-normal leading-relaxed">{session.name || '-'}</p>
            <p className="truncate text-xs text-muted-foreground sm:text-sm">
              {session.email || '-'}
            </p>
          </div>
        </div>
      </SettingsSection>

      <SettingsSection
        title="Account"
        description="Hosted Enhance and commits are billed to this account."
      >
        <div className="space-y-6">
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
        </div>
      </SettingsSection>
    </div>
  );
}
