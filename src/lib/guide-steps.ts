import { useCallback, useState } from 'react';

/** The workspace tabs the tour opens, in order. */
export const GUIDE_TABS = ['captures', 'git', 'usage', 'agents'] as const;
export type GuideTab = (typeof GUIDE_TABS)[number];
export type GuideStepId = 'project' | GuideTab | 'connect';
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
    see: 'A project is a folder OpenPrompt watches. Your agent chats, prompts and git history for it all land in one place.',
    tip: 'Pick the folder you already code in. You can add more to the project later.',
  },
  {
    id: 'captures',
    title: 'Captures',
    see: 'Prompts you send in Cursor, Claude, VS Code, Codex and Antigravity show up here. They stay on this machine.',
    tip: 'Keep working in your IDE as usual. Only folders that belong to a project are captured.',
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
    see: 'AI tool usage across this project: tokens, code and commits by tool, model and branch.',
    tip: 'Only counts sync to your account, never prompts or code. Settings → App turns that off.',
  },
  {
    id: 'agents',
    title: 'Workbench',
    see: 'Open the OpenPrompt chat, or any agent CLI in a terminal tab. Past chats stay in the sidebar.',
    tip: 'Connect two or more and the chat switches to the next one by itself when a model runs out of usage.',
  },
  {
    id: 'connect',
    title: 'Connect an agent',
    see: 'Agents are connected here in Settings. They run on this machine, under your own account with each vendor.',
    tip: 'No account yet? Sign in opens the vendor’s page, and you can create one there.',
  },
];

const KEY = 'openprompt.welcomeGuide';

function readGuide(): GuideProgress | null {
  try {
    const raw = localStorage.getItem(KEY);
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
