import type { Store } from '@/store';

/** The onboarding steps a user can skip. `legal` is mandatory, so it is not here. */
export const SETUP_SECTIONS = [
  { key: 'ides', label: 'Capture sources' },
  { key: 'agent', label: 'Coding agent' },
  { key: 'github', label: 'GitHub' },
] as const;

export type SetupSection = (typeof SETUP_SECTIONS)[number];

/**
 * Sections that were skipped during onboarding and are *still* unset.
 * Checked against live state, so finishing one in Settings clears it too.
 */
export function incompleteSections(store: Store, githubConnected: boolean): SetupSection[] {
  const skipped = store.onboardingSkipped ?? [];
  const s = store.settings;
  const done: Record<string, boolean> = {
    ides: Object.values(s?.sources ?? {}).some(Boolean),
    agent: (s?.agents?.length ?? 0) > 0 || !!s?.agent,
    github: githubConnected,
  };
  return SETUP_SECTIONS.filter(sec => skipped.includes(sec.key) && !done[sec.key]);
}

/** Onboarding screens, in order. `done` is the closing checkmark, not a step. */
export type SetupStep = 'ides' | 'agent' | 'github' | 'legal';

/**
 * The screens this run shows. The agreement drops out once it has been
 * accepted for the current policy, so a resumed setup does not ask again.
 */
export function onboardingSteps(legalAccepted: boolean): SetupStep[] {
  const steps: SetupStep[] = ['ides', 'agent', 'github'];
  if (!legalAccepted) steps.push('legal');
  return steps;
}

/**
 * How many screens are behind you. The one you are looking at is not finished
 * until you leave it, so the bar never claims credit for the current screen.
 */
export function stepsCompleted(steps: SetupStep[], step: SetupStep | 'done'): number {
  if (step === 'done') return steps.length;
  const at = steps.indexOf(step);
  return at < 0 ? 0 : at;
}
