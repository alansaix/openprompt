import assert from 'node:assert/strict';
import { test } from 'node:test';
import { QUOTA_STALE_MS, claudeQuotaCurrent } from './notch-quota.ts';

const now = 1_700_000_000_000;

test('a fresh session with time left is the ring', () => {
  assert.equal(claudeQuotaCurrent('ok', now, now + 60_000, now), true);
  assert.equal(claudeQuotaCurrent('ok', now, null, now), true);
});

test('a reset, stale, or missing reading is not drawn as current', () => {
  assert.equal(claudeQuotaCurrent('ok', now, now - 1, now), false);
  assert.equal(claudeQuotaCurrent('ok', now - QUOTA_STALE_MS - 1, now + 60_000, now), false);
  assert.equal(claudeQuotaCurrent('stale', now, now + 60_000, now), false);
  assert.equal(claudeQuotaCurrent('none', 0, now + 60_000, now), false);
});
