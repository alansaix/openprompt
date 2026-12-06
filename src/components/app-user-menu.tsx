import * as React from 'react';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { CheckIcon, MonitorIcon, MoonIcon, Settings2Icon, SunIcon } from 'lucide-react';
import { useTheme } from 'next-themes';
import type { View } from '@/components/app-sidebar';

/**
 * The app menu at the right of every header: Settings and the theme. The app
 * has no account of its own, so there is no profile and no sign-out.
 */
export function AppUserMenu({
  onView,
  side = 'bottom',
  align = 'end',
}: {
  onView: (v: View) => void;
  side?: React.ComponentProps<typeof DropdownMenuContent>['side'];
  align?: React.ComponentProps<typeof DropdownMenuContent>['align'];
}) {
  const { theme, setTheme } = useTheme();
  const [mounted, setMounted] = React.useState(false);

  React.useEffect(() => {
    setMounted(true);
  }, []);

  const themes = [
    { id: 'light', label: 'Light', Icon: SunIcon },
    { id: 'dark', label: 'Dark', Icon: MoonIcon },
    { id: 'system', label: 'System', Icon: MonitorIcon },
  ];

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            variant="ghost"
            size="icon"
            className="size-7 shrink-0 rounded-full"
            aria-label="App menu"
          />
        }
      >
        <Settings2Icon className="size-4" />
      </DropdownMenuTrigger>
      <DropdownMenuContent side={side} align={align} className="min-w-48">
        <DropdownMenuItem onClick={() => onView('settings')}>
          <Settings2Icon />
          Settings
        </DropdownMenuItem>
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <SunIcon className="size-4 rotate-0 scale-100 transition-all dark:-rotate-90 dark:scale-0" />
            <MoonIcon className="absolute size-4 rotate-90 scale-0 transition-all dark:rotate-0 dark:scale-100" />
            Theme
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent className="w-36">
            {themes.map(({ id, label, Icon }) => (
              <DropdownMenuItem
                key={id}
                className="flex items-center justify-between"
                onClick={() => setTheme(id)}
              >
                <span className="flex items-center gap-2">
                  <Icon className="size-4" />
                  {label}
                </span>
                {mounted && theme === id && <CheckIcon className="size-3.5" />}
              </DropdownMenuItem>
            ))}
          </DropdownMenuSubContent>
        </DropdownMenuSub>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
