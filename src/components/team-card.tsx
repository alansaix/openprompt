import { useCallback, useEffect, useState } from 'react';
import { toast } from 'sonner';
import { CreditCardIcon, UsersIcon } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { cn } from '@/lib/utils';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { SettingsSection, settingsBodyTextClass } from '@/components/workspace/shared';
import {
  getStore,
  openUrl,
  pithubStatus,
  teamAction,
  type Project,
  type Team,
  type TeamAction,
  type TeamBilling,
  type TeamArgs,
  type Teams,
} from '@/store';

const money = (n: number) => `$${n.toFixed(2)}`;

/**
 * Settings → Team. A team is made for one of your projects and shares only it;
 * another project is another team. Alone it is free; a team is one monthly plan
 * with some members, and add-ons for more. The owner pays in Stripe, in the
 * browser; until then the team cannot invite.
 */
export function TeamCard() {
  const [connected, setConnected] = useState<boolean | null>(null);
  const [state, setState] = useState<Teams | null>(null);
  const [projects, setProjects] = useState<Project[]>([]);
  const [busy, setBusy] = useState(false);
  const [projectId, setProjectId] = useState('');
  const [name, setName] = useState('');

  const run = useCallback(async (action: TeamAction, args: TeamArgs = {}, done?: string) => {
    setBusy(true);
    try {
      const answer = await teamAction(action, args);
      setState(answer);
      // the app links a project to the team made for it (pithub_sync::reconcile_teams)
      setProjects((await getStore()).projects ?? []);
      if (done) toast(done);
      return answer;
    } catch (e) {
      toast.error(String(e));
      return null;
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    pithubStatus()
      .then(s => {
        setConnected(s.connected);
        if (s.connected) void run('mine');
      })
      .catch(() => setConnected(false));
  }, [run]);

  // Back from paying in the browser: read the teams again.
  useEffect(() => {
    if (!connected) return;
    const again = () => void run('mine');
    window.addEventListener('focus', again);
    return () => window.removeEventListener('focus', again);
  }, [connected, run]);

  // A project with a team already has the one it can have.
  const free = projects.filter(p => p.uid && !p.team);
  const picked = free.find(p => p.id === projectId);
  const create = () => {
    if (!picked) return;
    void run(
      'create',
      { name: name.trim() || picked.name, project: picked.uid, projectName: picked.name },
      'Team made. Push the project to share it.'
    ).then(ok => {
      if (!ok) return;
      setName('');
      setProjectId('');
    });
  };

  return (
    <SettingsSection
      title="Your teams"
      description={
        state
          ? `Free on your own. A team is one project, ${money(state.plan.price)}/month or ${money(state.plan.yearlyPrice)}/year with ${state.plan.members} members.`
          : 'Free on your own.'
      }
    >
      {connected === false ? (
        <p className={settingsBodyTextClass}>Connect OpenPrompt in Connections first.</p>
      ) : !state ? (
        <p className={settingsBodyTextClass}>Reading your teams…</p>
      ) : (
        <div className="space-y-4">
          {state.invites.map(invite => (
            <div
              key={invite.id}
              className="flex flex-wrap items-center gap-2 rounded-md border bg-muted/30 px-3 py-2 text-sm"
            >
              <UsersIcon className="size-4 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1 truncate">
                {invite.name}{' '}
                <span className="text-muted-foreground">· from {invite.ownerEmail}</span>
              </span>
              <Button
                size="sm"
                disabled={busy}
                onClick={() =>
                  void run('accept', { teamId: invite.id }, `You joined ${invite.name}`)
                }
              >
                Join
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => void run('decline', { teamId: invite.id })}
              >
                Decline
              </Button>
            </div>
          ))}

          {state.teams.map(team => (
            <TeamBox key={team.id} team={team} myPlan={state.myPlan} busy={busy} run={run} />
          ))}

          {/* A team is made for a project: which one is asked first. */}
          <div className="flex flex-wrap items-center gap-2">
            <select
              aria-label="Project for the new team"
              className="h-8 w-48 rounded-md border bg-background px-2 text-sm"
              value={projectId}
              disabled={busy || free.length === 0}
              onChange={e => setProjectId(e.target.value)}
            >
              <option value="">
                {free.length ? 'Pick a project' : 'No project without a team'}
              </option>
              {free.map(p => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
            <Input
              className="h-8 max-w-48"
              placeholder={picked ? picked.name : 'Team name'}
              value={name}
              maxLength={60}
              disabled={!picked}
              onChange={e => setName(e.target.value)}
              onKeyDown={e => {
                if (e.key === 'Enter') create();
              }}
            />
            <Button size="sm" variant="outline" disabled={busy || !picked} onClick={create}>
              Create team
            </Button>
          </div>
        </div>
      )}
    </SettingsSection>
  );
}

function TeamBox({
  team,
  myPlan,
  busy,
  run,
}: {
  team: Team;
  myPlan: TeamBilling | null;
  busy: boolean;
  run: (action: TeamAction, args?: TeamArgs, done?: string) => Promise<Teams | null>;
}) {
  const [email, setEmail] = useState('');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [switching, setSwitching] = useState(false);
  const invite = () =>
    void run('invite', { teamId: team.id, email }, `Invited ${email.trim()}`).then(
      ok => ok && setEmail('')
    );
  const used = team.members.length + team.invited.length;
  // Stripe's own page, in the browser: Checkout to pay, the portal to manage.
  const pay = (action: 'checkout' | 'portal' | 'period', period?: 'month' | 'year') =>
    void run(action, { teamId: team.id, period }).then(answer => {
      if (answer?.url) void openUrl(answer.url);
    });

  return (
    <div className="space-y-2 rounded-md border p-3">
      <div className="flex flex-wrap items-baseline gap-x-2">
        <p className="text-sm font-medium">{team.name}</p>
        <p className="text-xs text-muted-foreground">
          {team.project ? `${team.project.name} · ` : ''}
          {money(team.monthly)}/month · {billingLine(team)}
        </p>
      </div>
      {team.billingOn && team.owner ? (
        <div className="flex flex-wrap items-center gap-2 rounded-md bg-muted/50 px-2.5 py-2">
          <p className={cn(settingsBodyTextClass, 'min-w-0 flex-1')}>
            {team.paid
              ? switching
                ? 'Unused time is credited and the new period starts today, for all your teams.'
                : 'All your teams are on one bill. Card, invoices and cancelling are in Stripe.'
              : myPlan
                ? `Add it to your ${myPlan.period === 'year' ? 'yearly' : 'monthly'} plan: ${
                    myPlan.period === 'year'
                      ? `${money(team.yearly)}/year`
                      : `${money(team.monthly)}/month`
                  } more, prorated for the days left. Still one bill.`
                : `Pay for the plan to invite people. Yearly is ${monthsFree(team)} months free.`}
          </p>
          {team.paid ? (
            <>
              <Button
                size="sm"
                variant={switching ? 'default' : 'ghost'}
                disabled={busy}
                onClick={() => {
                  if (!switching) return setSwitching(true);
                  setSwitching(false);
                  pay('period', team.billing?.period === 'year' ? 'month' : 'year');
                }}
              >
                {team.billing?.period === 'year'
                  ? switching
                    ? 'Switch to monthly now'
                    : 'Switch to monthly'
                  : switching
                    ? 'Pay yearly now'
                    : 'Switch to yearly'}
              </Button>
              <Button size="sm" variant="outline" disabled={busy} onClick={() => pay('portal')}>
                <CreditCardIcon />
                Manage billing
              </Button>
            </>
          ) : myPlan ? (
            <Button size="sm" disabled={busy} onClick={() => pay('checkout')}>
              <CreditCardIcon />
              Add to my plan
            </Button>
          ) : (
            <>
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                onClick={() => pay('checkout', 'month')}
              >
                <CreditCardIcon />
                {money(team.monthly)}/month
              </Button>
              <Button size="sm" disabled={busy} onClick={() => pay('checkout', 'year')}>
                <CreditCardIcon />
                {money(team.yearly)}/year
              </Button>
            </>
          )}
        </div>
      ) : !team.paid ? (
        <p className={settingsBodyTextClass}>Waiting for {team.ownerEmail} to pay for the plan.</p>
      ) : null}
      <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
        Members {used} of {team.limits.members}
        {team.owner && (
          <>
            <Button
              size="sm"
              variant="outline"
              className="h-6 px-2 text-xs"
              disabled={busy}
              title={`Add a member to the plan: ${money(team.plan.extraMember)}/month`}
              onClick={() => void run('extra', { teamId: team.id, delta: 1 })}
            >
              +
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className="h-6 px-2 text-xs"
              disabled={busy || team.extra.members === 0 || used >= team.limits.members}
              title="Take a member off the plan"
              onClick={() => void run('extra', { teamId: team.id, delta: -1 })}
            >
              −
            </Button>
          </>
        )}
      </span>

      <ul className="divide-y rounded-md border text-sm">
        {team.members.map(m => (
          <li key={m.id} className="flex items-center gap-2 px-3 py-1.5">
            <span className="min-w-0 flex-1 truncate">{m.email || m.id}</span>
            {m.owner && <Badge variant="secondary">owner</Badge>}
            {team.owner && !m.owner && (
              <Button
                size="sm"
                variant="ghost"
                className="h-7"
                disabled={busy}
                onClick={() =>
                  void run('remove', { teamId: team.id, member: m.id }, `Removed ${m.email}`)
                }
              >
                Remove
              </Button>
            )}
          </li>
        ))}
        {team.invited.map(e => (
          <li key={e} className="flex items-center gap-2 px-3 py-1.5 text-muted-foreground">
            <span className="min-w-0 flex-1 truncate">{e}</span>
            <Badge variant="outline">invited</Badge>
            {team.owner && (
              <Button
                size="sm"
                variant="ghost"
                className="h-7"
                disabled={busy}
                onClick={() => void run('uninvite', { teamId: team.id, email: e })}
              >
                Cancel
              </Button>
            )}
          </li>
        ))}
      </ul>

      <div className="flex flex-wrap items-center gap-2">
        {team.owner ? (
          <>
            <Input
              className="h-8 max-w-xs"
              type="email"
              placeholder={team.paid ? 'Add by email' : 'Pay first to add people'}
              disabled={!team.paid}
              value={email}
              onChange={e => setEmail(e.target.value)}
              onKeyDown={e => {
                if (e.key === 'Enter' && email.trim()) invite();
              }}
            />
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !team.paid || !email.trim()}
              onClick={invite}
            >
              Add
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className="ml-auto text-destructive"
              disabled={busy}
              onClick={() =>
                confirmDelete
                  ? void run('delete', { teamId: team.id }, `${team.name} deleted`)
                  : setConfirmDelete(true)
              }
            >
              {confirmDelete ? 'Click again to delete' : 'Delete team'}
            </Button>
          </>
        ) : (
          <Button
            size="sm"
            variant="ghost"
            className="ml-auto"
            disabled={busy}
            onClick={() => void run('leave', { teamId: team.id }, `You left ${team.name}`)}
          >
            Leave team
          </Button>
        )}
      </div>
    </div>
  );
}

/** Where a team's plan stands, after its price. */
function billingLine(team: Team) {
  if (!team.billingOn) return 'free here';
  if (!team.billing || !team.paid) return 'not paid yet';
  if (team.billing.status === 'past_due') return 'payment failed, Stripe is retrying';
  const renews = new Date(team.billing.renews * 1000).toLocaleDateString('en-US', {
    month: 'short',
    day: 'numeric',
  });
  const each = team.billing.period === 'year' ? 'yearly' : 'monthly';
  return `paid ${each}, ${team.billing.ends ? 'ends' : 'renews'} ${renews}`;
}

/** How many months of twelve a yearly plan saves. */
const monthsFree = (team: Team) => Math.round(12 - team.yearly / team.monthly);

/** A project's settings: the team made for it, if any. Teams are made in Settings → Team. */
export function ProjectTeam({ project }: { project: Project }) {
  if (!project.team) return null;
  return (
    <SettingsSection title="Team" description={`Shared with ${project.teamName ?? 'a team'}.`} />
  );
}
