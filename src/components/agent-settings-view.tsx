import { useCallback, useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';

import { FeatureToggle, ModelSelect } from '@/components/agent-setup';
import { PermissionsCard } from '@/components/permissions-card';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { SparklesIcon } from 'lucide-react';
import { SettingsSection, settingsPageClass } from '@/components/workspace/shared';
import {
  ACCOUNT_EVENT,
  accountState,
  getStore,
  saveSettings,
  SETTINGS_CHANGED,
  a2aEndpoints,
  enhanceTeamAgent,
  listTeamAgents,
  type AccountState,
  type AgentRow,
  type Settings,
  type A2AEndpoint,
  type Store,
  type TeamAgent,
} from '@/store';
import { useAgentStatus } from '@/lib/use-agent-status';
import { cn } from '@/lib/utils';

/** Agent Mode: connections, usage, and quota failover. Plan/Build and CLI are on the chat. */
export function AgentSettingsView({
  settings: settingsProp,
  projectId,
  onSaved,
  className,
}: {
  settings?: Settings;
  /** Set inside Agent Mode: unlocks the project's named @mention agents. */
  projectId?: string;
  /** The project's folder - Smart Enhance runs the local agent there. */
  folder?: string;
  onSaved?: (s: Store) => void;
  className?: string;
}) {
  const [settings, setSettings] = useState<Settings | undefined>(settingsProp);
  const mode = settings?.agentMode ?? {};
  const [account, setAccount] = useState<AccountState | null>(null);

  useEffect(() => {
    if (settingsProp) {
      setSettings(settingsProp);
      return;
    }
    getStore()
      .then(s => setSettings(s.settings))
      .catch(() => {});
  }, [settingsProp]);

  useEffect(() => {
    const on = (e: Event) => {
      const next = (e as CustomEvent<Store>).detail?.settings;
      if (next) setSettings(next);
    };
    window.addEventListener(SETTINGS_CHANGED, on);
    return () => window.removeEventListener(SETTINGS_CHANGED, on);
  }, []);

  useEffect(() => {
    accountState(true)
      .then(setAccount)
      .catch(() => {});
    const un = listen<AccountState>(ACCOUNT_EVENT, e => setAccount(e.payload));
    return () => {
      void un.then(f => f());
    };
  }, []);

  // Pro and Team send Enhance / commit messages to OpenPrompt's hosted models
  // first unless this is off (acp::oneshot); Agent Mode only runs connected CLIs.
  const paid = account?.tier === 'pro' || account?.tier === 'team';

  const save = async (patch: Settings['agentMode']) => {
    try {
      const next = await saveSettings({ agentMode: { ...mode, ...patch } });
      setSettings(next.settings);
      onSaved?.(next);
      toast('Settings saved');
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className={cn(settingsPageClass, className)}>
      <SettingsSection
        title="Agents"
        description="Connect CLIs in Settings. The chat picks which one runs."
      >
        <div className="space-y-4">
          <div className="min-w-0 divide-y overflow-hidden rounded-lg border border-border/70">
            <FeatureToggle
              id="prefer-openprompt"
              label="Prioritize OpenPrompt"
              description={
                paid
                  ? 'Enhance and commit messages use OpenPrompt first, your agents after.'
                  : 'Pro and Team: Enhance and commit messages use OpenPrompt first.'
              }
              on={paid && mode.preferOpenPrompt !== false}
              disabled={!paid}
              className="px-3"
              onChange={v => void save({ preferOpenPrompt: v })}
            />
            <FeatureToggle
              id="agent-failover"
              label="Switch agents when usage runs out"
              description="Move to the next connected agent when one hits its limit."
              on={mode.failover !== false}
              className="px-3"
              onChange={v => void save({ failover: v })}
            />
          </div>
        </div>
      </SettingsSection>

      {projectId ? <TeamAgentsCard projectId={projectId} /> : null}

      <PermissionsCard
        kinds={['project']}
        title="Project folders"
        description="So Agent Mode can read and change project files."
      />
    </div>
  );
}

/** Connected CLIs - what a team agent can be pinned to. */
export function useAgentModelOptions() {
  const status = useAgentStatus();
  return { agents: (status?.agents ?? []).filter(a => a.connected) };
}

export type TeamDraft = {
  id?: string;
  name: string;
  description: string;
  url: string;
  /** The agent (optionally `agent:model`) this one runs on. '' = pipeline picks. */
  model: string;
};

/** Named agents for this project - the roster the composer's `@` offers. */
function TeamAgentsCard({ projectId }: { projectId: string }) {
  const [team, setTeam] = useState<TeamAgent[]>([]);
  const [endpoints, setEndpoints] = useState<A2AEndpoint[]>([]);

  const reload = useCallback(async () => {
    const rows = await listTeamAgents(projectId).catch(() => [] as TeamAgent[]);
    setTeam(rows);
    // Starting the A2A server is the point - these URLs are live once shown.
    setEndpoints(
      rows.length === 0
        ? []
        : await a2aEndpoints(projectId)
            .then(r => r.agents)
            .catch(() => [])
    );
  }, [projectId]);

  useEffect(() => {
    void reload();
  }, [reload]);

  const endpointOf = (name: string) => endpoints.find(e => e.name === name);

  return (
    <SettingsSection title="Team" description="Named roles you @mention in the chat.">
      <div className="min-w-0 divide-y overflow-hidden rounded-lg border border-border/70">
        {team.length === 0 && (
          <p className="px-3 py-3 text-sm text-muted-foreground">
            No named agents yet. Create them from the Agents section in the project sidebar.
          </p>
        )}
        {team.map(a => (
          <div key={a.id} className="flex items-center gap-3 px-3 py-3">
            <div className="min-w-0 flex-1 text-left">
              <p className="truncate text-sm leading-relaxed">
                @{a.name}
                {a.url && <span className="ml-2 text-xs text-muted-foreground">remote</span>}
              </p>
              <p className="truncate text-sm text-muted-foreground">
                {a.description || 'No description'}
              </p>
              {/* the A2A address - any A2A client can call this agent here */}
              <p className="truncate font-mono text-xs text-muted-foreground">
                {endpointOf(a.name)?.card ?? a.url}
              </p>
            </div>
          </div>
        ))}
      </div>
    </SettingsSection>
  );
}

export function TeamAgentForm({
  draft,
  projectId,
  folder,
  agents,
  busy,
  onChange,
  onSave,
  onCancel,
}: {
  draft: TeamDraft;
  projectId: string;
  folder: string;
  agents: AgentRow[];
  busy: boolean;
  onChange: (d: TeamDraft) => void;
  onSave: () => void;
  onCancel: () => void;
}) {
  const [enhancing, setEnhancing] = useState(false);

  // Same Smart Enhance the composer uses, pointed at the role brief.
  const enhance = async () => {
    const text = draft.description.trim();
    if (!text || enhancing) return;
    setEnhancing(true);
    try {
      const r = await enhanceTeamAgent(projectId, folder, draft.name, text);
      onChange({ ...draft, description: r.text });
    } catch (e) {
      toast.error(String(e));
    } finally {
      setEnhancing(false);
    }
  };

  return (
    <div className="space-y-2 py-3">
      <Input
        autoFocus
        value={draft.name}
        placeholder="Frontend Developer"
        onChange={e => onChange({ ...draft, name: e.target.value })}
      />
      <Textarea
        value={draft.description}
        rows={3}
        disabled={enhancing}
        placeholder="What this agent owns, e.g. React components under src/components"
        onChange={e => onChange({ ...draft, description: e.target.value })}
      />
      {/* This agent's own model, the way an agent definition names one in front
          matter. Meaningless for a remote agent, which brings its own. */}
      {!draft.url.trim() && (
        <div className="flex items-center justify-between gap-4">
          <p className="shrink-0 text-sm font-normal">Model</p>
          <ModelSelect
            label={`Model for ${draft.name || 'this agent'}`}
            value={selectedValue(draft.model, agents, agentOptions(agents))}
            onChange={v => onChange({ ...draft, model: v })}
            placeholder="Automatic"
            options={agentOptions(agents)}
          />
        </div>
      )}
      <Input
        value={draft.url}
        placeholder="Remote A2A agent URL (optional)"
        onChange={e => onChange({ ...draft, url: e.target.value })}
      />
      <div className="flex items-center gap-2">
        <Button
          size="sm"
          disabled={!draft.name.trim() || busy || enhancing}
          onClick={() => void onSave()}
        >
          {busy ? 'Saving…' : 'Save'}
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="ml-auto h-7 gap-1.5 px-2 text-sm font-normal text-muted-foreground"
          title="Rewrite this as the agent's own brief, using project context"
          disabled={!draft.description.trim() || enhancing}
          onClick={() => void enhance()}
        >
          <SparklesIcon className={cn('size-3.5', enhancing && 'animate-pulse')} />
          {enhancing ? 'Enhancing…' : 'Enhance'}
        </Button>
      </div>
    </div>
  );
}

export function agentOptions(agents: AgentRow[]) {
  const rows: { value: string; label: string }[] = [];
  const seen = new Set<string>();
  for (const a of agents) {
    if (seen.has(a.id)) continue;
    seen.add(a.id);
    rows.push({ value: a.id, label: a.label });
    for (const m of a.binding?.models ?? []) {
      rows.push({ value: `${a.id}:${m.id}`, label: `${a.label} · ${m.label}` });
    }
  }
  return rows;
}

export function selectedValue(stored: string, agents: AgentRow[], options: { value: string }[]) {
  if (!stored) return '';
  if (options.some(o => o.value === stored)) return stored;
  if (stored.includes(':')) return stored;
  const row = agents.find(a => a.id === stored);
  const model = row?.binding?.model;
  if (model) return `${stored}:${model}`;
  return stored;
}
