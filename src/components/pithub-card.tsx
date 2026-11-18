import { useCallback, useEffect, useState } from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import { toast } from 'sonner';
import { ExternalLinkIcon } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  SettingsSection,
  settingsBodyTextClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import { fmtAgo } from '@/lib/usage';
import { PIT_FULL_NAME } from '@/lib/legal';
import { usePithubConnect } from '@/lib/use-pithub';
import {
  openUrl,
  pithubAccount,
  restoreFromPithub,
  type AccountProject,
  type PithubAccount,
} from '@/store';

/** The Pithub mark: the panda the Pithub site uses (`pit` repo, `public/logo.png`). */
export function PithubMark({ className }: { className?: string }) {
  return <img src="/pithub.png" alt="" aria-hidden className={className ?? 'size-4 shrink-0'} />;
}

/**
 * The address field and Connect button, shared by Settings, onboarding and the
 * Batches pane. `pithub` is a `usePithubConnect()`.
 */
export function PithubConnectForm({
  pithub,
  className,
}: {
  pithub: ReturnType<typeof usePithubConnect>;
  className?: string;
}) {
  const { url, setUrl, connecting, connect, cancel } = pithub;
  return (
    <div className={className ?? 'space-y-2'}>
      <Label htmlFor="pithub-url" className={settingsFieldLabelClass}>
        OpenPrompt address
      </Label>
      <div className="flex flex-wrap items-center gap-2">
        <Input
          id="pithub-url"
          className="max-w-xs"
          value={url}
          disabled={connecting}
          placeholder="https://"
          onChange={e => setUrl(e.target.value)}
          onKeyDown={e => {
            if (e.key === 'Enter') void connect();
          }}
        />
        {connecting ? (
          <Button variant="outline" size="sm" onClick={cancel}>
            Cancel
          </Button>
        ) : (
          <Button size="sm" disabled={!url.trim()} onClick={() => void connect()}>
            Connect
          </Button>
        )}
        {connecting && (
          <span className="text-sm text-muted-foreground">
            Waiting for you to sign in in the browser…
          </span>
        )}
      </div>
    </div>
  );
}

/**
 * Settings → Hub connection: the connection to Pithub. Connecting sends nothing: a
 * project goes there when it is pushed from its Batches pane, and the card
 * says so before the button.
 */
export function PithubCard() {
  const pithub = usePithubConnect();
  const { status, connected } = pithub;
  const [account, setAccount] = useState<PithubAccount | null>(null);
  const [bringing, setBringing] = useState<string | null>(null);

  const loadAccount = useCallback(() => {
    pithubAccount()
      .then(setAccount)
      .catch(() => setAccount(null));
  }, []);
  useEffect(() => {
    if (connected) loadAccount();
    else setAccount(null);
  }, [connected, loadAccount]);

  /** Clone what the project lacks here, make it, and copy its earlier prompts. */
  const bring = async (project: AccountProject) => {
    const toClone = project.repos.some(r => !r.folder && r.remote.startsWith('github.com/'));
    const dir = toClone
      ? await open({ directory: true, title: `Folder to clone "${project.name}" into` })
      : '';
    if (typeof dir !== 'string') return;
    setBringing(project.uid);
    try {
      const done = await restoreFromPithub(project.uid, dir);
      toast(`"${project.name}" is on this device`, {
        description: [
          done.cloned.length ? `${done.cloned.length} cloned` : '',
          `${done.prompts} earlier prompts copied`,
          done.skipped.length ? `not on GitHub: ${done.skipped.join(', ')}` : '',
        ]
          .filter(Boolean)
          .join(' · '),
      });
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBringing(null);
      loadAccount();
    }
  };

  // on the account, and not all of it here
  const elsewhere = (account?.projects ?? []).filter(
    p => !p.localId || p.repos.some(r => !r.folder)
  );

  const line = !status?.connected
    ? ''
    : status.lastError
      ? `Last try failed: ${status.lastError}`
      : status.syncing
        ? 'Sending…'
        : status.lastSyncAt
          ? `Last push sent ${fmtAgo(status.lastSyncAt, Date.now())}.`
          : 'Nothing sent yet.';

  return (
    <SettingsSection
      title={PIT_FULL_NAME}
      description="Push what a project asked for, and use Enhance."
    >
      <div className="space-y-4">
        {status?.connected ? (
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="ghost" size="sm" onClick={() => void openUrl(status.url)}>
              <ExternalLinkIcon />
              Open OpenPrompt
            </Button>
            <Button variant="ghost" size="sm" onClick={() => void pithub.disconnect()}>
              Disconnect
            </Button>
            <span
              className={
                status.lastError ? 'text-sm text-destructive' : 'text-sm text-muted-foreground'
              }
            >
              {[status.email, line].filter(Boolean).join(' · ')}
            </span>
          </div>
        ) : (
          <PithubConnectForm pithub={pithub} />
        )}
        {connected && elsewhere.length > 0 && (
          <div className="space-y-2">
            <p className={settingsFieldLabelClass}>On your account, not all on this device</p>
            <ul className="divide-y rounded-md border">
              {elsewhere.map(project => {
                const missing = project.repos.filter(r => !r.folder);
                return (
                  <li key={project.uid} className="flex flex-wrap items-center gap-3 px-3 py-2">
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-sm font-medium">{project.name}</p>
                      <p className="text-sm text-muted-foreground">
                        {[
                          `${project.prompts} prompts`,
                          missing.length
                            ? `to clone: ${missing.map(r => r.name || r.remote).join(', ')}`
                            : 'its repositories are here',
                        ].join(' · ')}
                      </p>
                    </div>
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={bringing !== null}
                      onClick={() => void bring(project)}
                    >
                      {bringing === project.uid ? 'Bringing…' : 'Bring here'}
                    </Button>
                  </li>
                );
              })}
            </ul>
            {account?.github === false && (
              <p className={settingsBodyTextClass}>
                Connect GitHub in Settings first: private repositories are cloned with it.
              </p>
            )}
          </div>
        )}
      </div>
    </SettingsSection>
  );
}
