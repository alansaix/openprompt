import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';

import { ACCOUNT_EVENT, teamRules, type TeamRuleKey, type TeamRules } from '@/store';

/** What a locked control says when hovered. */
export const LOCKED_BY_TEAM = 'Locked by your team';

const OPEN: TeamRules = { managed: false, deny: [], agents: null, repos: null, from: null };

// One copy for every control on screen, refreshed when the account syncs (it
// is what brings new rules) and when the window comes back into focus.
let shared: TeamRules = OPEN;
const subscribers = new Set<(r: TeamRules) => void>();
let listening = false;

function refresh() {
  teamRules()
    .then(r => {
      shared = r;
      subscribers.forEach(fn => fn(r));
    })
    .catch(() => {});
}

function start() {
  if (listening) return;
  listening = true;
  refresh();
  void listen(ACCOUNT_EVENT, refresh);
  window.addEventListener('focus', refresh);
}

export type TeamRulesView = TeamRules & {
  /** May this seat do it? Always true when no team manages the app. */
  can: (key: TeamRuleKey) => boolean;
  agentAllowed: (id: string) => boolean;
};

/** The team rules in force, for locking controls before anyone reaches for them. */
export function useTeamRules(): TeamRulesView {
  const [rules, setRules] = useState(shared);
  useEffect(() => {
    subscribers.add(setRules);
    start();
    setRules(shared);
    return () => {
      subscribers.delete(setRules);
    };
  }, []);
  return {
    ...rules,
    can: key => !rules.deny.includes(key),
    agentAllowed: id => !rules.agents || rules.agents.includes(id),
  };
}
