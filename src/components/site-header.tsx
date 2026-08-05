import type { ReactNode } from 'react';
import { ArrowLeftIcon } from 'lucide-react';
import { Button } from '@/components/ui/button';

export function SiteHeader({
  title = 'Prompts',
  left,
  actions,
  onBack,
}: {
  title?: string;
  /** Second-row controls, e.g. filters + layout toggle */
  left?: ReactNode;
  /** Trailing controls on the first row, e.g. search */
  actions?: ReactNode;
  /** Back to the main workspace (replaces sidebar toggle) */
  onBack?: () => void;
}) {
  return (
    <header className="sticky top-0 z-20 shrink-0 border-b bg-background">
      <div className="flex h-12 w-full items-center gap-2 px-3 sm:px-4">
        <div className="flex min-w-0 shrink-0 items-center gap-1 sm:gap-2">
          {onBack ? (
            <Button variant="ghost" size="icon" className="size-8 shrink-0" onClick={onBack}>
              <ArrowLeftIcon className="size-4" />
              <span className="sr-only">Back</span>
            </Button>
          ) : null}
          <h1 className="max-w-md truncate text-sm font-medium">{title}</h1>
        </div>
        {actions && <div className="ml-auto flex shrink-0 items-center gap-2 pl-2">{actions}</div>}
      </div>
      {left && (
        <div className="flex h-12 w-full items-center gap-2 border-t px-3 sm:px-4">
          <div className="min-w-0 flex-1 overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
            <div className="flex w-max items-center gap-2">{left}</div>
          </div>
        </div>
      )}
    </header>
  );
}
