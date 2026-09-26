import { LockIcon, ShieldCheckIcon } from 'lucide-react';

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsBodyTextClass,
  settingsCardDescriptionClass,
  settingsCardTitleClass,
} from '@/components/workspace/shared';
import { useTeamRules } from '@/lib/use-team-rules';
import type { TeamRuleKey } from '@/store';

/** What each rule takes away, as the member reads it. Mirrors the website's list. */
const LABELS: Record<TeamRuleKey, string> = {
  deleteChats: 'Deleting chats',
  deletePrompts: 'Deleting captured prompts',
  deleteNotes: 'Deleting notes',
  deleteProjects: 'Deleting projects',
  createChats: 'Starting new chats',
  createNotes: 'Creating notes',
  manageTeamAgents: 'Changing team agents',
  connectAgents: 'Connecting agents and changing their models',
  connectGitHub: 'Connecting a GitHub account',
  connectApps: 'Connecting apps (IDE integration, remote agents)',
  pauseProjects: 'Pausing monitoring',
  changeCapture: 'Turning capture or usage sync off',
  exportPrompts: 'Exporting prompts',
};

const AGENT_LABELS: Record<string, string> = {
  claude: 'Claude',
  codex: 'Codex',
  cursor: 'Cursor',
  antigravity: 'Antigravity',
  copilot: 'GitHub Copilot',
  openprompt: 'OpenPrompt agent',
};

/** Settings → Plan: the team's rules on this app, when a team manages it. */
export function TeamRulesCard() {
  const rules = useTeamRules();
  if (!rules.managed) return null;
  const locked = rules.deny.filter(k => k in LABELS);

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={`${settingsCardTitleClass} flex items-center gap-2`}>
          <ShieldCheckIcon className="size-4 text-muted-foreground" />
          Managed by your team
        </CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          {rules.from ? `Set by the team ${rules.from} belongs to` : 'Set by your team owner'} on
          openprompt.tech. They update within a minute of a change, and stay on this device if you
          sign out or switch accounts.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4 pt-(--card-spacing)">
        {locked.length > 0 && (
          <div className="space-y-1.5">
            <p className="text-sm font-medium">Turned off</p>
            <ul className="space-y-1">
              {locked.map(k => (
                <li key={k} className={`flex items-center gap-2 ${settingsBodyTextClass}`}>
                  <LockIcon className="size-3.5 shrink-0" />
                  {LABELS[k]}
                </li>
              ))}
            </ul>
          </div>
        )}
        {rules.agents && (
          <div className="space-y-1">
            <p className="text-sm font-medium">Agents you can use</p>
            <p className={settingsBodyTextClass}>
              {rules.agents.length
                ? rules.agents.map(a => AGENT_LABELS[a] ?? a).join(', ')
                : 'None - no agent CLI runs on this app.'}
            </p>
          </div>
        )}
        {rules.repos && (
          <div className="space-y-1">
            <p className="text-sm font-medium">Repositories you can add as projects</p>
            {rules.repos.length ? (
              <ul className="space-y-0.5">
                {rules.repos.map(r => (
                  <li key={r} className="font-mono text-xs text-muted-foreground">
                    {r}
                  </li>
                ))}
              </ul>
            ) : (
              <p className={settingsBodyTextClass}>None yet - ask your team owner to list one.</p>
            )}
          </div>
        )}
      </CardContent>
    </Card>
  );
}
