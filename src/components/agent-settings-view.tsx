import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';

import {
  AgentSetup,
  FeatureToggle,
  OpenPromptAgentPanel,
  modelSelectClass,
} from '@/components/agent-setup';
import { AgentMeter } from '@/components/plan-card';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
  settingsPageClass,
} from '@/components/workspace/shared';
import {
  ACCOUNT_EVENT,
  accountState,
  agentStatus,
  openpromptAgentConfig,
  saveSettings,
  setAgentModel,
  setOpenpromptAgentModels,
  type AccountState,
  type AgentRow,
  type AgentStatus,
  type BedrockModelRow,
  type Settings,
  type Store,
} from '@/store';
import { cn } from '@/lib/utils';

/** Agent Mode only: connections, usage, Build / Test models, quota failover. */
export function AgentSettingsView({
  settings,
  onSaved,
}: {
  settings?: Settings;
  onSaved: (s: Store) => void;
}) {
  const mode = settings?.agentMode ?? {};
  const [account, setAccount] = useState<AccountState | null>(null);
  const [status, setStatus] = useState<AgentStatus | null>(null);
  const [hostedModels, setHostedModels] = useState<BedrockModelRow[]>([]);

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
      onSaved(await saveSettings({ agentMode: { ...mode, ...patch } }));
      toast('Settings saved');
    } catch (e) {
      toast.error(String(e));
    }
  };

  const connected = (status?.agents ?? []).filter(a => a.connected && a.id !== 'openprompt');

  return (
    <div className={settingsPageClass}>
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>OpenPrompt agent</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Hosted models on your plan.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          {account?.agent ? <AgentMeter agent={account.agent} /> : null}
          <OpenPromptAgentPanel allowed={allowed} />
          {allowed && (
            <FeatureToggle
              id="prefer-openprompt"
              label="Prioritize OpenPrompt"
              description="Use OpenPrompt first."
              on={mode.preferOpenPrompt !== false}
              onChange={v => void save({ preferOpenPrompt: v })}
              className="rounded-xl border px-4"
            />
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Local CLIs</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Connect a CLI and pick its model.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <AgentSetup onLoaded={setStatus} onConnected={setStatus} />
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Pipeline</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            Who plans, codes, and tests.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <div className="min-w-0 divide-y overflow-hidden rounded-xl border">
            <RoleRow
              title="Build"
              detail="Plan and write code."
              agents={connected}
              includeOpenPrompt={allowed}
              hostedModels={hostedModels}
              value={mode.build ?? ''}
              onChange={v => void pickRole(v, 'build', save)}
            />
            <div>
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
                  nested
                />
              )}
            </div>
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
    </div>
  );
}

async function pickRole(
  value: string,
  key: 'build' | 'testAgent',
  save: (patch: Settings['agentMode']) => Promise<void>
) {
  const i = value.indexOf(':');
  const agent = i < 0 ? value : value.slice(0, i);
  const model = i < 0 ? '' : value.slice(i + 1);
  await save({ [key]: value });
  try {
    if (agent === 'openprompt' && model) {
      await setOpenpromptAgentModels(
        key === 'build' ? { plan: model, code: model } : { test: model }
      );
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
  nested = false,
}: {
  title: string;
  detail: string;
  agents: AgentRow[];
  includeOpenPrompt: boolean;
  hostedModels: BedrockModelRow[];
  value: string;
  onChange: (v: string) => void;
  nested?: boolean;
}) {
  const options = agentOptions(agents, includeOpenPrompt, hostedModels);
  const selected = selectedValue(value, agents, options);
  return (
    <div
      className={cn(
        'grid grid-cols-1 items-center gap-x-3 gap-y-2 p-3 sm:grid-cols-[minmax(0,1fr)_minmax(16rem,22rem)]',
        nested && 'border-t pt-3'
      )}
    >
      <div className="min-w-0">
        <p className="truncate text-sm font-normal leading-relaxed">{title}</p>
        <p className="truncate text-sm text-muted-foreground">{detail}</p>
      </div>
      <select
        aria-label={title}
        className={modelSelectClass}
        value={selected}
        onChange={e => onChange(e.target.value)}
      >
        <option value="">Automatic</option>
        {options.map(o => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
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
