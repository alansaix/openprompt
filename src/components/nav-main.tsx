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
import { CirclePlusIcon, PlusIcon, XIcon } from 'lucide-react';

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

  const reset = () => {
    setName('');
    setFolders([]);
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
              className="absolute top-0 right-0 rounded-md p-1 text-muted-foreground hover:bg-muted hover:text-foreground"
              aria-label="Close"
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
              <button
                type="button"
                onClick={pick}
                disabled={folders.length >= MAX_PROJECT_FOLDERS}
                className="flex h-9 w-full items-center justify-center gap-2 rounded-lg bg-muted text-sm font-medium text-foreground transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-50"
              >
                <PlusIcon className="size-4" />
                Add Folder
              </button>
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
            <AlertDialogCancel className="h-9" onClick={close}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction className="h-9" disabled={!canCreate} onClick={create}>
              Create
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SidebarGroup>
  );
}
