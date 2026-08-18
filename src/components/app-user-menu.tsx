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
import { Avatar, AvatarFallback, AvatarImage } from '@/components/ui/avatar';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  CheckIcon,
  LogOutIcon,
  MonitorIcon,
  MoonIcon,
  Settings2Icon,
  SunIcon,
  UserIcon,
} from 'lucide-react';
import { useTheme } from 'next-themes';
import type { View } from '@/components/app-sidebar';

export type AppUser = {
  name?: string;
  email?: string;
  picture?: string;
};

function userInitials(user?: AppUser) {
  const label = user?.name || user?.email || '?';
  const parts = label.trim().split(/\s+/).filter(Boolean);
  if (parts.length >= 2) return (parts[0]![0]! + parts[1]![0]!).toUpperCase();
  return label.slice(0, 2).toUpperCase();
}

export function AppUserMenu({
  user,
  onView,
  onSignOut,
  side = 'bottom',
  align = 'end',
}: {
  user?: AppUser;
  onView: (v: View) => void;
  onSignOut: () => void | Promise<void>;
  side?: React.ComponentProps<typeof DropdownMenuContent>['side'];
  align?: React.ComponentProps<typeof DropdownMenuContent>['align'];
}) {
  const { theme, setTheme } = useTheme();
  const [mounted, setMounted] = React.useState(false);
  const [signOutOpen, setSignOutOpen] = React.useState(false);
  const [signingOut, setSigningOut] = React.useState(false);
  const displayName = user?.name || user?.email || 'Account';
  const email = user?.email;

  React.useEffect(() => {
    setMounted(true);
  }, []);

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
      <DropdownMenu>
        <DropdownMenuTrigger
          render={<Button variant="ghost" size="icon" className="size-7 shrink-0 rounded-full" />}
        >
          <Avatar className="size-7">
            {user?.picture ? (
              <AvatarImage src={user.picture} alt={displayName} referrerPolicy="no-referrer" />
            ) : (
              <AvatarFallback className="text-[10px]">{userInitials(user)}</AvatarFallback>
            )}
          </Avatar>
        </DropdownMenuTrigger>
        <DropdownMenuContent side={side} align={align} className="min-w-56">
          <DropdownMenuGroup>
            <DropdownMenuLabel className="p-0 font-normal">
              <div className="flex items-center gap-2 px-2 py-1.5">
                <Avatar className="size-7">
                  {user?.picture ? (
                    <AvatarImage
                      src={user.picture}
                      alt={displayName}
                      referrerPolicy="no-referrer"
                    />
                  ) : (
                    <AvatarFallback className="text-[10px]">{userInitials(user)}</AvatarFallback>
                  )}
                </Avatar>
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm font-medium">{displayName}</p>
                  {email ? <p className="truncate text-xs text-muted-foreground">{email}</p> : null}
                </div>
              </div>
            </DropdownMenuLabel>
          </DropdownMenuGroup>
          <DropdownMenuSeparator />
          <DropdownMenuItem onClick={() => onView('settings')}>
            <Settings2Icon />
            Settings
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => onView('profile')}>
            <UserIcon />
            Profile
          </DropdownMenuItem>
          <DropdownMenuSub>
            <DropdownMenuSubTrigger>
              <SunIcon className="size-4 rotate-0 scale-100 transition-all dark:-rotate-90 dark:scale-0" />
              <MoonIcon className="absolute size-4 rotate-90 scale-0 transition-all dark:rotate-0 dark:scale-100" />
              Theme
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent className="w-36">
              <DropdownMenuItem
                className="flex items-center justify-between"
                onClick={() => setTheme('light')}
              >
                <span className="flex items-center gap-2">
                  <SunIcon className="size-4" />
                  Light
                </span>
                {mounted && theme === 'light' && <CheckIcon className="size-3.5" />}
              </DropdownMenuItem>
              <DropdownMenuItem
                className="flex items-center justify-between"
                onClick={() => setTheme('dark')}
              >
                <span className="flex items-center gap-2">
                  <MoonIcon className="size-4" />
                  Dark
                </span>
                {mounted && theme === 'dark' && <CheckIcon className="size-3.5" />}
              </DropdownMenuItem>
              <DropdownMenuItem
                className="flex items-center justify-between"
                onClick={() => setTheme('system')}
              >
                <span className="flex items-center gap-2">
                  <MonitorIcon className="size-4" />
                  System
                </span>
                {mounted && theme === 'system' && <CheckIcon className="size-3.5" />}
              </DropdownMenuItem>
            </DropdownMenuSubContent>
          </DropdownMenuSub>
          <DropdownMenuSeparator />
          <DropdownMenuItem variant="destructive" onClick={() => setSignOutOpen(true)}>
            <LogOutIcon />
            Sign out
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      <AlertDialog open={signOutOpen} onOpenChange={setSignOutOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Sign out?</AlertDialogTitle>
            <AlertDialogDescription>
              You will need to sign in with Google again to use OpenPrompt.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={signingOut}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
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
