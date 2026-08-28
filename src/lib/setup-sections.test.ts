import assert from 'node:assert/strict';
import { test } from 'node:test';

import { incompleteSections, onboardingSteps, stepsCompleted } from './setup-sections.ts';
import type { Settings, Store } from '@/store';

/** Settings with the required App-behaviour toggles filled in. */
const settings = (patch: Partial<Settings> = {}): Settings => ({
  autostart: false,
  background: true,
  ...patch,
});

const keys = (store: Store, github = false) => incompleteSections(store, github).map(s => s.key);

test('nothing skipped, nothing to nag about', () => {
  assert.deepEqual(keys({ projects: [], onboarded: true }), []);
});

test('skipped sections are listed until they are done', () => {
  const skipped: Store = {
    projects: [],
    onboardingSkipped: ['ides', 'agent', 'github'],
    settings: settings(),
  };
  assert.deepEqual(keys(skipped), ['ides', 'agent', 'github']);

  // Completing each one - from onboarding or from Settings - drops it.
  assert.deepEqual(keys({ ...skipped, settings: settings({ sources: { claude: true } }) }), [
    'agent',
    'github',
  ]);
  assert.deepEqual(
    keys({
      ...skipped,
      settings: settings({
        agents: [{ agentId: 'claude', command: 'x', protocol: 1, at: 0 }],
      }),
    }),
    ['ides', 'github']
  );
  assert.deepEqual(keys(skipped, true), ['ides', 'agent']);
});

test('a source toggled off is not "done"', () => {
  const store: Store = {
    projects: [],
    onboardingSkipped: ['ides'],
    settings: settings({ sources: { claude: false, cursor: false } }),
  };
  assert.deepEqual(keys(store), ['ides']);
});

test('a section never skipped stays quiet even when unset', () => {
  assert.deepEqual(keys({ projects: [], onboardingSkipped: ['github'], settings: settings() }), [
    'github',
  ]);
});

test('the agreement is shown until it has been accepted, then never again', () => {
  assert.deepEqual(onboardingSteps(false), ['ides', 'agent', 'github', 'legal']);
  assert.deepEqual(onboardingSteps(true), ['ides', 'agent', 'github']);
});

test('the bar credits finished screens only, never the current one', () => {
  const steps = onboardingSteps(false);
  assert.equal(stepsCompleted(steps, 'ides'), 0);
  assert.equal(stepsCompleted(steps, 'agent'), 1);
  assert.equal(stepsCompleted(steps, 'github'), 2);
  // The old bar showed 4/4 here - full, with nothing accepted yet.
  assert.equal(stepsCompleted(steps, 'legal'), 3);
  assert.equal(stepsCompleted(steps, 'done'), 4);
});

test('the bar fills across the shortened flow too', () => {
  const steps = onboardingSteps(true);
  assert.equal(stepsCompleted(steps, 'ides'), 0);
  assert.equal(stepsCompleted(steps, 'github'), 2);
  assert.equal(stepsCompleted(steps, 'done'), steps.length);
  // A step this run does not show cannot inflate the count.
  assert.equal(stepsCompleted(steps, 'legal'), 0);
});
