import * as React from 'react';
import { listen } from '@tauri-apps/api/event';

import {
  AGENT_HEALTH_EVENT,
  AGENT_STATUS_CHANGED,
  agentStatus,
  cachedAgentStatus,
  type AgentStatus,
} from '@/store';

/**
 * Agent status for a view that lists agents: the last known answer at once,
 * then kept current.
 *
 * Every screen used to start from nothing and wait for its own scan, so coming
 * back to one showed no agents until the machine had been asked all over again.
 * This renders what was last known on the first frame, refreshes behind it, and
 * follows every later answer - a Connect on another screen, or a background
 * probe that found something new.
 */
export function useAgentStatus(): AgentStatus | null {
  const [status, setStatus] = React.useState<AgentStatus | null>(cachedAgentStatus);

  React.useEffect(() => {
    const onStatus = (e: Event) => setStatus((e as CustomEvent<AgentStatus>).detail);
    window.addEventListener(AGENT_STATUS_CHANGED, onStatus);
    const refresh = () => void agentStatus().catch(() => {});
    const unlisten = listen(AGENT_HEALTH_EVENT, refresh);
    refresh();
    return () => {
      window.removeEventListener(AGENT_STATUS_CHANGED, onStatus);
      void unlisten.then(f => f());
    };
  }, []);

  return status;
}
