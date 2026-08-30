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
import { PlusIcon, SparklesIcon, Trash2Icon } from 'lucide-react';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsPageClass,
} from '@/components/workspace/shared';
import {
  ACCOUNT_EVENT,
  accountState,
  agentStatus,
  getStore,
  openpromptAgentConfig,
  saveSettings,
  setAgentModel,
  setOpenpromptAgentModels,
  a2aEndpoints,
  enhanceTeamAgent,
  listTeamAgents,
  saveTeamAgent,
  deleteTeamAgent,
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
  folder,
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
      {projectId ? (
        <TeamAgentsCard
          projectId={projectId}
          folder={folder ?? ''}
          agents={connected}
          includeOpenPrompt={allowed}
          hostedModels={hostedModels}
        />
      ) : null}
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Agents</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            {allowed
              ? 'OpenPrompt runs on your account with nothing to install. Connect local CLIs in Settings \u2192 Agent CLIs to use your own as a backup.'
              : 'Agent Mode runs on any coding-agent CLI you connect in Settings \u2192 Agent CLIs - unmetered, on your own account. The hosted OpenPrompt agent, which needs no CLI at all, is included on Pro.'}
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
                description={
                  allowed
                    ? 'Try the hosted agent first. A connected CLI runs if it is unavailable or out of tokens.'
                    : 'Available on Pro. On Free, Agent Mode always runs on a connected CLI.'
                }
                on={allowed && mode.preferOpenPrompt !== false}
                disabled={!allowed}
                onChange={v => void save({ preferOpenPrompt: v })}
              />
            </div>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Pipeline</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Automatic picks the best model for the prompt. Quota failover still switches when a
            limit hits.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <div className="min-w-0 divide-y">
            {/* Plan is its own stage: it reads the repo and decides what the
                sub-tasks are, which is a different job from writing them. */}
            <RoleRow
              title="Plan"
              detail="Read the repo and break the task into sub-tasks."
              agents={connected}
              includeOpenPrompt={allowed}
              hostedModels={hostedModels}
              value={mode.planAgent ?? ''}
              onChange={v => void pickRole(v, 'planAgent', save)}
            />
            <RoleRow
              title="Build"
              detail="Write the code for each sub-task."
              agents={connected}
              includeOpenPrompt={allowed}
              hostedModels={hostedModels}
              value={mode.build ?? ''}
              onChange={v => void pickRole(v, 'build', save)}
            />
            <FeatureToggle
              id="agent-test"
              label="Test"
              description="Run after Build."
              on={mode.test !== false}
              onChange={v => void save({ test: v })}
            />
            {mode.test !== false && (
              <RoleRow
                title="Test model"
                detail="Who verifies."
                agents={connected}
                includeOpenPrompt={allowed}
                hostedModels={hostedModels}
                value={mode.testAgent ?? ''}
                onChange={v => void pickRole(v, 'testAgent', save)}
              />
            )}
            <FeatureToggle
              id="agent-failover"
              label="Continue when quota runs out"
              description="Switch models when quota runs out."
              on={mode.failover !== false}
              onChange={v => void save({ failover: v })}
            />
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

type TeamDraft = {
  id?: string;
  name: string;
  description: string;
  url: string;
  /** The agent (optionally `agent:model`) this one runs on. '' = pipeline picks. */
  model: string;
};

/** Named agents for this project - the roster the composer's `@` offers. */
function TeamAgentsCard({
  projectId,
  folder,
  agents,
  includeOpenPrompt,
  hostedModels,
}: {
  projectId: string;
  folder: string;
  /** Connected CLIs, so each agent can be pinned to one. */
  agents: AgentRow[];
  includeOpenPrompt: boolean;
  hostedModels: BedrockModelRow[];
}) {
  const [team, setTeam] = useState<TeamAgent[]>([]);
  const [draft, setDraft] = useState<TeamDraft | null>(null);
  const [busy, setBusy] = useState(false);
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

  const save = async () => {
    if (!draft?.name.trim() || busy) return;
    setBusy(true);
    try {
      await saveTeamAgent(
        projectId,
        draft.name,
        draft.description,
        draft.url,
        draft.id,
        draft.model
      );
      await reload();
      setDraft(null);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (id: string) => {
    try {
      await deleteTeamAgent(id);
      await reload();
    } catch (e) {
      toast.error(String(e));
    }
  };

  const endpointOf = (name: string) => endpoints.find(e => e.name === name);

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>Team</CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          Name roles like Frontend or Reviewer, then <code className="text-xs">@</code> mention them
          in the composer. Mentioned agents run together and can read each other&apos;s work.
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-3 pt-(--card-spacing)">
        <div className="min-w-0 divide-y">
          {team.length === 0 && !draft && (
            <p className="py-3 text-sm text-muted-foreground">
              No named agents yet. Without them Agent Mode plans and routes as it always has.
            </p>
          )}
          {team.map(a =>
            draft?.id === a.id ? (
              <TeamAgentForm
                key={a.id}
                draft={draft}
                projectId={projectId}
                folder={folder}
                agents={agents}
                includeOpenPrompt={includeOpenPrompt}
                hostedModels={hostedModels}
                busy={busy}
                onChange={setDraft}
                onSave={save}
                onCancel={() => setDraft(null)}
              />
            ) : (
              <div key={a.id} className="flex items-center gap-3 py-3">
                <button
                  type="button"
                  className="min-w-0 flex-1 text-left"
                  onClick={() =>
                    setDraft({
                      id: a.id,
                      name: a.name,
                      description: a.description,
                      url: a.url,
                      model: a.model ?? '',
                    })
                  }
                >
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
                </button>
                <Button
                  variant="ghost"
                  size="icon"
                  className="size-8 shrink-0 text-muted-foreground"
                  title={`Delete ${a.name}`}
                  onClick={() => void remove(a.id)}
                >
                  <Trash2Icon />
                </Button>
              </div>
            )
          )}
          {draft && !draft.id && (
            <TeamAgentForm
              draft={draft}
              projectId={projectId}
              folder={folder}
              agents={agents}
              includeOpenPrompt={includeOpenPrompt}
              hostedModels={hostedModels}
              busy={busy}
              onChange={setDraft}
              onSave={save}
              onCancel={() => setDraft(null)}
            />
          )}
        </div>
        {!draft && (
          <Button
            variant="outline"
            size="sm"
            className="gap-1.5"
            onClick={() => setDraft({ name: '', description: '', url: '', model: '' })}
          >
            <PlusIcon className="size-3.5" />
            Add agent
          </Button>
        )}
      </CardContent>
    </Card>
  );
}

function TeamAgentForm({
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
        placeholder={
          'What this agent owns, e.g. React components and styling under src/components. ' +
          'Enhance rewrites it as the agent\u2019s own brief: \u201cYou are the Frontend ' +
          'Developer, a senior engineer who\u2026\u201d'
        }
        onChange={e => onChange({ ...draft, description: e.target.value })}
      />
      {/* This agent's own model, the way an agent definition names one in front
          matter. Meaningless for a remote agent, which brings its own. */}
      {!draft.url.trim() && (
        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0 flex-1 space-y-0.5">
            <p className="text-sm leading-none font-normal">Model</p>
            <p className="text-sm leading-relaxed text-muted-foreground">
              What this agent runs on, whatever the pipeline picks for the rest.
            </p>
          </div>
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
        placeholder="Remote A2A agent URL (optional) - https://host/agents/reviewer"
        onChange={e => onChange({ ...draft, url: e.target.value })}
      />
      <p className="text-xs text-muted-foreground">
        Leave the URL empty and this agent runs here, on one of your connected CLIs, served as an
        A2A agent of its own. Fill it in to hand the role to an A2A agent running somewhere else.
      </p>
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

function agentOptions(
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

function selectedValue(stored: string, agents: AgentRow[], options: { value: string }[]) {
  if (!stored) return '';
  if (options.some(o => o.value === stored)) return stored;
  if (stored.includes(':')) return stored;
  const row = agents.find(a => a.id === stored);
  const model = row?.binding?.model;
  if (model) return `${stored}:${model}`;
  return stored;
}
