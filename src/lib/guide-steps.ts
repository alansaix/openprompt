import { useCallback, useState } from 'react';

import { installedLabel } from '@/lib/tool-labels';

/** The workspace tabs the tour opens, in order. */
export const GUIDE_TABS = ['captures', 'git', 'usage'] as const;
export type GuideTab = (typeof GUIDE_TABS)[number];
export type GuideStepId = 'project' | GuideTab;
export type GuideProgress = GuideStepId | 'done';

export type GuideStep = {
  id: GuideStepId;
  title: string;
  /** What is on screen at this step. */
  see: string;
  /** The one piece of advice. */
  tip: string;
};

export const GUIDE_STEPS: readonly GuideStep[] = [
  {
    id: 'project',
    title: 'Create a project',
    see: 'A project monitors repositories you have already added. Prompts you send about them, and their git history, land in one place.',
    tip: 'Select the repositories on your list. You can add more to the project later.',
  },
  {
    id: 'captures',
    title: 'Captures',
    // Read when shown: Cursor goes by Grok Build where that is installed.
    get see() {
      return `Prompts you send in ${installedLabel('cursor') ?? 'Cursor'}, Claude, VS Code, Codex, Antigravity and Copilot CLI show up here. They stay on this machine unless you push the project.`;
    },
    tip: 'Keep working in your IDE or terminal as usual. Only folders that belong to a project are captured.',
  },
  {
    id: 'git',
    title: 'Git',
    see: 'Changes shows what is modified right now. History shows past commits.',
    tip: 'Connect GitHub in Settings to fetch and push from here.',
  },
  {
    id: 'usage',
    title: 'Usage',
    see: 'AI tool usage across this project: tokens, code and commits by tool, model and batch.',
    tip: "It is read from your tools' transcripts on this device. Nothing is sent anywhere unless you sign in and push the project.",
  },
];

const KEY = 'openprompt.welcomeGuide';
/** Steps the tour used to end on. Someone left on one has seen all that remains. */
const RETIRED_STEPS = ['agents', 'connect'];

function readGuide(): GuideProgress | null {
  try {
    const raw = localStorage.getItem(KEY);
    if (raw && RETIRED_STEPS.includes(raw)) return 'done';
    return raw === 'done' || GUIDE_STEPS.some(s => s.id === raw) ? (raw as GuideProgress) : null;
  } catch {
    return null;
  }
}

/** Where the guide is, kept across restarts. `at` is null until it has started. */
export function useWelcomeGuide() {
  const [at, setAt] = useState<GuideProgress | null>(readGuide);
  const go = useCallback((next: GuideProgress) => {
    try {
      localStorage.setItem(KEY, next);
    } catch {
      // Unwritable storage only loses the place in the guide on restart.
    }
    setAt(next);
  }, []);
  /** Begin it, unless it has already begun or been finished. */
  const start = useCallback(() => {
    if (readGuide() === null) go('project');
  }, [go]);
  return { at, go, start };
}
