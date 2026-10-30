import type { ReactNode } from 'react';

import { Button } from '@/components/ui/button';
import { GUIDE_STEPS, type GuideProgress, type GuideStepId } from '@/lib/guide-steps';

// Creating the project comes before the tour and is not counted, so the tour
// reads the same for a new user and for Settings → Start tour.
const [FIRST, ...TOUR] = GUIDE_STEPS as [(typeof GUIDE_STEPS)[number], ...typeof GUIDE_STEPS];

/**
 * The guide, in the corner of the app. Not a dialog, and never part of the page
 * under it: the screen it describes stays as designed and usable, and the app's
 * dialogs (the create-project one, the sign-in) sit on top.
 */
function Card({
  label,
  title,
  see,
  tip,
  onSkip,
  children,
}: {
  label: string;
  title: string;
  see: string;
  tip: string;
  onSkip: () => void;
  /** The buttons along the floor. */
  children: ReactNode;
}) {
  return (
    <section
      aria-label="Getting started"
      aria-live="polite"
      className="fixed right-4 bottom-4 z-40 flex w-[min(22rem,calc(100vw-2rem))] flex-col gap-3 rounded-xl border bg-popover p-4 text-popover-foreground shadow-lg animate-in fade-in-0 slide-in-from-bottom-2 duration-200"
    >
      <div className="flex items-center justify-between gap-3">
        <p className="text-xs text-muted-foreground">{label}</p>
        <button
          type="button"
          className="text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
          onClick={onSkip}
        >
          Skip guide
        </button>
      </div>
      <div className="space-y-1">
        <h2 className="text-sm font-medium">{title}</h2>
        <p className="text-sm leading-relaxed text-muted-foreground">{see}</p>
      </div>
      <p className="rounded-lg bg-muted/60 px-2.5 py-2 text-xs leading-relaxed text-muted-foreground">
        <span className="font-medium text-foreground">Tip: </span>
        {tip}
      </p>
      <div className="flex justify-end gap-2">{children}</div>
    </section>
  );
}

export function GuideCard({
  at,
  onGo,
  onSkip,
  onCreateProject,
}: {
  at: GuideStepId;
  onGo: (next: GuideProgress) => void;
  onSkip: () => void;
  /** Opens the create-project dialog. The step moves on once a project exists. */
  onCreateProject: () => void;
}) {
  if (at === FIRST.id) {
    return (
      <Card label="Getting started" {...FIRST} onSkip={onSkip}>
        <Button size="sm" onClick={onCreateProject}>
          {FIRST.title}
        </Button>
      </Card>
    );
  }
  const index = TOUR.findIndex(s => s.id === at);
  const step = TOUR[index]!;
  const next = TOUR[index + 1];
  const previous = TOUR[index - 1];
  return (
    <Card label={`Step ${index + 1} of ${TOUR.length}`} {...step} onSkip={onSkip}>
      {previous && (
        <Button variant="ghost" size="sm" onClick={() => onGo(previous.id)}>
          Back
        </Button>
      )}
      <Button size="sm" onClick={() => onGo(next?.id ?? 'done')}>
        {next ? 'Next' : 'Finish'}
      </Button>
    </Card>
  );
}
