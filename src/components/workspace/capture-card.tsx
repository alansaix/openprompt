import { ChevronRightIcon, FileText, StarIcon } from 'lucide-react';

import { CapturePromptPreview } from '@/components/workspace/capture-prompt-text';
import { SourceLogo, sourceMeta } from '@/components/workspace/shared';
import { fmtAgo, modelLabel } from '@/lib/usage';
import { cn } from '@/lib/utils';
import type { Prompt } from '@/store';

/**
 * One prompt in the Captures pane: the tool it came from, when, what it
 * changed, and what was asked.
 */
export function CaptureCard({
  prompt: p,
  onToggleFavorite,
  onOpen,
}: {
  prompt: Prompt;
  onToggleFavorite: () => void;
  /** Show its file changes. */
  onOpen: () => void;
}) {
  const changed = p.changes ?? 0;
  return (
    <article className="w-full min-w-0 rounded-xl border bg-card px-4 py-3 text-sm leading-relaxed text-card-foreground">
      <header className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <SourceLogo source={p.source} />
          <span className="shrink-0 font-medium">{sourceMeta(p.source).label}</span>
          {p.model && (
            <span
              className="max-w-48 shrink-0 truncate rounded-full bg-muted px-2 py-0.5 text-xs text-muted-foreground"
              title={p.model}
            >
              {modelLabel(p.model)}
            </span>
          )}
          <span
            className="truncate text-xs text-muted-foreground"
            title={new Date(p.at).toLocaleString()}
          >
            {fmtAgo(p.at, Date.now())}
          </span>
        </div>
        <button
          type="button"
          aria-pressed={!!p.favorite}
          aria-label={p.favorite ? 'Unfavourite' : 'Favourite'}
          className={cn(
            'shrink-0 rounded-md p-1 hover:bg-muted',
            p.favorite ? 'text-yellow-400' : 'text-muted-foreground hover:text-foreground'
          )}
          onClick={onToggleFavorite}
        >
          <StarIcon className={cn('size-3.5', p.favorite && 'fill-current')} />
        </button>
      </header>
      {/* Always stated, and above the prompt, so a long capture cannot hide it. */}
      <button
        type="button"
        title="Open the file changes"
        className={cn(
          'mt-2 flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs transition-colors',
          changed > 0
            ? 'bg-muted/60 text-foreground hover:bg-muted'
            : 'text-muted-foreground hover:bg-muted/60 hover:text-foreground'
        )}
        onClick={onOpen}
      >
        <FileText className="size-3.5 shrink-0" />
        <span className="min-w-0 flex-1 truncate">
          <span className={changed > 0 ? 'font-medium' : undefined}>
            {changed > 0 ? `${changed} file${changed === 1 ? '' : 's'} changed` : 'No file changes'}
          </span>
          {p.revertedChanges ? (
            <span className="text-muted-foreground"> · {p.revertedChanges} reverted</span>
          ) : null}
        </span>
        {changed > 0 && (
          <span className="flex shrink-0 items-center gap-0.5 text-muted-foreground">
            View changes
            <ChevronRightIcon className="size-3.5" />
          </span>
        )}
      </button>
      <div className="mt-2">
        <CapturePromptPreview text={p.text} />
      </div>
    </article>
  );
}
