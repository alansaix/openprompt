import { useEffect, useState } from 'react';
import { DownloadIcon, XIcon } from 'lucide-react';
import { check, type Update } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';

// ponytail: one check per app run, shared across remounts. Re-check needs a restart.
let pending: Promise<Update | null> | undefined;
const checkOnce = () => (pending ??= check().catch(() => null));

/**
 * Floating card in the sidebar footer, shown only when a newer version exists.
 * The check runs after mount so it never blocks startup, and nothing is
 * downloaded until the user clicks Install.
 */
export function UpdateCard() {
  const [update, setUpdate] = useState<Update | null>(null);
  const [dismissed, setDismissed] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    // Silent on failure: an offline launch shouldn't nag.
    void checkOnce().then(u => {
      if (alive) setUpdate(u);
    });
    return () => {
      alive = false;
    };
  }, []);

  if (!update || dismissed) return null;

  const install = async () => {
    setBusy(true);
    try {
      await update.downloadAndInstall();
      await relaunch();
    } catch (e) {
      toast.error(String(e));
      setBusy(false);
    }
  };

  return (
    <div className="absolute right-3 bottom-3 left-3 z-30 rounded-lg border bg-card p-3 shadow-lg">
      <div className="flex items-start gap-2">
        <DownloadIcon className="mt-0.5 size-4 shrink-0 text-primary" />
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-medium">Update {update.version} available</p>
          {update.body ? (
            <p className="mt-0.5 line-clamp-3 text-xs whitespace-pre-line text-muted-foreground">
              {update.body.trim()}
            </p>
          ) : null}
        </div>
        <Button
          variant="ghost"
          size="icon"
          className="-mt-1 -mr-1 size-6 shrink-0"
          aria-label="Dismiss update"
          disabled={busy}
          onClick={() => setDismissed(true)}
        >
          <XIcon className="size-3.5" />
        </Button>
      </div>
      <Button size="sm" className="mt-3 w-full" disabled={busy} onClick={() => void install()}>
        {busy ? 'Downloading...' : 'Download and install'}
      </Button>
    </div>
  );
}
