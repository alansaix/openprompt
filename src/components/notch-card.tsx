import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { GaugeIcon, XIcon } from 'lucide-react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { NOTCH_EVENT, notchState, setNotchConfig, type NotchSnapshot } from '@/store';

// ponytail: dismissed for this run only - every launch asks again, by design.
let dismissedThisRun = false;

/**
 * Sidebar card offering the usage notch while it is switched off. Shown at
 * every launch until the notch is on; the X hides it until the next launch.
 */
export function NotchCard() {
  const [snap, setSnap] = useState<NotchSnapshot | null>(null);
  const [dismissed, setDismissed] = useState(dismissedThisRun);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    notchState()
      .then(s => alive && setSnap(s))
      .catch(() => {});
    // Turned on from Settings or the tray: the card goes without a click here.
    const un = listen<NotchSnapshot>(NOTCH_EVENT, e => setSnap(e.payload));
    return () => {
      alive = false;
      void un.then(f => f());
    };
  }, []);

  if (!snap || snap.config.visible || dismissed) return null;

  const dismiss = () => {
    dismissedThisRun = true;
    setDismissed(true);
  };

  const turnOn = async () => {
    setBusy(true);
    try {
      const config = await setNotchConfig({ ...snap.config, visible: true });
      setSnap({ ...snap, config });
      toast('Notch turned on', { description: 'Change it anytime in Settings.' });
    } catch (e) {
      toast.error(String(e));
      setBusy(false);
    }
  };

  return (
    <div className="rounded-lg border bg-card p-3 shadow-lg">
      <div className="flex items-start gap-2">
        <GaugeIcon className="mt-0.5 size-4 shrink-0 text-primary" />
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium">Turn on the usage notch</p>
          <p className="mt-0.5 text-xs text-muted-foreground">
            Each AI tool's usage and finished runs, on the edge of your screen.
          </p>
        </div>
        <Button
          variant="ghost"
          size="icon"
          className="-mt-1 -mr-1 size-6 shrink-0"
          aria-label="Not now"
          title="Not now"
          disabled={busy}
          onClick={dismiss}
        >
          <XIcon className="size-3.5" />
        </Button>
      </div>
      <Button size="sm" className="mt-3 w-full" disabled={busy} onClick={() => void turnOn()}>
        {busy ? 'Turning on…' : 'Turn on'}
      </Button>
    </div>
  );
}
