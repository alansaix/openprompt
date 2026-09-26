'use client';

import * as React from 'react';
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
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  SidebarGroup,
  SidebarGroupLabel,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  useSidebar,
} from '@/components/ui/sidebar';
import { exportProjectPrompts } from '@/lib/export-prompts';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import {
  PauseIcon,
  PlayIcon,
  DownloadIcon,
  LockIcon,
  MoreHorizontalIcon,
  PencilIcon,
  Settings2Icon,
  Trash2Icon,
} from 'lucide-react';
import { toast } from 'sonner';
import { isActive, isLocked, type Project } from '@/store';
import { Input } from '@/components/ui/input';
import { MAX_PROJECT_NAME_LEN } from '@/components/nav-main';
import { cn } from '@/lib/utils';

const iconBtn =
  'flex size-6 shrink-0 items-center justify-center rounded-md text-sidebar-foreground opacity-40 transition-opacity outline-none hover:bg-sidebar-accent hover:opacity-100 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-sidebar-ring aria-expanded:bg-sidebar-accent aria-expanded:opacity-100 [&_svg]:size-3.5';

export function NavDocuments({
  projects,
  selected,
  onSelect,
  onToggleActive,
  onDelete,
  onRename,
  onOpenContext,
}: {
  projects: Project[];
  selected: string;
  onSelect: (id: string) => void;
  onToggleActive: (id: string, active: boolean) => void;
  onDelete: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onOpenContext: (id: string) => void;
}) {
  const { isMobile } = useSidebar();
  const rules = useTeamRules();
  const [pendingDelete, setPendingDelete] = React.useState<Project | null>(null);
  const [renaming, setRenaming] = React.useState<{
    id: string;
    name: string;
    original: string;
  } | null>(null);
  const renameInputRef = React.useRef<HTMLInputElement>(null);

  React.useEffect(() => {
    if (renaming) renameInputRef.current?.focus();
  }, [renaming?.id]);

  const commitRename = () => {
    if (!renaming) return;
    const next = renaming.name.trim();
    if (next && next !== renaming.original) onRename(renaming.id, next);
    setRenaming(null);
  };

  return (
    <SidebarGroup className="group-data-[collapsible=icon]:hidden">
      <SidebarGroupLabel>Projects</SidebarGroupLabel>
      <SidebarMenu>
        {projects.map(p => (
          <SidebarMenuItem key={p.id}>
            {renaming?.id === p.id ? (
              <Input
                ref={renameInputRef}
                autoFocus
                className="h-10"
                value={renaming.name}
                maxLength={MAX_PROJECT_NAME_LEN}
                onChange={e => setRenaming({ ...renaming, name: e.target.value })}
                onBlur={commitRename}
                onKeyDown={e => {
                  if (e.key === 'Enter') commitRename();
                  if (e.key === 'Escape') setRenaming(null);
                }}
              />
            ) : (
              <>
                <SidebarMenuButton
                  size="lg"
                  className="h-10! pr-24!"
                  isActive={selected === p.id}
                  onClick={() => onSelect(p.id)}
                >
                  <span
                    className={
                      isLocked(p)
                        ? 'size-2 shrink-0 rounded-full bg-destructive'
                        : isActive(p)
                          ? 'size-2 shrink-0 rounded-full bg-emerald-500'
                          : 'size-2 shrink-0 rounded-full border border-muted-foreground/50'
                    }
                    title={
                      isLocked(p)
                        ? 'Locked - over your plan\u2019s project limit'
                        : isActive(p)
                          ? 'Monitoring'
                          : 'Paused'
                    }
                  />
                  <span className={isActive(p) ? 'truncate' : 'truncate text-muted-foreground'}>
                    {p.name}
                  </span>
                  {isLocked(p) && <LockIcon className="ml-1 size-3 shrink-0 text-destructive" />}
                </SidebarMenuButton>
                <div className="absolute top-1/2 right-1 z-10 flex -translate-y-1/2 items-center gap-0.5">
                  <button
                    type="button"
                    className={iconBtn}
                    disabled={isLocked(p) || (isActive(p) && !rules.can('pauseProjects'))}
                    title={
                      isActive(p) && !rules.can('pauseProjects')
                        ? LOCKED_BY_TEAM
                        : isActive(p)
                          ? 'Pause monitoring'
                          : 'Resume monitoring'
                    }
                    onClick={e => {
                      e.stopPropagation();
                      onToggleActive(p.id, !isActive(p));
                    }}
                  >
                    {isActive(p) ? <PauseIcon /> : <PlayIcon />}
                    <span className="sr-only">
                      {isActive(p) ? 'Pause monitoring' : 'Resume monitoring'}
                    </span>
                  </button>
                  <button
                    type="button"
                    className={iconBtn}
                    title="Settings"
                    onClick={e => {
                      e.stopPropagation();
                      onOpenContext(p.id);
                    }}
                  >
                    <Settings2Icon />
                    <span className="sr-only">Settings</span>
                  </button>
                  <DropdownMenu>
                    <DropdownMenuTrigger
                      render={<button type="button" className={cn(iconBtn)} title="More" />}
                    >
                      <MoreHorizontalIcon />
                      <span className="sr-only">More</span>
                    </DropdownMenuTrigger>
                    <DropdownMenuContent
                      className="w-40"
                      side={isMobile ? 'bottom' : 'right'}
                      align={isMobile ? 'end' : 'start'}
                      finalFocus={false}
                    >
                      <DropdownMenuItem
                        onClick={() => setRenaming({ id: p.id, name: p.name, original: p.name })}
                      >
                        <PencilIcon />
                        <span>Rename</span>
                      </DropdownMenuItem>
                      {rules.can('exportPrompts') && (
                        <DropdownMenuSub>
                          <DropdownMenuSubTrigger>
                            <DownloadIcon />
                            <span>Export prompt</span>
                          </DropdownMenuSubTrigger>
                          <DropdownMenuSubContent>
                            <DropdownMenuItem
                              onClick={() => {
                                void exportProjectPrompts(p, 'md')
                                  .then(() => toast('Exported as Markdown'))
                                  .catch(e => toast.error(String(e)));
                              }}
                            >
                              Markdown (.md)
                            </DropdownMenuItem>
                            <DropdownMenuItem
                              onClick={() => {
                                void exportProjectPrompts(p, 'txt')
                                  .then(() => toast('Exported as text'))
                                  .catch(e => toast.error(String(e)));
                              }}
                            >
                              Text (.txt)
                            </DropdownMenuItem>
                          </DropdownMenuSubContent>
                        </DropdownMenuSub>
                      )}
                      {rules.can('deleteProjects') && (
                        <>
                          <DropdownMenuSeparator />
                          <DropdownMenuItem
                            variant="destructive"
                            onClick={() => setPendingDelete(p)}
                          >
                            <Trash2Icon />
                            <span>Delete</span>
                          </DropdownMenuItem>
                        </>
                      )}
                    </DropdownMenuContent>
                  </DropdownMenu>
                </div>
              </>
            )}
          </SidebarMenuItem>
        ))}
      </SidebarMenu>

      <AlertDialog
        open={pendingDelete !== null}
        onOpenChange={open => {
          if (!open) setPendingDelete(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete project?</AlertDialogTitle>
            <AlertDialogDescription>
              This will permanently delete{' '}
              <span className="font-medium text-foreground">{pendingDelete?.name}</span> and all of
              its prompts. This action cannot be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              variant="destructive"
              onClick={() => {
                if (pendingDelete) onDelete(pendingDelete.id);
                setPendingDelete(null);
              }}
            >
              Delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SidebarGroup>
  );
}
