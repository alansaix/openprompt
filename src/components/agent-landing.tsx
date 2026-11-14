import { FolderIcon, FolderPlusIcon, GitBranchIcon, PlusIcon, ShuffleIcon } from 'lucide-react';
import { Button } from '@/components/ui/button';

type Route = 'new' | 'existing' | 'clone';

/** The landing with no repository yet: the only move is adding one. A project comes later. */
export function AgentLanding({ onStart }: { onStart: (route?: Route) => void }) {
  const tasks: [Route, string, string, typeof FolderIcon][] = [
    ['existing', 'Work in a folder I already have', 'Any folder - repository or not', FolderIcon],
    ['new', 'Start a new repository', 'git init, with a README and licence', FolderPlusIcon],
    [
      'clone',
      'Clone one from GitHub',
      'Public, or private once GitHub is connected',
      GitBranchIcon,
    ],
  ];

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex w-full max-w-2xl flex-col px-6 py-14 sm:py-20">
        <h1 className="text-3xl font-semibold tracking-tight text-balance sm:text-4xl">
          Let's get something shipped
        </h1>
        <p className="pt-3 text-sm text-muted-foreground text-balance">
          Add a repository and work in it with git. Put it in a project when you want the prompts
          you send about it, in any AI tool, captured beside its history.
        </p>

        {/* The composer shape from the first run: one card, actions along its floor. */}
        <div className="mt-8 rounded-2xl border bg-muted/40 p-4 sm:p-5">
          <p className="px-1 pt-1 pb-6 text-base text-muted-foreground">
            What are you working on today?
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              variant="ghost"
              className="h-8 gap-2 px-2 text-sm font-normal text-muted-foreground hover:text-foreground"
              onClick={() => onStart('existing')}
            >
              <FolderIcon className="size-4 shrink-0" />
              Work in a folder
            </Button>
            <Button
              variant="ghost"
              size="icon"
              className="size-8 text-muted-foreground hover:text-foreground"
              aria-label="Add a repository"
              onClick={() => onStart()}
            >
              <PlusIcon className="size-4" />
            </Button>
            <Button className="ml-auto h-8 px-3.5 text-sm" onClick={() => onStart()}>
              Let's go →
            </Button>
          </div>
        </div>

        <p className="flex items-center gap-2 pt-10 pb-1 text-sm text-muted-foreground">
          <ShuffleIcon className="size-4 shrink-0" />
          Pick a way to start
        </p>
        {tasks.map(([id, label, hint, Icon]) => (
          <button
            key={id}
            type="button"
            onClick={() => onStart(id)}
            className="group flex items-center gap-4 border-b py-4 text-left"
          >
            <span className="flex size-9 shrink-0 items-center justify-center rounded-lg border bg-card text-muted-foreground transition-colors group-hover:text-foreground">
              <Icon className="size-4" />
            </span>
            <span className="flex min-w-0 flex-1 flex-col">
              <span className="truncate text-sm">{label}</span>
              <span className="truncate text-xs text-muted-foreground">{hint}</span>
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}
