import { useEffect, useState } from 'react';
import { toast } from 'sonner';
import {
  githubConnect,
  githubDeviceAuthorize,
  githubDevicePoll,
  githubDisconnect,
  githubStatus,
  openUrl,
  type GitHubDevice,
  type GitHubStatus,
} from '@/store';

/**
 * The GitHub sign-in flow, shared by Settings and the onboarding step so both
 * behave identically.
 *
 * Browser sign-in is GitHub's device flow: we ask for a code, send the user to
 * github.com to approve it, then poll until they do. The poll interval is
 * GitHub's to decide — it tells us to back off when we ask too often — so the
 * next tick is always scheduled from the interval in its reply.
 */
export function useGithubConnect() {
  const [status, setStatus] = useState<GitHubStatus | null>(null);
  const [device, setDevice] = useState<GitHubDevice | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    githubStatus()
      .then(setStatus)
      .catch(() => setStatus({ connected: false }));
  }, []);

  useEffect(() => {
    if (!device) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    const deadline = Date.now() + device.expiresIn * 1000;
    const tick = async () => {
      if (!live) return;
      if (Date.now() > deadline) {
        setDevice(null);
        setBusy(false);
        toast.error('The GitHub code expired — start again.');
        return;
      }
      try {
        const r = await githubDevicePoll(device.deviceCode);
        if (!live) return;
        if (r.status === 'connected' && r.github) {
          setDevice(null);
          setBusy(false);
          setStatus(r.github);
          toast(`Connected as ${r.github.login ?? 'GitHub'}`);
          return;
        }
        timer = setTimeout(tick, (r.interval ?? device.interval) * 1000);
      } catch (e) {
        if (!live) return;
        setDevice(null);
        setBusy(false);
        toast.error(String(e));
      }
    };
    timer = setTimeout(tick, device.interval * 1000);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [device]);

  const startOauth = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const d = await githubDeviceAuthorize();
      setDevice(d);
      await navigator.clipboard.writeText(d.userCode).catch(() => {});
      await openUrl(d.verificationUri);
      toast.message('Approve OpenPrompt in your browser', {
        description: `Enter the code ${d.userCode} — it's already on your clipboard.`,
      });
    } catch (e) {
      setBusy(false);
      toast.error(String(e));
    }
  };

  const cancelOauth = () => {
    setDevice(null);
    setBusy(false);
  };

  const connectToken = async (token: string) => {
    if (busy) return false;
    setBusy(true);
    try {
      const next = await githubConnect(token);
      setStatus(next);
      toast(`Connected as ${next.login ?? 'GitHub'}`);
      return true;
    } catch (e) {
      toast.error(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const disconnect = async () => {
    if (busy) return;
    setBusy(true);
    try {
      setStatus(await githubDisconnect());
      toast('GitHub disconnected');
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  return { status, device, busy, startOauth, cancelOauth, connectToken, disconnect };
}
