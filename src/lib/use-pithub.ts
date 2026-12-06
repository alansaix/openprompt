import { useCallback, useEffect, useState } from 'react';
import { toast } from 'sonner';
import {
  cancelPithubConnect,
  connectPithub,
  disconnectPithub,
  pithubStatus,
  type PithubStatus,
} from '@/store';

/**
 * The Pithub sign-in, shared by onboarding, Settings → Hub connection and the
 * Batches pane so all three behave the same. `onConnected` runs after a sign-in.
 */
export function usePithubConnect(onConnected?: (status: PithubStatus) => void) {
  const [status, setStatus] = useState<PithubStatus | null>(null);
  const [connecting, setConnecting] = useState(false);

  const reload = useCallback(() => {
    pithubStatus()
      .then(setStatus)
      .catch(() => setStatus(null));
  }, []);
  useEffect(reload, [reload]);

  const connect = async () => {
    if (connecting) return;
    setConnecting(true);
    try {
      const next = await connectPithub();
      setStatus(next);
      toast('OpenPrompt web connected', {
        description: 'Push a project from its Batches pane to see it on OpenPrompt web.',
      });
      onConnected?.(next);
    } catch (e) {
      // a sign-in the user backed out of is not an error
      if (!String(e).toLowerCase().includes('cancelled')) toast.error(String(e));
    } finally {
      setConnecting(false);
    }
  };

  const cancel = () => void cancelPithubConnect().catch(() => {});

  const disconnect = async () => {
    try {
      setStatus(await disconnectPithub());
    } catch (e) {
      toast.error(String(e));
    }
  };

  return {
    status,
    connected: status?.connected === true,
    connecting,
    connect,
    cancel,
    disconnect,
    reload,
  };
}
