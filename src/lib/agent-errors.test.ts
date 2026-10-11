import assert from 'node:assert/strict';
import { test } from 'node:test';
import { friendlyAgentError, manualCommand, signInCommand } from './agent-errors.ts';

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

test('the command to run by hand is read off an install or uninstall error', () => {
  assert.equal(
    manualCommand(
      'Your system blocked installing Claude.\n\nexit status: 243\ncode EACCES\nTo install it by hand, run: npm install -g @anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp'
    ),
    'npm install -g @anthropic-ai/claude-code @agentclientprotocol/claude-agent-acp'
  );
  assert.equal(
    manualCommand(
      'Your system blocked uninstalling Copilot.\n\nexit status: 1\nTo remove it by hand, run: npm uninstall -g @github/copilot'
    ),
    'npm uninstall -g @github/copilot'
  );
  // a restart or a path to delete is not a command to paste
  assert.equal(
    manualCommand(
      'Claude installed. Restart OpenPrompt to connect it.\n\nInstalled with: npm install -g x'
    ),
    null
  );
  assert.equal(
    manualCommand(
      'Your system blocked uninstalling Cursor.\n\nTo remove it by hand, delete: /Users/x/.local/bin/cursor-agent'
    ),
    null
  );
  assert.equal(manualCommand('Claude needs Node.js. Install it from nodejs.org first.'), null);
});

test('sign-in command per CLI', () => {
  assert.equal(signInCommand('cursor', 'cursor-agent'), 'cursor-agent login');
  assert.equal(signInCommand('claude', 'claude'), 'claude');
});
