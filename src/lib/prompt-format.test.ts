import assert from 'node:assert/strict';
import { test } from 'node:test';
import { capturePromptIsWide, segmentPrompt } from './prompt-format.ts';

test('a short prompt stays one line of prose', () => {
  assert.deepEqual(segmentPrompt('fix the login bug'), [
    { kind: 'text', text: 'fix the login bug' },
  ]);
  assert.equal(capturePromptIsWide('fix the login bug'), false);
});

test('line breaks in prose are kept', () => {
  const blocks = segmentPrompt('first line\nsecond line\n\nthird');
  assert.deepEqual(blocks, [{ kind: 'text', text: 'first line\nsecond line\n\nthird' }]);
  assert.equal(capturePromptIsWide('first line\nsecond line'), true);
});

test('pasted code becomes a code block and the words around it stay prose', () => {
  const blocks = segmentPrompt(
    'got error for code\n\n<pasted_content id="f4bd">\n#include <WiFi.h>\n#define X 1\n</pasted_content id="f4bd">\n\nplease look'
  );
  assert.deepEqual(blocks, [
    { kind: 'text', text: 'got error for code' },
    { kind: 'code', text: '#include <WiFi.h>\n#define X 1' },
    { kind: 'text', text: 'please look' },
  ]);
});

test('a code selection keeps its file path as the label', () => {
  const blocks = segmentPrompt(
    '<code_selection path="src/App.tsx" lines="1-2">\nexport {}\n</code_selection>'
  );
  assert.deepEqual(blocks, [{ kind: 'code', text: 'export {}', label: 'src/App.tsx' }]);
});

test('fenced code stays code, including a path citation', () => {
  const blocks = segmentPrompt('see this\n\n```12:40:src/App.tsx\nconst x = 1;\n```\n\nthanks');
  assert.deepEqual(blocks, [
    { kind: 'text', text: 'see this' },
    { kind: 'code', text: 'const x = 1;', label: 'src/App.tsx' },
    { kind: 'text', text: 'thanks' },
  ]);
});

test('a fence inside a paste is not split out of the paste', () => {
  const blocks = segmentPrompt('<pasted_content>\n```\ncode\n```\n</pasted_content>');
  assert.deepEqual(blocks, [{ kind: 'code', text: '```\ncode\n```' }]);
});

test('a system reminder is a note, not part of the prompt', () => {
  const blocks = segmentPrompt(
    '<system-reminder>\nWorktree path: C:\\repo\\app\n</system-reminder>\n\nfix the sidebar'
  );
  assert.deepEqual(blocks, [
    { kind: 'note', text: 'Worktree path: C:\\repo\\app' },
    { kind: 'text', text: 'fix the sidebar' },
  ]);
});

test('several folder mentions on one line stay separate paths', () => {
  assert.deepEqual(
    segmentPrompt(
      '@"C:\\Users\\codegen\\Desktop\\ESP-Dash/" @"C:\\Users\\codegen\\Desktop\\ESP-DASH\\app/"'
    ),
    [
      { kind: 'path', text: 'C:\\Users\\codegen\\Desktop\\ESP-Dash/' },
      { kind: 'path', text: 'C:\\Users\\codegen\\Desktop\\ESP-DASH\\app/' },
    ]
  );
});

test('a file path on its own line is a path, a sentence is not', () => {
  const blocks = segmentPrompt(
    '@"C:\\Users\\codegen\\Desktop\\GitHub\\clavda\\ClavdaOTA/"\ni optimized the code\nsrc/components/App.tsx\nand/or stays\nC:\\foo is the bug'
  );
  assert.deepEqual(blocks, [
    { kind: 'path', text: 'C:\\Users\\codegen\\Desktop\\GitHub\\clavda\\ClavdaOTA/' },
    { kind: 'text', text: 'i optimized the code' },
    { kind: 'path', text: 'src/components/App.tsx' },
    { kind: 'text', text: 'and/or stays\nC:\\foo is the bug' },
  ]);
});
