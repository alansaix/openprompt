import type { ReactNode } from 'react';
import { FolderIcon, FolderPlusIcon, GitBranchIcon } from 'lucide-react';

type Route = 'new' | 'existing' | 'clone';

/** Full-window start, after setup, when OpenPrompt has no repository and no project. */
export function AgentLanding({
  onStart,
  actions,
}: {
  onStart: (route: Route) => void;
  /** Account controls, kept off the page so the window stays reachable. */
  actions?: ReactNode;
}) {
  const tasks: [Route, string, string, typeof FolderIcon][] = [
    ['new', 'New repository', 'Create one here, with a README and licence', FolderPlusIcon],
    [
      'existing',
      'Folder I already have',
      'Add a repository that is already on this Mac',
      FolderIcon,
    ],
    ['clone', 'Clone from GitHub', 'Public, or private once GitHub is connected', GitBranchIcon],
  ];

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      {actions && (
        <div className="absolute top-3 right-3 z-10 flex items-center gap-2">{actions}</div>
      )}
      <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto px-6 py-16">
        <div className="w-full max-w-md">
          <h1 className="text-3xl font-semibold tracking-tight text-balance">Add a repository</h1>
          <p className="pt-3 text-sm leading-relaxed text-muted-foreground text-balance">
            Start with a repository, then add it to a project.
          </p>
          <div className="mt-8 flex flex-col gap-2">
            {tasks.map(([id, label, hint, Icon]) => (
              <button
                key={id}
                type="button"
                onClick={() => onStart(id)}
                className="group flex items-center gap-4 rounded-xl border bg-card px-4 py-3.5 text-left transition-colors hover:bg-muted/60"
              >
                <span className="flex size-9 shrink-0 items-center justify-center rounded-lg border bg-background text-muted-foreground transition-colors group-hover:text-foreground">
                  <Icon className="size-4" />
                </span>
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="text-sm">{label}</span>
                  <span className="truncate text-xs text-muted-foreground">{hint}</span>
                </span>
              </button>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}
