import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';

import {
  AgentSetup,
  FeatureToggle,
  OpenPromptAgentPanel,
  ModelSelect,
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
  getStore,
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
  settings: settingsProp,
  onSaved,
  className,
}: {
  settings?: Settings;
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
      <Card>
        <CardHeader className="border-b">
          <CardTitle className={settingsCardTitleClass}>Agents</CardTitle>
          <CardDescription className={settingsCardDescriptionClass}>
            {allowed
              ? 'OpenPrompt runs on your account with nothing to install. Connect a local CLI as a backup, or to use your own.'
              : 'Agent Mode runs on any coding-agent CLI you connect below - unmetered, on your own account. The hosted OpenPrompt agent, which needs no CLI at all, is included on Pro.'}
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4 pt-(--card-spacing)">
          {/* A pool of zero is not a meter - on Free the hosted agent is not
              part of the plan, so a 0/0 bar would be reporting on nothing. */}
          {account?.agent && account.agent.limit > 0 ? <AgentMeter agent={account.agent} /> : null}
          <div className="min-w-0 divide-y overflow-hidden rounded-xl border">
            <OpenPromptAgentPanel allowed={allowed} />
            <AgentSetup framed={false} onLoaded={setStatus} onConnected={setStatus} />
          </div>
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
            className="rounded-xl border px-4"
          />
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
      <ModelSelect
        label={title}
        value={selected}
        onChange={onChange}
        placeholder="Automatic"
        options={options}
        className="w-full max-w-none"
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
