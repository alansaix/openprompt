import { useEffect, useState } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Loader2Icon, PenLineIcon, SparklesIcon, SquareIcon } from 'lucide-react';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  enhanceCancel,
  enhancePopupHide,
  enhanceStatus,
  enhanceTrigger,
  type EnhanceStatus,
} from '@/store';

import './App.css';

/** Tray popup: draft preview + Smart Enhance / Quick Enhance as shadcn buttons. */
export function EnhancePopup() {
  const [status, setStatus] = useState<EnhanceStatus>({
    available: false,
    busy: false,
    draft: '',
    source: '',
  });

  useEffect(() => {
    document.documentElement.classList.add('enhance-popup-root');
    return () => document.documentElement.classList.remove('enhance-popup-root');
  }, []);

  useEffect(() => {
    const refresh = () =>
      enhanceStatus()
        .then(setStatus)
        .catch(() => {});
    refresh();
    const t = setInterval(refresh, 350);
    return () => clearInterval(t);
  }, []);

  useEffect(() => {
    if (!status.available && !status.busy) {
      void getCurrentWindow().hide();
    }
  }, [status.available, status.busy]);

  const run = async (mode: 'full' | 'wording') => {
    if (status.busy) return;
    await enhanceTrigger(mode);
  };

  return (
    /* One surface, no outer padding - avoids the double-border “layer” at the bottom */
    <div className="flex h-full w-full flex-col overflow-hidden rounded-lg border border-border bg-popover">
      <div className="shrink-0 border-b border-border px-3 py-1.5">
        <p className="text-[10px] font-medium tracking-wide text-muted-foreground uppercase">
          Ready to enhance
        </p>
      </div>

      {/* Middle: only this section scrolls when the draft is long */}
      <div className="flex min-h-0 flex-1 flex-col gap-1.5 overflow-hidden px-3 py-2">
        {status.source ? (
          <Badge variant="outline" className="h-4 w-fit shrink-0 px-1.5 text-[10px] font-normal">
            {status.source}
          </Badge>
        ) : null}
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain rounded-md bg-muted/40 px-2.5 py-2">
          <p className="text-xs leading-relaxed break-words text-foreground/90">
            {status.draft || '…'}
          </p>
        </div>
      </div>

      {/* Footer: always pinned - never pushed off-screen by a long draft */}
      <div className="shrink-0 space-y-1.5 border-t border-border px-3 py-2">
        {status.busy ? (
          <div className="flex h-8 w-full items-center gap-2 pl-2.5">
            <Loader2Icon className="size-3.5 shrink-0 animate-spin" />
            <span className="flex-1 truncate text-xs font-medium">Enhancing…</span>
            <Button
              size="sm"
              variant="outline"
              className="h-7 shrink-0 gap-1.5 px-2.5 text-xs"
              title="Stop enhancing - the draft stays as you typed it"
              onClick={() => void enhanceCancel().catch(() => {})}
            >
              <SquareIcon className="size-2.5 fill-current" />
              Stop
            </Button>
          </div>
        ) : (
          <>
            <Button
              size="sm"
              className="h-8 w-full justify-start gap-2 px-2.5 whitespace-normal"
              title="Rewrite with project context"
              onClick={() => run('full')}
            >
              <SparklesIcon className="size-3.5 shrink-0" />
              <span className="flex-1 truncate text-left text-xs font-medium">Smart Enhance</span>
            </Button>
            <Button
              size="sm"
              variant="outline"
              className="h-8 w-full justify-start gap-2 px-2.5 whitespace-normal"
              title="Fix the wording of the draft alone - no project context"
              onClick={() => run('wording')}
            >
              <PenLineIcon className="size-3.5 shrink-0" />
              <span className="flex-1 truncate text-left text-xs font-medium">Quick Enhance</span>
            </Button>
          </>
        )}
      </div>
    </div>
  );
}

/** Hide when the user clicks outside (backup for platforms without blur). */
export function EnhancePopupShell() {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') void enhancePopupHide();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  return <EnhancePopup />;
}
