import * as React from 'react';
import { useTheme } from 'next-themes';
import { CheckIcon, MonitorIcon, MoonIcon, SunIcon } from 'lucide-react';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';

export function ModeToggle({ className }: { className?: string }) {
  const { theme, setTheme } = useTheme();
  const [mounted, setMounted] = React.useState(false);

  React.useEffect(() => {
    setMounted(true);
  }, []);

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            variant="ghost"
            size="icon"
            className={className ?? 'size-8 shrink-0 rounded-lg'}
            aria-label="Toggle theme"
          />
        }
      >
        <SunIcon className="size-4 rotate-0 scale-100 transition-all dark:-rotate-90 dark:scale-0" />
        <MoonIcon className="absolute size-4 rotate-90 scale-0 transition-all dark:rotate-0 dark:scale-100" />
        <span className="sr-only">Toggle theme</span>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-36">
        <DropdownMenuItem
          className="flex items-center justify-between cursor-pointer"
          onClick={() => setTheme('light')}
        >
          <div className="flex items-center gap-2">
            <SunIcon className="size-4" />
            <span>Light</span>
          </div>
          {mounted && theme === 'light' && <CheckIcon className="size-3.5" />}
        </DropdownMenuItem>
        <DropdownMenuItem
          className="flex items-center justify-between cursor-pointer"
          onClick={() => setTheme('dark')}
        >
          <div className="flex items-center gap-2">
            <MoonIcon className="size-4" />
            <span>Dark</span>
          </div>
          {mounted && theme === 'dark' && <CheckIcon className="size-3.5" />}
        </DropdownMenuItem>
        <DropdownMenuItem
          className="flex items-center justify-between cursor-pointer"
          onClick={() => setTheme('system')}
        >
          <div className="flex items-center gap-2">
            <MonitorIcon className="size-4" />
            <span>System</span>
          </div>
          {mounted && theme === 'system' && <CheckIcon className="size-3.5" />}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
