import { useCallback, useEffect, useState } from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import { toast } from 'sonner';
import { ExternalLinkIcon } from 'lucide-react';

import { useConfirm } from '@/components/confirm-dialog';
import { DeleteAccountButton } from '@/components/danger-zone';
import { Button } from '@/components/ui/button';
import {
  SettingsSection,
  settingsBodyTextClass,
  settingsFieldLabelClass,
} from '@/components/workspace/shared';
import { fmtAgo } from '@/lib/usage';
import { WEB_NAME } from '@/lib/legal';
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
 * The Connect button: sign in to OpenPrompt in the browser. Its address is
 * fixed (pithub.rs), so there is nothing to type. `pithub` is a `usePithubConnect()`.
 */
export function PithubConnectForm({
  pithub,
  className,
}: {
  pithub: ReturnType<typeof usePithubConnect>;
  className?: string;
}) {
  const { connecting, connect, cancel } = pithub;
  return (
    <div className={className ?? 'flex flex-wrap items-center gap-3'}>
      {connecting ? (
        <Button variant="outline" size="sm" onClick={cancel}>
          Cancel
        </Button>
      ) : (
        <Button size="sm" onClick={() => void connect()}>
          Connect
        </Button>
      )}
      <span className="text-sm text-muted-foreground">
        {connecting
          ? 'Waiting for you to sign in in the browser…'
          : 'Sign in to OpenPrompt in your browser.'}
      </span>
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
  const [confirmDialog, confirm] = useConfirm();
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
      title={WEB_NAME}
      description="Where Pit pushes your projects' prompts, and what runs Enhance."
    >
      <div className="space-y-4">
        {confirmDialog}
        {status?.connected ? (
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="ghost" size="sm" onClick={() => void openUrl(status.url)}>
              <ExternalLinkIcon />
              Open OpenPrompt web
            </Button>
            <Button
              variant="ghost"
              size="sm"
              onClick={() =>
                confirm({
                  title: `Disconnect from ${WEB_NAME}?`,
                  description: `Pushing, Enhance and team sharing stop on this computer until you connect again. Nothing is deleted, here or on ${WEB_NAME}.`,
                  action: 'Disconnect',
                  onConfirm: () => void pithub.disconnect(),
                })
              }
            >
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
                          project.teamName ? `team ${project.teamName}` : '',
                          missing.length
                            ? `to clone: ${missing.map(r => r.name || r.remote).join(', ')}`
                            : 'its repositories are here',
                        ]
                          .filter(Boolean)
                          .join(' · ')}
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
        {status?.connected && (
          <div className="-mx-4 flex items-center justify-between gap-4 border-t px-4 pt-4">
            <div className="min-w-0">
              <p className="text-sm text-destructive">Delete account</p>
              <p className="mt-0.5 text-sm text-muted-foreground">
                Your account and everything pushed to it, for good.
              </p>
            </div>
            <DeleteAccountButton email={status.email} />
          </div>
        )}
      </div>
    </SettingsSection>
  );
}
