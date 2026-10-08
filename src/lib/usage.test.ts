import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  NO_BRANCH,
  branchCommits,
  branchMenuGroups,
  byBranch,
  byModel,
  byTool,
  filterPrompts,
  fmtCompact,
  niceTicks,
  rangeStart,
  timeline,
  toolOf,
  topFiles,
  totals,
} from './usage.ts';
import type { UsagePrompt, UsageReport, UsageRepo } from '@/store';

const DAY = 86_400_000;
const NOW = new Date(2026, 8, 25, 15, 0).getTime();

let seq = 0;
const prompt = (p: Partial<UsagePrompt>): UsagePrompt => ({
  id: String(++seq),
  source: 'claude',
  at: NOW,
  text: 'do it',
  branch: 'main',
  folder: 0,
  head: null,
  model: null,
  input: 0,
  output: 0,
  cacheRead: 0,
  cacheWrite: 0,
  requests: 0,
  tallied: false,
  files: [],
  commit: null,
  ...p,
});

const repos: UsageRepo[] = [
  {
    folder: 0,
    isRepo: true,
    current: 'feature/login',
    default: 'main',
    branches: [
      {
        name: 'main',
        at: NOW,
        current: false,
        default: true,
        merged: false,
        commits: 9,
        recent: ['m1'],
      },
      {
        name: 'feature/login',
        at: NOW,
        current: true,
        default: false,
        merged: false,
        commits: 3,
        recent: ['c3', 'c2', 'c1'],
      },
      {
        name: 'fix/typo',
        at: NOW,
        current: false,
        default: false,
        merged: true,
        commits: 0,
        recent: [],
      },
    ],
  },
];

const report = (prompts: UsagePrompt[]): UsageReport => ({
  generatedAt: NOW,
  countedFrom: null,
  folders: ['/w/app'],
  paths: ['src/login.ts', 'src/app.ts', 'README.md'],
  prompts,
  repos,
  commits: {
    c1: { short: 'c1', subject: 'Login form', at: NOW - 3 * DAY, folder: 0, files: 2 },
    c2: { short: 'c2', subject: 'By hand', at: NOW - 2 * DAY, folder: 0, files: 1 },
    c3: { short: 'c3', subject: 'Validation', at: NOW - DAY, folder: 0, files: 1 },
    m1: { short: 'm1', subject: 'Main work', at: NOW - DAY, folder: 0, files: 1 },
  },
});

const sample = () => [
  prompt({
    source: 'claude',
    branch: 'feature/login',
    at: NOW - 4 * DAY,
    model: 'claude-opus-5-5',
    input: 10,
    output: 100,
    cacheRead: 1000,
    cacheWrite: 50,
    requests: 3,
    tallied: true,
    files: [
      [0, 0, 40, 2, 0],
      [1, 0, 5, 5, 0],
    ],
    commit: 'c1',
  }),
  prompt({
    source: 'cursor',
    branch: 'feature/login',
    at: NOW - 1.5 * DAY,
    files: [[0, 0, 3, 1, 0]],
    commit: 'c3',
  }),
  prompt({
    source: 'codex',
    branch: 'feature/login',
    at: NOW - 0.5 * DAY,
    model: 'gpt-6-luna',
    input: 5,
    output: 20,
    requests: 1,
    tallied: true,
    files: [[1, 0, 8, 0, 0]],
  }),
  // a question, no files
  prompt({ source: 'claude', branch: 'feature/login', at: NOW - 0.2 * DAY, tallied: true }),
  // every change reverted
  prompt({ source: 'claude', branch: 'main', at: NOW - 10 * DAY, files: [[2, 0, 9, 9, 1]] }),
  prompt({ source: 'antigravity', branch: null, folder: null, at: NOW - 40 * DAY }),
];

test('totals count kept code, distinct files and the commits that carried it', () => {
  const t = totals(sample());
  assert.equal(t.prompts, 6);
  assert.equal(t.tallied, 3);
  assert.equal(t.tokens, 10 + 100 + 1000 + 50 + 5 + 20);
  assert.equal(t.requests, 4);
  assert.deepEqual([t.added, t.removed], [40 + 5 + 3 + 8, 2 + 5 + 1]);
  assert.equal(t.files, 2, 'login.ts and app.ts; the reverted README is not kept code');
  assert.equal(t.reverted, 1);
  assert.equal(t.changed, 3);
  assert.equal(t.committed, 2);
  assert.equal(t.commits, 2);
});

test('the range counts today as one of its days', () => {
  assert.equal(rangeStart('7d', NOW), new Date(2026, 8, 19).getTime());
  const f = (range: '7d' | '30d' | 'all') =>
    filterPrompts(sample(), { range, tool: 'all', branch: 'all' }, NOW).length;
  assert.equal(f('7d'), 4);
  assert.equal(f('30d'), 5);
  assert.equal(f('all'), 6);
  const onBranch = filterPrompts(
    sample(),
    { range: 'all', tool: 'claude', branch: '0\0feature/login' },
    NOW
  );
  assert.equal(onBranch.length, 2);
  const noBranch = filterPrompts(sample(), { range: 'all', tool: 'all', branch: NO_BRANCH }, NOW);
  assert.deepEqual(
    noBranch.map(p => p.source),
    ['antigravity']
  );
});

test('tools come in their fixed order, whatever is filtered', () => {
  assert.deepEqual(
    byTool(sample()).map(r => r.tool),
    ['claude', 'codex', 'cursor', 'antigravity']
  );
  assert.equal(toolOf(' Claude '), 'claude');
  assert.equal(toolOf('claude-desktop'), 'other');
  // dropping codex does not reorder (or recolor) the rest
  assert.deepEqual(
    byTool(sample().filter(p => p.source !== 'codex')).map(r => r.tool),
    ['claude', 'cursor', 'antigravity']
  );
});

test('models: heaviest first, prompts without a model left out', () => {
  assert.deepEqual(
    byModel(sample()).map(r => [r.model, r.tool, r.tokens]),
    [
      ['claude-opus-5-5', 'claude', 1160],
      ['gpt-6-luna', 'codex', 25],
    ]
  );
});

test('branches: newest activity first, git state attached, no-branch last', () => {
  const rows = byBranch(sample(), repos);
  assert.deepEqual(
    rows.map(r => r.key),
    ['0\0feature/login', '0\0main', NO_BRANCH]
  );
  const feature = rows[0];
  assert.equal(feature.totals.prompts, 4);
  assert.equal(feature.status.current, true);
  assert.equal(feature.status.commits, 3);
  assert.deepEqual(
    feature.tools.map(t => t.tool),
    ['claude', 'codex', 'cursor']
  );
  assert.equal(rows[1].status.default, true);
  assert.deepEqual(rows[0].status.folders, [0]);
  assert.equal(rows[2].status.exists, false);
  // a merged branch with no prompts in range simply is not a row
  assert.ok(!rows.some(r => r.key.endsWith('\0fix/typo') || r.key === 'fix/typo'));
});

test('the same branch name in two repos stays two branches', () => {
  const two: UsageRepo[] = [
    repos[0],
    {
      folder: 1,
      isRepo: true,
      current: 'main',
      default: 'main',
      branches: [
        {
          name: 'main',
          at: NOW,
          current: true,
          default: true,
          merged: false,
          commits: 1,
          recent: ['s1'],
        },
      ],
    },
  ];
  const ps = [
    prompt({ branch: 'main', folder: 0, at: NOW }),
    prompt({ branch: 'main', folder: 1, at: NOW - DAY }),
  ];
  const rows = byBranch(ps, two);
  assert.deepEqual(
    rows.map(r => r.key),
    ['0\0main', '1\0main']
  );
  assert.equal(rows[0].status.current, false);
  assert.equal(rows[1].status.current, true);
  assert.deepEqual(rows[0].status.folders, [0]);
  assert.deepEqual(rows[1].status.folders, [1]);
});

test('a repository with no prompts still shows, on the branch it is on', () => {
  const idle: UsageRepo = {
    folder: 2,
    isRepo: true,
    current: 'esp-dev',
    default: 'main',
    branches: [
      {
        name: 'esp-dev',
        at: NOW,
        current: true,
        default: false,
        merged: false,
        commits: 1,
        recent: [],
      },
      {
        name: 'main',
        at: NOW,
        current: false,
        default: true,
        merged: false,
        commits: 0,
        recent: [],
      },
    ],
  };
  const all = [...repos, idle];
  const groups = branchMenuGroups(byBranch(sample(), all), all);
  assert.deepEqual(
    groups.map(g => g.folder),
    [0, 2]
  );
  assert.deepEqual(groups[1].rows, [
    { key: '2\0esp-dev', name: 'esp-dev', prompts: 0, current: true },
  ]);
  assert.ok(groups[0].rows.every(r => r.prompts > 0));
});

test("a branch's story: commits with their prompts, then what is not committed", () => {
  const ps = sample().filter(p => p.branch === 'feature/login');
  const row = byBranch(ps, repos)[0];
  const story = branchCommits(ps, row.status, report(ps));
  assert.deepEqual(
    story.commits.map(c => [c.short, c.prompts.length]),
    [
      ['c3', 1],
      ['c2', 0],
      ['c1', 1],
    ]
  );
  assert.equal(story.commits[2].totals.added, 45);
  assert.deepEqual(
    story.pending.map(p => p.source),
    ['codex']
  );
  assert.equal(story.chats, 1);
});

test('timeline: every day present, prompts in their own day, per tool', () => {
  const { unit, buckets } = timeline(sample(), '7d', NOW);
  assert.equal(unit, 'day');
  assert.equal(buckets.length, 7);
  assert.equal(buckets[0].start, new Date(2026, 8, 19).getTime());
  const sum = buckets.reduce((n, b) => n + b.total.prompts, 0);
  assert.equal(sum, 4, 'only the prompts inside the range');
  // codex at 03:00 and the question at 10:12 are both today's
  const today = buckets[6];
  assert.equal(today.total.prompts, 2);
  assert.deepEqual(Object.keys(today.tools).sort(), ['claude', 'codex']);
  // Sep 24 03:00 (NOW - 1.5 days) is cursor's
  assert.equal(buckets[5].tools.cursor?.prompts, 1);
  // all time over 40 days is still daily; a longer span goes weekly then monthly
  assert.equal(timeline(sample(), 'all', NOW).unit, 'day');
  assert.equal(timeline([prompt({ at: NOW - 100 * DAY })], 'all', NOW).unit, 'week');
  assert.equal(timeline([prompt({ at: NOW - 400 * DAY })], 'all', NOW).unit, 'month');
  const weekly = timeline([prompt({ at: NOW - 100 * DAY }), prompt({ at: NOW })], 'all', NOW);
  assert.equal(new Date(weekly.buckets[0].start).getDay(), 1, 'weeks start on Monday');
  assert.equal(
    weekly.buckets.reduce((n, b) => n + b.total.prompts, 0),
    2
  );
});

test('top files by lines changed, reverted work left out', () => {
  const rows = topFiles(sample(), report(sample()));
  assert.deepEqual(
    rows.map(r => [r.path, r.prompts, r.added, r.removed, r.tools.join(',')]),
    [
      ['src/login.ts', 2, 43, 3, 'claude,cursor'],
      ['src/app.ts', 2, 13, 5, 'claude,codex'],
    ]
  );
});

test('number formatting and axis ticks', () => {
  assert.equal(fmtCompact(1284), '1,284');
  assert.equal(fmtCompact(12_900), '12.9k');
  assert.equal(fmtCompact(4_200_000), '4.2M');
  assert.deepEqual(niceTicks(730), [0, 200, 400, 600, 800]);
  assert.deepEqual(niceTicks(900), [0, 250, 500, 750, 1000]);
  assert.deepEqual(niceTicks(3), [0, 1, 2, 3]);
  assert.deepEqual(niceTicks(0), [0, 1]);
});
