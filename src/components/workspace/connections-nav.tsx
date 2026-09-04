import * as React from 'react';
import { toast } from 'sonner';
import { ChevronDownIcon, TerminalIcon } from 'lucide-react';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { sourceMeta } from '@/components/workspace/shared';
import { agentStatus, getStore, saveSettings, type AgentRow, type Settings } from '@/store';

/** IDEs OpenPrompt can capture prompts from. Mirrors Settings → Capture sources. */
const CAPTURE_SOURCES = ['claude', 'cursor', 'antigravity', 'codex'] as const;

const Dot = ({ on }: { on: boolean }) => (
  <span
    aria-hidden
    className={
      'size-1.5 shrink-0 rounded-full ' + (on ? 'bg-emerald-500' : 'bg-muted-foreground/40')
    }
  />
);

/**
 * What is connected, in the bar: which agent CLIs can run work, and which IDEs
 * are captured from. Both were previously only legible from Settings.
 */
export function ConnectionsNav({ onOpenSettings }: { onOpenSettings: () => void }) {
  const [agents, setAgents] = React.useState<AgentRow[]>([]);
  const [sources, setSources] = React.useState<Settings['sources']>(undefined);

  const load = React.useCallback(() => {
    agentStatus()
      .then(s => setAgents(s.agents ?? []))
      .catch(() => setAgents([]));
    getStore()
      .then(s => setSources(s.settings?.sources))
      .catch(() => {});
  }, []);

  React.useEffect(() => load(), [load]);

  const connected = agents.filter(a => a.connected);
  const captureOn = CAPTURE_SOURCES.filter(k => sources?.[k] !== false);

  const toggleSource = async (key: string, on: boolean) => {
    try {
      const next = await saveSettings({ sources: { ...sources, [key]: on } });
      setSources(next.settings?.sources);
    } catch (e) {
      toast.error(String(e));
    }
  };

  const trigger = (label: string, count: number, total: number) => (
    <Button
      variant="outline"
      size="sm"
      className="h-7 shrink-0 gap-1.5 rounded-sm px-2 text-sm font-normal"
      title={`${count} of ${total} connected`}
    >
      <Dot on={count > 0} />
      {label} ({count})
      <ChevronDownIcon className="size-3.5 shrink-0 opacity-60" />
    </Button>
  );

  return (
    <div className="flex min-w-0 items-center gap-2 overflow-x-auto overscroll-x-contain px-2 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
      <DropdownMenu onOpenChange={o => o && load()}>
        <DropdownMenuTrigger render={trigger('Agents', connected.length, agents.length)} />
        <DropdownMenuContent align="start" className="w-64">
          <DropdownMenuGroup>
            <DropdownMenuLabel>Agent CLIs</DropdownMenuLabel>
            {agents.length === 0 ? (
              <DropdownMenuItem disabled>No agent CLIs found</DropdownMenuItem>
            ) : (
              agents.map(a => (
                <DropdownMenuItem key={a.id} onClick={onOpenSettings}>
                  <Dot on={a.connected} />
                  <span className="min-w-0 flex-1 truncate">{a.label}</span>
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {a.connected ? 'Connected' : a.cliFound ? 'Not connected' : 'Not installed'}
                  </span>
                </DropdownMenuItem>
              ))
            )}
          </DropdownMenuGroup>
          <DropdownMenuSeparator />
          <DropdownMenuItem onClick={onOpenSettings}>
            <TerminalIcon className="size-3.5 shrink-0" />
            Connect an agent CLI
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      <DropdownMenu onOpenChange={o => o && load()}>
        <DropdownMenuTrigger render={trigger('IDEs', captureOn.length, CAPTURE_SOURCES.length)} />
        <DropdownMenuContent align="start" className="w-64">
          <DropdownMenuGroup>
            <DropdownMenuLabel>Captured for prompts</DropdownMenuLabel>
            {CAPTURE_SOURCES.map(key => {
              const on = sources?.[key] !== false;
              return (
                <DropdownMenuItem
                  key={key}
                  onClick={e => {
                    e.preventDefault();
                    void toggleSource(key, !on);
                  }}
                >
                  <Dot on={on} />
                  <span className="min-w-0 flex-1 truncate">{sourceMeta(key).label}</span>
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {on ? 'On' : 'Off'}
                  </span>
                </DropdownMenuItem>
              );
            })}
          </DropdownMenuGroup>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  );
}
