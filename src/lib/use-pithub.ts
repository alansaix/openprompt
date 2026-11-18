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
  const [url, setUrl] = useState('');
  const [connecting, setConnecting] = useState(false);

  const reload = useCallback(() => {
    pithubStatus()
      .then(next => {
        setStatus(next);
        setUrl(typed => typed || next.url);
      })
      .catch(() => setStatus(null));
  }, []);
  useEffect(reload, [reload]);

  const connect = async () => {
    if (connecting || !url.trim()) return;
    setConnecting(true);
    try {
      const next = await connectPithub(url);
      setStatus(next);
      toast('Pit connected', {
        description: 'Push a project from its Batches pane to show it on OpenPrompt.',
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
    url,
    setUrl,
    connecting,
    connect,
    cancel,
    disconnect,
    reload,
  };
}
