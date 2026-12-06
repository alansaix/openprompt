import { useCallback, useEffect, useState } from 'react';
import { ExternalLinkIcon, PlusIcon, UsersIcon } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { SettingsSection, settingsBodyTextClass } from '@/components/workspace/shared';
import { myTeams, openUrl, pithubStatus, type PithubStatus, type Team, type Teams } from '@/store';

/**
 * Settings → Team: the signed-in user's teams and what they can do on each,
 * read only. Teams, plans and billing are made and managed on OpenPrompt web
 * (`/protected/team`, `/protected/billing`); the button opens it in the browser.
 */
export function TeamCard() {
  const [status, setStatus] = useState<PithubStatus | null>(null);
  const [state, setState] = useState<Teams | null>(null);
  const [error, setError] = useState('');

  const read = useCallback(
    () =>
      myTeams()
        .then(teams => {
          setState(teams);
          setError('');
        })
        .catch(e => setError(String(e))),
    []
  );

  useEffect(() => {
    pithubStatus()
      .then(s => {
        setStatus(s);
        if (s.connected) void read();
      })
      .catch(() => setStatus(null));
  }, [read]);

  // Back from the web: read the teams again.
  useEffect(() => {
    if (!status?.connected) return;
    const again = () => void read();
    window.addEventListener('focus', again);
    return () => window.removeEventListener('focus', again);
  }, [status?.connected, read]);

  const web = status ? `${status.url.replace(/\/$/, '')}/protected/team` : '';
  const manage = (
    <Button size="sm" variant="outline" disabled={!web} onClick={() => void openUrl(web)}>
      Manage on the web
      <ExternalLinkIcon />
    </Button>
  );

  if (!status?.connected || !state) {
    return (
      <SettingsSection title="Teams" description="Free on your own." action={manage}>
        <p className={settingsBodyTextClass}>
          {status && !status.connected
            ? 'Connect OpenPrompt in Connections first.'
            : error || 'Reading your teams…'}
        </p>
      </SettingsSection>
    );
  }

  return (
    <>
      <SettingsSection
        title="Teams"
        description={`Signed in as ${status.email ?? 'you'}. Teams are made and managed on OpenPrompt web.`}
        action={manage}
        flush
      >
        {state.teams.length === 0 ? (
          <p className={`${settingsBodyTextClass} px-4 py-3`}>
            You are not on a team yet. Make one on the web, for one of your projects.
          </p>
        ) : (
          state.teams.map(team => <TeamRow key={team.id} team={team} web={web} />)
        )}
        {state.teams.length > 0 && (
          <p className={`${settingsBodyTextClass} px-4 py-3`}>
            Members with GitHub connected are added to the project&apos;s GitHub repositories by its
            owner&apos;s app, and taken off when they leave.
          </p>
        )}
        {state.githubProblems?.map(problem => (
          <p key={problem} className="px-4 pb-2 text-xs text-destructive">
            {problem}
          </p>
        ))}
      </SettingsSection>

      {state.invites.length > 0 && (
        <SettingsSection title="Invitations" flush>
          {state.invites.map(invite => (
            <div key={invite.id} className="flex flex-wrap items-center gap-2 px-4 py-2.5 text-sm">
              <UsersIcon className="size-4 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1 truncate">
                {invite.name}{' '}
                <span className="text-muted-foreground">· from {invite.ownerEmail}</span>
              </span>
              <Button size="sm" variant="ghost" onClick={() => void openUrl(web)}>
                Answer on the web
                <ExternalLinkIcon />
              </Button>
            </div>
          ))}
        </SettingsSection>
      )}
    </>
  );
}

/**
 * One team the user is on: its people as they are, read only, and its empty
 * seats. The owner adds and removes people on the web; an empty seat opens it.
 */
function TeamRow({ team, web }: { team: Team; web: string }) {
  const used = team.members.length + team.invited.length;
  const empty = Math.max(0, team.limits.members - used);
  return (
    <div className="space-y-2 px-4 py-3">
      <div className="flex items-center gap-2">
        <p className="min-w-0 flex-1 truncate text-sm font-medium">{team.name}</p>
        <Badge variant={team.owner ? 'secondary' : 'outline'}>
          {team.owner ? 'owner' : 'member'}
        </Badge>
      </div>
      <p className="text-xs text-muted-foreground">
        {/* a team is named after its project unless renamed: then the project once */}
        {team.project && team.project.name !== team.name ? `${team.project.name} · ` : ''}
        {used} of {team.limits.members} members
        {team.billingOn && !team.paid
          ? team.owner
            ? ' · not paid yet'
            : ' · waiting for its owner to pay'
          : ''}
      </p>
      <ul className="space-y-0.5">
        {team.members.map(m => (
          <Person
            key={m.id}
            name={m.email || m.id}
            github={m.github}
            tag={m.owner ? 'owner' : undefined}
          />
        ))}
        {team.invited.map(e => (
          <Person key={e} name={e} tag="invited" faded />
        ))}
        {Array.from({ length: empty }, (_, i) => (
          <li key={`empty-${i}`}>
            {team.owner ? (
              <button
                type="button"
                disabled={!web}
                onClick={() => void openUrl(web)}
                className="flex w-full items-center gap-2 rounded-md py-1 text-left text-sm text-muted-foreground hover:text-foreground"
              >
                <EmptySeat />
                Add a member
                <ExternalLinkIcon className="size-3" />
              </button>
            ) : (
              <span className="flex items-center gap-2 py-1 text-sm text-muted-foreground">
                <EmptySeat />
                Empty seat
              </span>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Someone on a team: an initial, their email, and owner or invited. */
function Person({
  name,
  github,
  tag,
  faded,
}: {
  name: string;
  github?: string;
  tag?: string;
  faded?: boolean;
}) {
  return (
    <li className={`flex items-center gap-2 py-1 text-sm ${faded ? 'text-muted-foreground' : ''}`}>
      <span
        aria-hidden
        className={`flex size-6 shrink-0 items-center justify-center rounded-full text-[11px] font-medium uppercase ${
          faded ? 'border border-dashed' : 'bg-secondary'
        }`}
      >
        {name.slice(0, 1)}
      </span>
      <span className="min-w-0 flex-1 truncate">{name}</span>
      {github && <span className="truncate text-xs text-muted-foreground">@{github}</span>}
      {tag && <Badge variant="outline">{tag}</Badge>}
    </li>
  );
}

/** A seat the plan has with no one in it. */
function EmptySeat() {
  return (
    <span
      aria-hidden
      className="flex size-6 shrink-0 items-center justify-center rounded-full border border-dashed"
    >
      <PlusIcon className="size-3" />
    </span>
  );
}
