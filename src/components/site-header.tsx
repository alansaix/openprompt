import type { ReactNode } from 'react';
import { Separator } from '@/components/ui/separator';
import { SidebarTrigger } from '@/components/ui/sidebar';

export function SiteHeader({
  title = 'Prompts',
  left,
  actions,
}: {
  title?: string;
  /** Second-row controls, e.g. filters + layout toggle */
  left?: ReactNode;
  /** Trailing controls on the first row, e.g. search */
  actions?: ReactNode;
}) {
  return (
    <header className="sticky top-0 z-20 shrink-0 border-b bg-background">
      <div className="flex h-(--header-height) w-full items-center gap-2 px-3 sm:px-4 lg:px-6">
        <div className="flex min-w-0 shrink-0 items-center gap-1 sm:gap-2">
          <SidebarTrigger className="-ml-1 shrink-0" />
          <Separator
            orientation="vertical"
            className="mx-1 hidden h-4 data-vertical:self-auto sm:mx-2 sm:block"
          />
          <h1 className="max-w-28 truncate text-sm font-medium sm:max-w-40 sm:text-base md:max-w-56">
            {title}
          </h1>
        </div>
        {actions && <div className="ml-auto flex shrink-0 items-center gap-2 pl-2">{actions}</div>}
      </div>
      {left && (
        <div className="flex h-(--header-height) w-full items-center gap-2 border-t px-3 sm:px-4 lg:px-6">
          <div className="min-w-0 flex-1 overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
            <div className="flex w-max items-center gap-2">{left}</div>
          </div>
        </div>
      )}
    </header>
  );
}
