import { useState, type ReactNode } from 'react';
import { toast } from 'sonner';
import { Trash2Icon } from 'lucide-react';

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { sourceMeta } from '@/components/workspace/shared';
import {
  SettingsRow,
  SettingsSection,
  settingsBodyTextClass,
  settingsDangerButtonClass,
} from '@/components/workspace/shared';
import { deletePithubAccount, finishUninstall, uninstallApp, type UninstallFailure } from '@/store';

/** A step that can't be undone, confirmed by typing `word`. */
function ConfirmByTyping({
  open,
  onOpenChange,
  title,
  description,
  children,
  word,
  action,
  busy,
  onConfirm,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  children: ReactNode;
  word: string;
  action: string;
  busy: boolean;
  onConfirm: () => void;
}) {
  const [typed, setTyped] = useState('');
  const ready = typed.trim().toLowerCase() === word.toLowerCase();
  return (
    <AlertDialog
      open={open}
      onOpenChange={next => {
        if (busy) return;
        onOpenChange(next);
        setTyped('');
      }}
    >
      <AlertDialogContent className="sm:!max-w-lg">
        <AlertDialogHeader className="place-items-start text-left">
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        <div className="space-y-3 text-sm">{children}</div>
        <Input
          value={typed}
          disabled={busy}
          placeholder={word}
          aria-label={`Type ${word} to confirm`}
          onChange={e => setTyped(e.target.value)}
          onKeyDown={e => {
            if (e.key === 'Enter' && ready && !busy) onConfirm();
          }}
        />
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>Cancel</AlertDialogCancel>
          <AlertDialogAction variant="destructive" disabled={!ready || busy} onClick={onConfirm}>
            {busy ? 'Working…' : action}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

function FailureList({ failed }: { failed: UninstallFailure[] }) {
  return (
    <ul className="list-disc space-y-1 pl-5 text-sm">
      {failed.map(f => (
        <li key={f.what}>
          <span className="font-medium">{f.what}</span>: {f.error}
        </li>
      ))}
    </ul>
  );
}

/** Settings → App: take OpenPrompt and everything it set up off this computer (uninstall.rs). */
export function UninstallCard() {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<UninstallFailure[] | null>(null);

  const run = async () => {
    setBusy(true);
    try {
      const out = await uninstallApp();
      if (out.failed.length) {
        // Nothing to come back to, but say what is left before quitting.
        setFailed(out.failed);
        setOpen(false);
        setBusy(false);
        return;
      }
      toast('OpenPrompt is uninstalled. Quitting…');
      setTimeout(() => void finishUninstall(), 1200);
    } catch (e) {
      toast.error(String(e));
      setBusy(false);
    }
  };

  return (
    <SettingsSection title="Danger zone" tone="danger" flush>
      {failed ? (
        <div className="space-y-3 p-4">
          <p className={settingsBodyTextClass}>
            Everything else is removed. These are left; remove them yourself.
          </p>
          <FailureList failed={failed} />
          <Button
            size="sm"
            variant="outline"
            className={settingsDangerButtonClass}
            onClick={() => void finishUninstall()}
          >
            Quit OpenPrompt
          </Button>
        </div>
      ) : (
        <SettingsRow
          label="Uninstall OpenPrompt"
          description="Removes the app, your local data, and its setup in every agent."
        >
          <Button
            size="sm"
            variant="outline"
            className={settingsDangerButtonClass}
            onClick={() => setOpen(true)}
          >
            <Trash2Icon />
            Uninstall
          </Button>
        </SettingsRow>
      )}
      <ConfirmByTyping
        open={open}
        onOpenChange={setOpen}
        title="Uninstall OpenPrompt?"
        description="This can't be undone. Type uninstall to confirm."
        word="uninstall"
        action="Uninstall"
        busy={busy}
        onConfirm={() => void run()}
      >
        <p>From this computer, it removes:</p>
        <ul className="list-disc space-y-1 pl-5">
          <li>
            Your prompt history, settings and saved sign-ins (<code>~/.openprompt</code>), and the
            Keychain key that protects them
          </li>
          <li>
            The OpenPrompt MCP server and its instructions in Claude Code, Codex,{' '}
            {sourceMeta('cursor').label}, VS Code, Antigravity and the Copilot CLI
          </li>
          <li>The Claude Code hooks, the login item, and OpenPrompt's files in your projects</li>
          <li>The OpenPrompt app itself</li>
        </ul>
        <p className="text-muted-foreground">
          Your OpenPrompt web account and what Pit pushed there stay. To delete them too, use Delete
          account in Settings → Connections first.
        </p>
      </ConfirmByTyping>
    </SettingsSection>
  );
}

/** Settings → Connections: delete the Pithub account, there and here (uninstall.rs `delete_account`). */
export function DeleteAccountButton({ email }: { email: string | null }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const word = email || 'delete';

  const run = async () => {
    setBusy(true);
    try {
      const out = await deletePithubAccount();
      // The app wipes this computer and restarts itself.
      toast('Your account is deleted. Restarting…', {
        description: out.failed.length
          ? `Not removed here: ${out.failed.map(f => f.what).join(', ')}`
          : `${out.rows} synced items removed.`,
      });
    } catch (e) {
      toast.error(String(e));
      setBusy(false);
    }
  };

  return (
    <>
      <Button
        size="sm"
        variant="outline"
        className={settingsDangerButtonClass}
        onClick={() => setOpen(true)}
      >
        <Trash2Icon />
        Delete
      </Button>
      <ConfirmByTyping
        open={open}
        onOpenChange={setOpen}
        title="Delete your account?"
        description={`This can't be undone. Type ${word} to confirm.`}
        word={word}
        action="Delete account"
        busy={busy}
        onConfirm={() => void run()}
      >
        <p>It deletes, for good:</p>
        <ul className="list-disc space-y-1 pl-5">
          <li>Everything Pit pushed to OpenPrompt web, from every device</li>
          <li>The teams you own. Their members lose the projects shared through them</li>
          <li>Your sign-in, and your place in other people's teams</li>
          <li>What OpenPrompt keeps on this computer. The app then restarts, signed out</li>
        </ul>
      </ConfirmByTyping>
    </>
  );
}
