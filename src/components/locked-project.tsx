import { LockIcon } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from '@/components/ui/empty';
import { openUrl, type Project } from '@/store';

const DASHBOARD_URL = 'https://openprompt.tech/dashboard';

/**
 * Detail pane for a project over the plan's cap (Git / Agent / settings content).
 * The project sidebar stays usable so the user can switch to an unlocked project.
 */
export function LockedProject({
  project,
  onDelete,
}: {
  project: Project;
  onDelete?: (id: string) => void;
}) {
  return (
    <div className="flex h-full min-h-0 w-full flex-1 items-center justify-center overflow-y-auto p-6">
      <Empty className="max-w-lg border-0">
        <EmptyHeader>
          <div className="mx-auto flex size-11 items-center justify-center rounded-full bg-destructive/10">
            <LockIcon className="size-5 text-destructive" />
          </div>
          <EmptyTitle className="mt-3">{project.name} is locked</EmptyTitle>
          <EmptyDescription className="text-balance">
            This project is over your plan&apos;s project limit, so it isn&apos;t being monitored
            and its index has been cleared. Nothing has been deleted - your prompts and folders are
            untouched, and everything is rebuilt automatically once the project is covered again.
          </EmptyDescription>
        </EmptyHeader>
        <div className="flex flex-wrap items-center justify-center gap-2">
          <Button size="sm" onClick={() => void openUrl(DASHBOARD_URL).catch(() => {})}>
            Upgrade to Pro
          </Button>
          {onDelete && (
            <Button size="sm" variant="outline" onClick={() => onDelete(project.id)}>
              Delete this project
            </Button>
          )}
        </div>
        <p className="text-sm text-muted-foreground text-balance">
          Or delete another project you&apos;re finished with - the oldest projects stay unlocked,
          so freeing a slot brings this one back.
        </p>
      </Empty>
    </div>
  );
}
