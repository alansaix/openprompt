import { useState } from 'react';
import { RotateCcwIcon } from 'lucide-react';
import { toast } from 'sonner';

import { useConfirm } from '@/components/confirm-dialog';
import { Button } from '@/components/ui/button';
import { SettingsRow, SettingsSection } from '@/components/workspace/shared';
import { fmtMoment } from '@/lib/usage';
import { cn } from '@/lib/utils';
import { resetUsage, type Project } from '@/store';

/**
 * Settings → App: start a project's usage over, so its Usage tab counts from
 * now (`usage_reset`). One row per project, with when its count began.
 */
export function ResetUsageCard({ projects }: { projects: Project[] }) {
  const [confirmDialog, confirm] = useConfirm();
  /** Resets made here, before the store reads them back. */
  const [resetAt, setResetAt] = useState<Record<string, number>>({});
  const [busy, setBusy] = useState<string | null>(null);

  const reset = (p: Project) =>
    confirm({
      title: `Reset usage for ${p.name}?`,
      description:
        'Its Usage tab counts from now. Its prompts, batches and code changes stay, and so do the numbers on OpenPrompt web. This cannot be undone.',
      action: 'Reset usage',
      onConfirm: () => {
        setBusy(p.id);
        resetUsage(p.id)
          .then(r => {
            setResetAt(m => ({ ...m, [p.id]: r.countedFrom }));
            toast(`Usage reset for ${p.name}`);
          })
          .catch(e => toast.error(String(e)))
          .finally(() => setBusy(null));
      },
    });

  return (
    <SettingsSection
      title="Usage"
      description="Start a project's usage count over. Its prompts, batches and code changes stay."
      flush
    >
      {projects.length === 0 ? (
        <p className="px-4 py-3 text-sm text-muted-foreground">No projects yet.</p>
      ) : (
        // A long list scrolls inside the card instead of pushing the Danger zone away.
        <div className={cn('divide-y', projects.length > 6 && 'max-h-96 overflow-y-auto')}>
          {projects.map(p => {
            const at = resetAt[p.id] ?? p.usageResetAt;
            return (
              <SettingsRow
                key={p.id}
                label={
                  <span className="min-w-0 truncate" title={p.name}>
                    {p.name}
                  </span>
                }
                description={at ? `Counting since ${fmtMoment(at)}` : 'Counting from the start'}
              >
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy === p.id}
                  onClick={() => reset(p)}
                >
                  <RotateCcwIcon />
                  Reset
                </Button>
              </SettingsRow>
            );
          })}
        </div>
      )}
      {confirmDialog}
    </SettingsSection>
  );
}
