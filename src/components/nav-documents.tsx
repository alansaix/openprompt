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
  SidebarMenuAction,
  SidebarMenuButton,
  SidebarMenuItem,
  useSidebar,
} from '@/components/ui/sidebar';
import { exportProjectPrompts } from '@/lib/export-prompts';
import {
  CheckIcon,
  DownloadIcon,
  FolderIcon,
  FolderSearchIcon,
  ListIcon,
  MoreHorizontalIcon,
  PencilIcon,
  Trash2Icon,
} from 'lucide-react';
import { toast } from 'sonner';
import type { Project } from '@/store';
import { Input } from '@/components/ui/input';
import { MAX_PROJECT_NAME_LEN } from '@/components/nav-main';

export function NavDocuments({
  projects,
  activeProjectId,
  selected,
  onSelect,
  onActivate,
  onDelete,
  onRename,
  onSetPath,
}: {
  projects: Project[];
  activeProjectId?: string | null;
  selected: string;
  onSelect: (id: string) => void;
  onActivate: (id: string) => void;
  onDelete: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onSetPath: (id: string, path: string) => void;
}) {
  const { isMobile } = useSidebar();
  const [pendingDelete, setPendingDelete] = React.useState<Project | null>(null);
  const [renaming, setRenaming] = React.useState<{ id: string; name: string } | null>(null);
  const [pathEdit, setPathEdit] = React.useState<{ id: string; path: string } | null>(null);
  const commitRename = () => {
    if (renaming && renaming.name.trim()) onRename(renaming.id, renaming.name.trim());
    setRenaming(null);
  };

  return (
    <SidebarGroup className="group-data-[collapsible=icon]:hidden">
      <SidebarGroupLabel>Projects</SidebarGroupLabel>
      <SidebarMenu>
        <SidebarMenuItem>
          <SidebarMenuButton
            size="lg"
            className="h-10!"
            isActive={selected === 'all'}
            onClick={() => onSelect('all')}
          >
            <ListIcon />
            <span>All projects</span>
          </SidebarMenuButton>
        </SidebarMenuItem>
        {projects.map(p => (
          <SidebarMenuItem key={p.id}>
            {renaming?.id === p.id ? (
              <Input
                autoFocus
                className="h-10"
                value={renaming.name}
                maxLength={MAX_PROJECT_NAME_LEN}
                onChange={e => setRenaming({ id: p.id, name: e.target.value })}
                onBlur={commitRename}
                onKeyDown={e => {
                  if (e.key === 'Enter') commitRename();
                  if (e.key === 'Escape') setRenaming(null);
                }}
              />
            ) : (
              <SidebarMenuButton
                size="lg"
                className="h-10!"
                isActive={selected === p.id}
                onClick={() => {
                  onSelect(p.id);
                  // click = view + capture target (Set active was easy to miss)
                  if (activeProjectId !== p.id) onActivate(p.id);
                }}
              >
                <FolderIcon />
                <span className="truncate">{p.name}</span>
                {activeProjectId === p.id ? (
                  <CheckIcon className="ml-auto size-3.5 shrink-0 text-primary group-hover/menu-item:opacity-0 group-focus-within/menu-item:opacity-0" />
                ) : (
                  <span className="ml-auto shrink-0 text-xs tabular-nums text-muted-foreground group-hover/menu-item:opacity-0 group-focus-within/menu-item:opacity-0">
                    {p.prompts.length}
                  </span>
                )}
              </SidebarMenuButton>
            )}
            <DropdownMenu>
              <DropdownMenuTrigger
                render={<SidebarMenuAction showOnHover className="aria-expanded:bg-muted" />}
              >
                <MoreHorizontalIcon />
                <span className="sr-only">More</span>
              </DropdownMenuTrigger>
              <DropdownMenuContent
                className="w-40"
                side={isMobile ? 'bottom' : 'right'}
                align={isMobile ? 'end' : 'start'}
              >
                <DropdownMenuItem onClick={() => onActivate(p.id)}>
                  <CheckIcon />
                  <span>Set active</span>
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => setRenaming({ id: p.id, name: p.name })}>
                  <PencilIcon />
                  <span>Rename</span>
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => setPathEdit({ id: p.id, path: p.path ?? '' })}>
                  <FolderSearchIcon />
                  <span>Track folder…</span>
                </DropdownMenuItem>
                <DropdownMenuSub>
                  <DropdownMenuSubTrigger>
                    <DownloadIcon />
                    <span>Export</span>
                  </DropdownMenuSubTrigger>
                  <DropdownMenuSubContent>
                    <DropdownMenuItem
                      onClick={() => {
                        exportProjectPrompts(p, 'md');
                        toast('Exported as Markdown');
                      }}
                    >
                      Markdown (.md)
                    </DropdownMenuItem>
                    <DropdownMenuItem
                      onClick={() => {
                        exportProjectPrompts(p, 'txt');
                        toast('Exported as text');
                      }}
                    >
                      Text (.txt)
                    </DropdownMenuItem>
                  </DropdownMenuSubContent>
                </DropdownMenuSub>
                <DropdownMenuSeparator />
                <DropdownMenuItem variant="destructive" onClick={() => setPendingDelete(p)}>
                  <Trash2Icon />
                  <span>Delete</span>
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </SidebarMenuItem>
        ))}
      </SidebarMenu>

      <AlertDialog
        open={pathEdit !== null}
        onOpenChange={open => {
          if (!open) setPathEdit(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Track a folder</AlertDialogTitle>
            <AlertDialogDescription>
              File changes in this folder are recorded against each new prompt, with diffs and
              per-prompt revert. Leave empty to stop tracking.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <Input
            autoFocus
            placeholder="/path/to/your/project"
            value={pathEdit?.path ?? ''}
            onChange={e => pathEdit && setPathEdit({ ...pathEdit, path: e.target.value })}
            onKeyDown={e => {
              if (e.key === 'Enter' && pathEdit) {
                onSetPath(pathEdit.id, pathEdit.path.trim());
                setPathEdit(null);
              }
            }}
          />
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                if (pathEdit) onSetPath(pathEdit.id, pathEdit.path.trim());
                setPathEdit(null);
              }}
            >
              Save
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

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
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction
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
