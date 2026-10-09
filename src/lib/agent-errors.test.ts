import assert from 'node:assert/strict';
import { test } from 'node:test';
import { friendlyAgentError, signInCommand } from './agent-errors.ts';

test('CLI noise becomes a few plain words', () => {
  assert.equal(
    friendlyAgentError(
      "models failed: Error: Authentication required. Run 'agent login', pass --api-key/--auth-token, or set CURSOR_API_KEY."
    ),
    'Not signed in.'
  );
  assert.equal(friendlyAgentError('The agent exited: ✘ unknown flag: --acp'), 'Needs an update.');
  assert.equal(friendlyAgentError('The agent timed out.'), 'Took too long to answer.');
  assert.equal(friendlyAgentError('HTTP 429 Too Many Requests'), 'Usage limit reached.');
  assert.equal(
    friendlyAgentError('The agent exited: Error: Cannot find module /Users/x/a.js'),
    "Couldn't start."
  );
});

test('anything else keeps its first sentence, without paths', () => {
  assert.equal(
    friendlyAgentError('Could not read /Users/shan/project/file.ts. More detail here.'),
    'Could not read …'
  );
  assert.equal(friendlyAgentError('Claude needs Node.js.\n\nraw output'), 'Claude needs Node.js.');
  assert.equal(friendlyAgentError('and/or stays'), 'and/or stays');
});

test('sign-in command per CLI', () => {
  assert.equal(signInCommand('cursor', 'cursor-agent'), 'cursor-agent login');
  assert.equal(signInCommand('claude', 'claude'), 'claude');
});
