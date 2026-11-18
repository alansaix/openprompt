import { PIT_FULL_NAME } from '@/lib/legal';
import type { Store } from '@/store';

/** The onboarding steps a user can skip. */
export const SETUP_SECTIONS = [
  { key: 'ides', label: 'Capture sources' },
  { key: 'pithub', label: PIT_FULL_NAME },
  { key: 'github', label: 'GitHub' },
] as const;

export type SetupSection = (typeof SETUP_SECTIONS)[number];

/**
 * Sections that were skipped during onboarding and are *still* unset.
 * Checked against live state, so finishing one in Settings clears it too.
 */
export function incompleteSections(
  store: Store,
  connected: { github: boolean; pithub: boolean }
): SetupSection[] {
  const skipped = store.onboardingSkipped ?? [];
  const s = store.settings;
  const done: Record<string, boolean> = {
    ides: Object.values(s?.sources ?? {}).some(Boolean),
    pithub: connected.pithub,
    github: connected.github,
  };
  return SETUP_SECTIONS.filter(sec => skipped.includes(sec.key) && !done[sec.key]);
}

/** Onboarding screens, in order. `done` is the closing checkmark, not a step. */
export type SetupStep = 'ides' | 'pithub' | 'github';

/** The screens onboarding shows, in order. */
export const ONBOARDING_STEPS: SetupStep[] = ['ides', 'pithub', 'github'];

/**
 * How many screens are behind you. The one you are looking at is not finished
 * until you leave it, so the bar never claims credit for the current screen.
 */
export function stepsCompleted(steps: SetupStep[], step: SetupStep | 'done'): number {
  if (step === 'done') return steps.length;
  const at = steps.indexOf(step);
  return at < 0 ? 0 : at;
}
