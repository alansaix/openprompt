import * as React from 'react';

import { NavDocuments } from '@/components/nav-documents';
import { NavMain } from '@/components/nav-main';
import { Avatar, AvatarFallback, AvatarImage } from '@/components/ui/avatar';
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
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  useSidebar,
} from '@/components/ui/sidebar';
import { ChevronsUpDownIcon, LogOutIcon, Settings2Icon, UserIcon } from 'lucide-react';
import type { Project } from '@/store';

export type View = 'prompts' | 'settings' | 'profile';

export type SidebarUser = {
  name?: string;
  email?: string;
  picture?: string;
};

type AppSidebarProps = {
  view: View;
  onView: (v: View) => void;
  onCreate: (name: string) => void;
  projects: Project[];
  activeProjectId?: string | null;
  selected: string;
  user?: SidebarUser;
  onSignOut: () => void | Promise<void>;
  onSelectProject: (id: string) => void;
  onActivate: (id: string) => void;
  onDelete: (id: string) => void;
  onRename: (id: string, name: string) => void;
  onSetPath: (id: string, path: string) => void;
} & React.ComponentProps<typeof Sidebar>;

function userInitials(user?: SidebarUser) {
  const label = user?.name || user?.email || '?';
  const parts = label.trim().split(/\s+/).filter(Boolean);
  if (parts.length >= 2) return (parts[0]![0]! + parts[1]![0]!).toUpperCase();
  return label.slice(0, 2).toUpperCase();
}

function NavUser({
  user,
  view,
  onView,
  onSignOut,
}: {
  user?: SidebarUser;
  view: View;
  onView: (v: View) => void;
  onSignOut: () => void | Promise<void>;
}) {
  const { isMobile } = useSidebar();
  const [signOutOpen, setSignOutOpen] = React.useState(false);
  const [signingOut, setSigningOut] = React.useState(false);
  const displayName = user?.name || user?.email || 'Account';
  const email = user?.email;

  const confirmSignOut = async () => {
    if (signingOut) return;
    setSigningOut(true);
    try {
      await onSignOut();
      setSignOutOpen(false);
    } finally {
      setSigningOut(false);
    }
  };

  return (
    <>
      <SidebarMenu>
        <SidebarMenuItem>
          <DropdownMenu>
            <DropdownMenuTrigger
              render={
                <SidebarMenuButton
                  size="lg"
                  className="h-12! aria-expanded:bg-sidebar-accent aria-expanded:text-sidebar-accent-foreground"
                  isActive={view === 'settings' || view === 'profile'}
                />
              }
            >
              <Avatar className="size-8 rounded-lg">
                {user?.picture ? (
                  <AvatarImage src={user.picture} alt={displayName} referrerPolicy="no-referrer" />
                ) : (
                  <AvatarFallback className="rounded-lg">{userInitials(user)}</AvatarFallback>
                )}
              </Avatar>
              <div className="grid flex-1 text-left text-sm leading-tight">
                <span className="truncate font-medium">{displayName}</span>
                {email && email !== displayName ? (
                  <span className="truncate text-xs text-muted-foreground">{email}</span>
                ) : null}
              </div>
              <ChevronsUpDownIcon className="ml-auto size-4" />
            </DropdownMenuTrigger>
            <DropdownMenuContent
              className="w-(--anchor-width) min-w-56 rounded-lg"
              side={isMobile ? 'bottom' : 'right'}
              align="end"
              sideOffset={4}
            >
              <DropdownMenuGroup>
                <DropdownMenuLabel className="p-0 font-normal">
                  <div className="flex h-10 items-center gap-2 px-2 text-left text-sm">
                    <Avatar className="size-7 rounded-lg">
                      {user?.picture ? (
                        <AvatarImage
                          src={user.picture}
                          alt={displayName}
                          referrerPolicy="no-referrer"
                        />
                      ) : (
                        <AvatarFallback className="rounded-lg text-[10px]">
                          {userInitials(user)}
                        </AvatarFallback>
                      )}
                    </Avatar>
                    <div className="grid flex-1 text-left text-sm leading-tight">
                      <span className="truncate font-medium">{displayName}</span>
                      {email ? (
                        <span className="truncate text-xs text-muted-foreground">{email}</span>
                      ) : null}
                    </div>
                  </div>
                </DropdownMenuLabel>
              </DropdownMenuGroup>
              <DropdownMenuSeparator />
              <DropdownMenuGroup>
                <DropdownMenuItem className="h-10! gap-2 px-2" onClick={() => onView('settings')}>
                  <Settings2Icon />
                  Settings
                </DropdownMenuItem>
                <DropdownMenuItem className="h-10! gap-2 px-2" onClick={() => onView('profile')}>
                  <UserIcon />
                  Profile
                </DropdownMenuItem>
              </DropdownMenuGroup>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                variant="destructive"
                className="h-10! gap-2 px-2"
                onClick={() => setSignOutOpen(true)}
              >
                <LogOutIcon />
                Sign out
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </SidebarMenuItem>
      </SidebarMenu>

      <AlertDialog open={signOutOpen} onOpenChange={setSignOutOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Sign out?</AlertDialogTitle>
            <AlertDialogDescription>
              You will need to sign in with Google again to use Openprompt.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={signingOut}>Cancel</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={signingOut}
              onClick={() => void confirmSignOut()}
            >
              {signingOut ? 'Signing out…' : 'Sign out'}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

export function AppSidebar({
  view,
  onView,
  onCreate,
  projects,
  activeProjectId,
  selected,
  user,
  onSignOut,
  onSelectProject,
  onActivate,
  onDelete,
  onRename,
  onSetPath,
  ...props
}: AppSidebarProps) {
  return (
    <Sidebar collapsible="offcanvas" {...props}>
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton
              className="data-[slot=sidebar-menu-button]:p-1.5! hover:bg-transparent hover:text-sidebar-foreground active:bg-transparent"
              onClick={() => {
                onSelectProject('all');
                onView('prompts');
              }}
            >
              <span className="text-base font-semibold tracking-tight">Openprompt</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarHeader>
      <SidebarContent>
        <NavMain onCreate={onCreate} />
        <NavDocuments
          projects={projects}
          activeProjectId={activeProjectId}
          selected={view === 'prompts' ? selected : ''}
          onSelect={id => {
            onSelectProject(id);
            onView('prompts');
          }}
          onActivate={onActivate}
          onDelete={onDelete}
          onRename={onRename}
          onSetPath={onSetPath}
        />
      </SidebarContent>
      <SidebarFooter>
        <NavUser user={user} view={view} onView={onView} onSignOut={onSignOut} />
      </SidebarFooter>
    </Sidebar>
  );
}
