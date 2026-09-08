import { useCallback, useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';

import { FeatureToggle, OpenPromptAgentPanel, ModelSelect } from '@/components/agent-setup';
import { PermissionsCard } from '@/components/permissions-card';
import { AgentMeter } from '@/components/plan-card';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { SparklesIcon } from 'lucide-react';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsSectionTitleClass,
  settingsPageClass,
} from '@/components/workspace/shared';
import {
  ACCOUNT_EVENT,
  accountState,
  agentStatus,
  getStore,
  openpromptAgentConfig,
  saveSettings,
  SETTINGS_CHANGED,
  setAgentModel,
  setOpenpromptAgentModels,
  a2aEndpoints,
  enhanceTeamAgent,
  listTeamAgents,
  AGENT_WORK_STAGES,
  ALL_STAGES,
  DEFAULT_STAGES,
  type AgentWorkStage,
  type AccountState,
  type AgentRow,
  type AgentStatus,
  type BedrockModelRow,
  type Settings,
  type A2AEndpoint,
  type Store,
  type TeamAgent,
} from '@/store';
import { cn } from '@/lib/utils';

/** Agent Mode only: connections, usage, Build / Test models, quota failover. */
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
  // Stages a run starts with: the saved list, else the pre-stages default mode,
  // else Plan and Build (mirrors `stages_in` on the backend).
  const defaultStages: AgentWorkStage[] = mode.stages?.length
    ? mode.stages
    : mode.workMode === 'plan'
      ? ['plan']
      : mode.workMode === 'test'
        ? ['plan', 'test']
        : DEFAULT_STAGES;
  const [account, setAccount] = useState<AccountState | null>(null);
  const [status, setStatus] = useState<AgentStatus | null>(null);
  const [hostedModels, setHostedModels] = useState<BedrockModelRow[]>([]);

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

  useEffect(() => {
    agentStatus()
      .then(setStatus)
      .catch(() => {});
  }, []);

  const pro = account?.tier === 'pro';
  const allowed = pro || !!account?.agent?.available || (account?.agent?.limit ?? 0) > 0;

  useEffect(() => {
    if (!allowed) {
      setHostedModels([]);
      return;
    }
    openpromptAgentConfig()
      .then(c => setHostedModels(c.models))
      .catch(() => {});
  }, [allowed]);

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

  const connected = (status?.agents ?? []).filter(a => a.connected && a.id !== 'openprompt');

  return (
    <div className={cn(settingsPageClass, className)}>
      <Card>
        <CardHeader className="-mt-(--card-spacing) border-b bg-muted pt-(--card-spacing)">
          <CardTitle className={settingsCardTitleClass}>Agents</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Connect coding-agent CLIs in Settings \u2192 Agent CLIs. They run unmetered, on your own
            account.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          {/* Hide the 0/0 bar on Free — the hosted agent is not on that plan. */}
          {account?.agent && account.agent.limit > 0 ? <AgentMeter agent={account.agent} /> : null}
          <div className="min-w-0 space-y-1">
            <OpenPromptAgentPanel allowed={allowed} />
            <div className="min-w-0 divide-y">
              <FeatureToggle
                id="prefer-openprompt"
                label="Prioritize OpenPrompt"
                description="Lean towards the hosted agent while it has quota. Off, connected CLIs and the hosted agent compete on fit and cost alone."
                on={allowed && mode.preferOpenPrompt !== false}
                disabled={!allowed}
                onChange={v => void save({ preferOpenPrompt: v })}
              />
            </div>
          </div>
          {projectId ? <TeamAgentsCard projectId={projectId} /> : null}
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="-mt-(--card-spacing) border-b bg-muted pt-(--card-spacing)">
          <CardTitle className={settingsCardTitleClass}>Modes and models</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            A run works through Plan, Build and Test in order: Plan reads and proposes, Build
            changes code, Test verifies. On Automatic each step goes to the connected agent and
            model that fit it best - cheaper models for small steps, stronger ones for hard steps,
            and whichever provider has quota left. A change here steers the next run.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <div className="min-w-0 divide-y">
            {/* The stages every run starts with. Plan and Build on; Test off
                until turned on here or in the composer. The composer's pick is
                saved back here. */}
            {AGENT_WORK_STAGES.map(s => {
              const on = defaultStages.includes(s.id);
              const last = on && defaultStages.length === 1;
              return (
                <FeatureToggle
                  key={s.id}
                  id={`agent-stage-${s.id}`}
                  label={`${s.label} stage`}
                  description={
                    last
                      ? `${s.hint} At least one stage stays on.`
                      : DEFAULT_STAGES.includes(s.id)
                        ? `${s.hint} On by default.`
                        : s.hint
                  }
                  on={on}
                  disabled={last}
                  onChange={v =>
                    void save({
                      stages: ALL_STAGES.filter(x => (x === s.id ? v : defaultStages.includes(x))),
                    })
                  }
                />
              );
            })}
            {/* Plan is its own stage: it reads the repo and decides what the
                sub-tasks are, which is a different job from writing them. */}
            <RoleRow
              title="Plan"
              detail="Reads the repo, writes the plan and splits Build runs into steps. Never edits."
              agents={connected}
              includeOpenPrompt={allowed}
              hostedModels={hostedModels}
              value={mode.planAgent ?? ''}
              onChange={v => void pickRole(v, 'planAgent', save)}
            />
            <RoleRow
              title="Build"
              detail="Writes the code for each step. Pin a model to skip the automatic pick."
              agents={connected}
              includeOpenPrompt={allowed}
              hostedModels={hostedModels}
              value={mode.build ?? ''}
              onChange={v => void pickRole(v, 'build', save)}
            />
            <RoleRow
              title="Test"
              detail="Runs the checks and reports pass or fail, after Build or on its own."
              agents={connected}
              includeOpenPrompt={allowed}
              hostedModels={hostedModels}
              value={mode.testAgent ?? ''}
              onChange={v => void pickRole(v, 'testAgent', save)}
            />
            <FeatureToggle
              id="agent-failover"
              label="Continue when quota runs out"
              description="Hand the step to the next best connected agent instead of stopping."
              on={mode.failover !== false}
              onChange={v => void save({ failover: v })}
            />
            <div className="flex items-center justify-between gap-4 py-3">
              <div className="min-w-0 flex-1 space-y-0.5">
                <p className="text-sm leading-none font-normal">Team rounds</p>
                <p className="text-sm leading-relaxed text-muted-foreground">
                  How many times @mentioned agents can go back and forth before the run stops. A
                  coordinator ends it earlier once the goal is reached.
                </p>
              </div>
              <Input
                type="number"
                min={1}
                max={8}
                aria-label="Team rounds"
                className="h-8 w-20 shrink-0"
                defaultValue={mode.teamRounds ?? 3}
                key={mode.teamRounds ?? 3}
                onBlur={e => {
                  const n = Math.max(1, Math.min(8, Math.round(Number(e.target.value) || 3)));
                  if (n !== (mode.teamRounds ?? 3)) void save({ teamRounds: n });
                }}
              />
            </div>
          </div>
        </CardContent>
      </Card>

      <PermissionsCard
        kinds={['project']}
        title="Project folders"
        description="Access to folders added to each project. Needed for Agent Mode to read and change files there."
      />
    </div>
  );
}

/** Connected CLIs plus the hosted models - what a team agent can be pinned to. */
export function useAgentModelOptions() {
  const [status, setStatus] = useState<AgentStatus | null>(null);
  const [account, setAccount] = useState<AccountState | null>(null);
  const [hostedModels, setHostedModels] = useState<BedrockModelRow[]>([]);

  useEffect(() => {
    agentStatus()
      .then(setStatus)
      .catch(() => {});
    accountState(true)
      .then(setAccount)
      .catch(() => {});
  }, []);

  const pro = account?.tier === 'pro';
  const includeOpenPrompt = pro || !!account?.agent?.available || (account?.agent?.limit ?? 0) > 0;

  useEffect(() => {
    if (!includeOpenPrompt) {
      setHostedModels([]);
      return;
    }
    openpromptAgentConfig()
      .then(c => setHostedModels(c.models))
      .catch(() => {});
  }, [includeOpenPrompt]);

  return {
    agents: (status?.agents ?? []).filter(a => a.connected && a.id !== 'openprompt'),
    includeOpenPrompt,
    hostedModels,
  };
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
    <div className="min-w-0 space-y-1 border-t pt-4">
      <p className={settingsSectionTitleClass}>Team</p>
      <p className={settingsCardDescriptionClass}>
        Name roles like Frontend, Backend, QA or Security, then <code className="text-xs">@</code>{' '}
        mention them in the composer - or type a new name after <code className="text-xs">@</code>{' '}
        to create one there. Mentioned agents work the goal in rounds, asking each other with{' '}
        <code className="text-xs">@Name: …</code>, until a coordinator confirms it is reached.
      </p>
      <div className="min-w-0 pt-1">
        <div className="min-w-0 divide-y">
          {team.length === 0 && (
            <p className="py-3 text-sm text-muted-foreground">
              No named agents yet. Create them from the Agents section in the project sidebar.
            </p>
          )}
          {team.map(a => (
            <div key={a.id} className="flex items-center gap-3 py-3">
              <div className="min-w-0 flex-1 text-left">
                <p className="truncate text-sm leading-relaxed">
                  @{a.name}
                  {a.url && <span className="ml-2 text-xs text-muted-foreground">remote</span>}
                </p>
                <p className="truncate text-sm text-muted-foreground">
                  {a.description || 'No description'}
                </p>
                {/* the A2A address - any A2A client can call this agent here */}
                <p className="truncate font-mono text-xs text-muted-foreground/70">
                  {endpointOf(a.name)?.card ?? a.url}
                </p>
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

export function TeamAgentForm({
  draft,
  projectId,
  folder,
  agents,
  includeOpenPrompt,
  hostedModels,
  busy,
  onChange,
  onSave,
  onCancel,
}: {
  draft: TeamDraft;
  projectId: string;
  folder: string;
  agents: AgentRow[];
  includeOpenPrompt: boolean;
  hostedModels: BedrockModelRow[];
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
            value={selectedValue(
              draft.model,
              agents,
              agentOptions(agents, includeOpenPrompt, hostedModels)
            )}
            onChange={v => onChange({ ...draft, model: v })}
            placeholder="Automatic"
            options={agentOptions(agents, includeOpenPrompt, hostedModels)}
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

async function pickRole(
  value: string,
  key: 'planAgent' | 'build' | 'testAgent',
  save: (patch: Settings['agentMode']) => Promise<void>
) {
  const i = value.indexOf(':');
  const agent = i < 0 ? value : value.slice(0, i);
  const model = i < 0 ? '' : value.slice(i + 1);
  await save({ [key]: value });
  try {
    if (agent === 'openprompt' && model) {
      // The hosted agent keeps plan/code/test as separate model slots, and each
      // stage owns exactly one of them — Build no longer writes Plan's.
      const slots: Record<string, string> =
        key === 'testAgent'
          ? { test: model }
          : key === 'planAgent'
            ? { plan: model }
            : { code: model };
      await setOpenpromptAgentModels(slots);
    } else if (agent && model) {
      await setAgentModel(agent, model);
    }
  } catch (e) {
    toast.error(String(e));
  }
}

function RoleRow({
  title,
  detail,
  agents,
  includeOpenPrompt,
  hostedModels,
  value,
  onChange,
  placeholder = 'Automatic',
}: {
  title: string;
  detail: string;
  agents: AgentRow[];
  includeOpenPrompt: boolean;
  hostedModels: BedrockModelRow[];
  value: string;
  onChange: (v: string) => void;
  /** What an empty pick means here — not always "Automatic". */
  placeholder?: string;
}) {
  const options = agentOptions(agents, includeOpenPrompt, hostedModels);
  const selected = selectedValue(value, agents, options);
  return (
    <div className="flex items-center justify-between gap-4 py-3">
      <div className="min-w-0 flex-1 space-y-0.5">
        <p className="text-sm leading-none font-normal">{title}</p>
        <p className="text-sm leading-relaxed text-muted-foreground">{detail}</p>
      </div>
      <ModelSelect
        label={title}
        value={selected}
        onChange={onChange}
        placeholder={placeholder}
        options={options}
      />
    </div>
  );
}

export function agentOptions(
  agents: AgentRow[],
  includeOpenPrompt: boolean,
  hostedModels: BedrockModelRow[]
) {
  const rows: { value: string; label: string }[] = [];
  if (includeOpenPrompt) {
    rows.push({ value: 'openprompt', label: 'OpenPrompt' });
    for (const m of hostedModels) {
      rows.push({
        value: `openprompt:${m.key}`,
        label: `OpenPrompt · ${m.label}`,
      });
    }
  }
  const seen = new Set<string>(['openprompt']);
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
