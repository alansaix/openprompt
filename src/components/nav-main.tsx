import * as React from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  SidebarGroup,
  SidebarGroupContent,
  SidebarMenu,
  SidebarMenuItem,
} from '@/components/ui/sidebar';
import { CirclePlusIcon, GitBranchIcon, Loader2Icon, PlusIcon, XIcon } from 'lucide-react';
import { githubClone, githubStatus, type GitHubStatus } from '@/store';

/** Keep in sync with create_project max in src-tauri/src/commands.rs */
export const MAX_PROJECT_NAME_LEN = 40;
export const MAX_PROJECT_FOLDERS = 5;

/**
 * A project is a name plus the folders it owns. The folders aren't optional —
 * they are how a prompt typed in an IDE finds its project.
 */
export function NavMain({ onCreate }: { onCreate: (name: string, folders: string[]) => void }) {
  const [openDialog, setOpenDialog] = React.useState(false);
  const [name, setName] = React.useState('');
  const [folders, setFolders] = React.useState<string[]>([]);
  // clone-from-GitHub: a second way to get a folder into the list
  const [showClone, setShowClone] = React.useState(false);
  const [repo, setRepo] = React.useState('');
  const [cloning, setCloning] = React.useState(false);
  const [cloneError, setCloneError] = React.useState('');
  const [gh, setGh] = React.useState<GitHubStatus | null>(null);

  React.useEffect(() => {
    if (!openDialog) return;
    githubStatus()
      .then(setGh)
      .catch(() => setGh(null));
  }, [openDialog]);

  const reset = () => {
    setName('');
    setFolders([]);
    setShowClone(false);
    setRepo('');
    setCloneError('');
  };

  const close = () => {
    reset();
    setOpenDialog(false);
  };

  const pick = async () => {
    if (folders.length >= MAX_PROJECT_FOLDERS) return;
    const picked = await open({ directory: true, multiple: true, title: 'Select Folder(s)' });
    if (!picked) return;
    const list = Array.isArray(picked) ? picked : [picked];
    setFolders(f => {
      const room = MAX_PROJECT_FOLDERS - f.length;
      return [...f, ...list.filter(p => !f.includes(p)).slice(0, room)];
    });
  };

  /** Pick where the clone should live, clone there, and attach the result as
   *  a project folder — the same shape `pick` produces, just sourced from
   *  GitHub. The backend uses the connected token, so private repos work. */
  const clone = async () => {
    const r = repo.trim();
    if (!r || cloning || folders.length >= MAX_PROJECT_FOLDERS) return;
    const dest = await open({ directory: true, multiple: false, title: 'Clone into folder' });
    if (!dest || Array.isArray(dest)) return;
    setCloning(true);
    setCloneError('');
    try {
      const cloned = await githubClone(r, dest);
      setFolders(f =>
        f.includes(cloned.path) || f.length >= MAX_PROJECT_FOLDERS ? f : [...f, cloned.path]
      );
      // a fresh dialog gets the repo name as the project name; typed names win
      setName(n => n.trim() || cloned.name.slice(0, MAX_PROJECT_NAME_LEN));
      setRepo('');
      setShowClone(false);
    } catch (e) {
      setCloneError(String(e));
    } finally {
      setCloning(false);
    }
  };

  const canCreate =
    name.trim().length > 0 && name.trim().length <= MAX_PROJECT_NAME_LEN && folders.length > 0;

  const create = () => {
    if (!canCreate) return;
    onCreate(name.trim(), folders);
    reset();
    setOpenDialog(false);
  };

  return (
    <SidebarGroup>
      <SidebarGroupContent>
        <SidebarMenu>
          <SidebarMenuItem>
            <Button className="h-10 w-full justify-start" onClick={() => setOpenDialog(true)}>
              <CirclePlusIcon />
              Create project
            </Button>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarGroupContent>

      <AlertDialog
        open={openDialog}
        onOpenChange={next => {
          // AlertDialog already ignores outside clicks; also block Escape so
          // only the explicit close / Cancel / Create actions dismiss it.
          if (next) setOpenDialog(true);
        }}
      >
        <AlertDialogContent className="gap-5 sm:!max-w-md">
          <AlertDialogHeader className="relative w-full place-items-start text-left">
            <AlertDialogTitle className="pr-8 text-lg font-semibold">
              Create Project
            </AlertDialogTitle>
            <button
              type="button"
              className="absolute top-0 right-0 rounded-md p-1 text-muted-foreground hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
              aria-label="Close"
              disabled={cloning}
              onClick={close}
            >
              <XIcon className="size-4" />
            </button>
          </AlertDialogHeader>

          <div className="flex w-full flex-col gap-4 text-left">
            <div className="space-y-2">
              <label htmlFor="new-project-name" className="text-sm text-muted-foreground">
                Project Name
              </label>
              <Input
                id="new-project-name"
                className="h-9"
                autoFocus
                placeholder="e.g. OpenPrompt"
                value={name}
                maxLength={MAX_PROJECT_NAME_LEN}
                onChange={e => setName(e.target.value.slice(0, MAX_PROJECT_NAME_LEN))}
                onKeyDown={e => {
                  if (e.key === 'Enter' && canCreate) create();
                }}
              />
            </div>

            <div className="space-y-2">
              <p className="text-sm text-muted-foreground">
                Select Folder(s){' '}
                <span className="tabular-nums">
                  ({folders.length}/{MAX_PROJECT_FOLDERS})
                </span>
              </p>
              <div className="grid grid-cols-2 gap-2">
                <button
                  type="button"
                  onClick={pick}
                  disabled={folders.length >= MAX_PROJECT_FOLDERS || cloning}
                  className="flex h-9 items-center justify-center gap-2 rounded-lg bg-muted text-sm font-medium text-foreground transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-50"
                >
                  <PlusIcon className="size-4" />
                  Add Folder
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setShowClone(s => !s);
                    setCloneError('');
                  }}
                  disabled={folders.length >= MAX_PROJECT_FOLDERS || cloning}
                  className="flex h-9 items-center justify-center gap-2 rounded-lg bg-muted text-sm font-medium text-foreground transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-50"
                >
                  <GitBranchIcon className="size-4" />
                  Clone from GitHub
                </button>
              </div>
              {showClone && (
                <div className="space-y-2 rounded-lg border bg-muted/40 p-3">
                  <Input
                    className="h-9"
                    placeholder="owner/repo or https://github.com/owner/repo"
                    value={repo}
                    disabled={cloning}
                    onChange={e => setRepo(e.target.value)}
                    onKeyDown={e => {
                      if (e.key === 'Enter') void clone();
                    }}
                  />
                  <button
                    type="button"
                    onClick={() => void clone()}
                    disabled={!repo.trim() || cloning}
                    className="flex h-9 w-full items-center justify-center gap-2 rounded-lg bg-primary text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                  >
                    {cloning ? (
                      <>
                        <Loader2Icon className="size-4 animate-spin" />
                        Cloning…
                      </>
                    ) : (
                      'Choose folder & clone'
                    )}
                  </button>
                  {cloneError && <p className="text-sm text-destructive">{cloneError}</p>}
                  <p className="text-xs text-muted-foreground">
                    {gh?.connected
                      ? `Cloning as @${gh.login} — private repositories work.`
                      : 'Public repositories only — connect GitHub in Settings for private ones.'}
                  </p>
                </div>
              )}
              {folders.length > 0 && (
                <ul className="flex max-h-40 flex-col gap-1 overflow-y-auto">
                  {folders.map(f => (
                    <li
                      key={f}
                      className="flex h-9 items-center gap-2 rounded-lg border bg-muted/40 px-3 text-sm"
                    >
                      <span className="truncate" title={f}>
                        {f}
                      </span>
                      <button
                        type="button"
                        className="ml-auto shrink-0 text-muted-foreground hover:text-foreground"
                        title="Remove"
                        onClick={() => setFolders(list => list.filter(x => x !== f))}
                      >
                        <XIcon className="size-3.5" />
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>

          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={cloning} onClick={close}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction className="h-9" disabled={!canCreate || cloning} onClick={create}>
              Create
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SidebarGroup>
  );
}
