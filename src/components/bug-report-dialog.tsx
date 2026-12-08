import * as React from 'react';
import { getVersion } from '@tauri-apps/api/app';
import { toast } from 'sonner';

import { BUG_REPORT_EMAIL } from '@/app-config';
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { openUrl, pithubStatus, reportBug } from '@/store';

const textarea =
  'block w-full resize-none rounded-lg border border-input bg-transparent px-2.5 py-2 text-sm leading-relaxed outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

/** The report as a mail to `to`, for when the site can't take it. */
async function mailto(to: string, summary: string, details: string) {
  const version = await getVersion().catch(() => '');
  const subject = `Bug (desktop): ${summary}`;
  const body = `${details}\n\n- OpenPrompt ${version}, ${navigator.platform}`.trim();
  return `mailto:${to}?subject=${encodeURIComponent(subject)}&body=${encodeURIComponent(body)}`;
}

/**
 * The sidebar's bug report. It goes to the team through the site
 * (`report_bug`, a POST to the site's `/api/bug-report`: docs/api-contract.md),
 * with the app's version and platform. When the site can't take it, it can go
 * as a mail to `BUG_REPORT_EMAIL` (app-config.ts) instead, if one is set.
 */
export function BugReportDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const [summary, setSummary] = React.useState('');
  const [details, setDetails] = React.useState('');
  const [email, setEmail] = React.useState('');
  const [sending, setSending] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  /** The send failed, not the form: offer the mail instead. */
  const [failed, setFailed] = React.useState(false);
  /** Where that mail goes; unset, none is offered. */
  const mailTo = BUG_REPORT_EMAIL;

  // The Pithub sign-in's address, as a start; the person can change or clear it.
  React.useEffect(() => {
    if (!open) return;
    setError(null);
    setFailed(false);
    let live = true;
    pithubStatus()
      .then(s => live && s.email && setEmail(e => e || s.email || ''))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [open]);

  const send = async () => {
    setFailed(false);
    if (!summary.trim()) {
      setError('Say in a few words what went wrong.');
      return;
    }
    setSending(true);
    setError(null);
    try {
      await reportBug(summary, details, email);
      toast('Thanks. The report is with the OpenPrompt team.');
      setSummary('');
      setDetails('');
      onOpenChange(false);
    } catch (e) {
      setError(String(e));
      setFailed(true);
    } finally {
      setSending(false);
    }
  };

  return (
    <AlertDialog open={open} onOpenChange={next => !sending && onOpenChange(next)}>
      <AlertDialogContent className="data-[size=default]:sm:max-w-md">
        <form
          className="grid gap-4"
          onSubmit={e => {
            e.preventDefault();
            void send();
          }}
        >
          <AlertDialogHeader>
            <AlertDialogTitle>Report a bug</AlertDialogTitle>
            <AlertDialogDescription>
              Tell the OpenPrompt team what went wrong. The app&apos;s version and platform go with
              it.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <div className="grid gap-1.5">
            <Label htmlFor="bug-summary">What went wrong</Label>
            <Input
              id="bug-summary"
              autoFocus
              maxLength={150}
              placeholder="Prompts from Cursor stopped showing"
              value={summary}
              onChange={e => setSummary(e.target.value)}
            />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="bug-details">Details</Label>
            <textarea
              id="bug-details"
              rows={5}
              maxLength={5000}
              className={textarea}
              placeholder="What you did, what you expected, and what happened instead."
              value={details}
              onChange={e => setDetails(e.target.value)}
            />
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="bug-email">
              Your email <span className="font-normal text-muted-foreground">(for a reply)</span>
            </Label>
            <Input
              id="bug-email"
              type="email"
              value={email}
              onChange={e => setEmail(e.target.value)}
            />
          </div>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
              {failed && mailTo && (
                <>
                  {' '}
                  <button
                    type="button"
                    className="underline underline-offset-3 hover:text-foreground"
                    onClick={() =>
                      void mailto(mailTo, summary.trim(), details.trim()).then(openUrl)
                    }
                  >
                    Email it instead
                  </button>
                </>
              )}
            </p>
          )}
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={sending}>
              Cancel
            </AlertDialogCancel>
            <Button type="submit" className="h-9" disabled={sending}>
              {sending ? 'Sending…' : 'Send report'}
            </Button>
          </AlertDialogFooter>
        </form>
      </AlertDialogContent>
    </AlertDialog>
  );
}
