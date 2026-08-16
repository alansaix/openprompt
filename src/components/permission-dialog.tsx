import * as React from 'react';
import { toast } from 'sonner';
import { AlertTriangleIcon, CheckIcon, XIcon } from 'lucide-react';

import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Button } from '@/components/ui/button';
import { PERMISSION_COPY, permissionKey, type PermissionKind } from '@/lib/legal';
import { grantPermission, openUrl, PRIVACY_URL } from '@/store';

/**
 * The one place OpenPrompt asks for permission.
 *
 * It states what is being allowed *before* anything happens, itemises what the
 * grant covers, and says plainly what can go wrong - which is what App Store
 * review looks for, and what a user needs to decide with. Declining is a
 * first-class outcome: the feature does not run, and nothing is recorded.
 *
 * A granted permission is remembered, so this asks once per thing rather than
 * per use, and every grant is revocable in Settings › Permissions.
 */
export function PermissionDialog({
  open,
  kind,
  /** Project or agent id, for the per-project and per-CLI permissions. */
  id,
  /** Names the thing being allowed: a project name, a CLI label. */
  subject,
  onOpenChange,
  onGranted,
}: {
  open: boolean;
  kind: PermissionKind;
  id?: string;
  subject?: string;
  onOpenChange: (open: boolean) => void;
  onGranted: () => void;
}) {
  const [saving, setSaving] = React.useState(false);
  const copy = PERMISSION_COPY[kind];

  const allow = async () => {
    setSaving(true);
    try {
      await grantPermission(permissionKey(kind, id));
      onOpenChange(false);
      onGranted();
    } catch (e) {
      toast.error(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <AlertDialog open={open} onOpenChange={next => !next || onOpenChange(true)}>
      <AlertDialogContent className="grid max-h-[calc(100dvh-2rem)] w-[calc(100vw-1.5rem)] grid-rows-[auto_minmax(0,1fr)_auto] gap-4 overflow-hidden sm:!max-w-lg">
        <AlertDialogHeader className="relative w-full place-items-start text-left">
          <AlertDialogTitle className="pr-8 text-lg font-semibold">{copy.title}</AlertDialogTitle>
          {subject ? <p className="text-sm text-muted-foreground">{subject}</p> : null}
        </AlertDialogHeader>

        <div className="flex min-h-0 flex-col gap-4 overflow-y-auto text-left">
          <p className="text-sm leading-relaxed">{copy.summary}</p>

          <div>
            <p className="text-sm font-medium">This allows OpenPrompt to:</p>
            <ul className="mt-2 space-y-1.5">
              {copy.allows.map(item => (
                <li key={item} className="flex gap-2 text-sm text-muted-foreground">
                  <CheckIcon className="mt-0.5 size-3.5 shrink-0" />
                  <span>{item}</span>
                </li>
              ))}
            </ul>
          </div>

          <div className="rounded-lg border border-amber-500/30 bg-amber-500/5 p-3">
            <p className="flex items-center gap-2 text-sm font-medium">
              <AlertTriangleIcon className="size-3.5 shrink-0" />
              What to know
            </p>
            <ul className="mt-2 space-y-1.5">
              {copy.caveats.map(item => (
                <li key={item} className="text-sm text-muted-foreground">
                  {item}
                </li>
              ))}
            </ul>
          </div>

          <p className="text-sm text-muted-foreground">
            You can take this back at any time in Settings › Permissions.{' '}
            <button
              type="button"
              className="underline underline-offset-4 hover:text-foreground"
              onClick={() => void openUrl(PRIVACY_URL).catch(() => {})}
            >
              Privacy Policy
            </button>
          </p>
        </div>

        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="outline" disabled={saving} onClick={() => onOpenChange(false)}>
            <XIcon className="size-4" />
            Not now
          </Button>
          <Button disabled={saving} onClick={() => void allow()}>
            {saving ? 'Saving…' : copy.action}
          </Button>
        </div>
      </AlertDialogContent>
    </AlertDialog>
  );
}
