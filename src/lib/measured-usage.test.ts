import assert from 'node:assert/strict';
import { test } from 'node:test';

import { hasMeasured, measuredLines, measuredSource } from './measured-usage.ts';

// The shape gateway::relay_measured sends for Copilot, to both the Agent
// Usage card (`AgentUsage.measured`) and the notch (`NotchCell.measured`).
const relay = {
  tokens5h: 1_234,
  requests5h: 2,
  tokens7d: 1_534,
  requests7d: 3,
  source: 'chats' as const,
};

test('relay chat usage renders on both surfaces', () => {
  assert.ok(hasMeasured(relay));
  assert.deepEqual(measuredLines(relay), [
    '5-hour · 1.2k tokens · 2 requests',
    'Weekly · 1.5k tokens · 3 requests',
  ]);
  assert.equal(measuredSource(relay), 'From chats run through OpenPrompt');
});

test('Claude session-log usage keeps its label', () => {
  const { source: _, ...logs } = relay;
  assert.equal(measuredSource(logs), 'From session logs');
});

test('no reading is nothing to show', () => {
  assert.equal(hasMeasured(null), false);
  assert.equal(hasMeasured({ tokens5h: 0, requests5h: 0, tokens7d: 0, requests7d: 0 }), false);
});
