/**
 * What the app tells users, and the permissions it asks for.
 *
 * The privacy policy and terms themselves are **not** here: they are served
 * from openprompt.tech (see `lib/legal.ts` in the openprompt-web repo) and the
 * app links out to them. One copy, kept current in one place.
 *
 * What does live here is the text the app has to show at the moment of asking -
 * the agent limitations on the acceptance step, and the permission prompts.
 * `LEGAL_UPDATED` is the version a user accepts; bump it when the published
 * documents change materially, and everyone is asked to accept again.
 */

export const LEGAL_UPDATED = '2026-08-15';
export const PRIVACY_URL = 'https://openprompt.tech/privacy';
export const TERMS_URL = 'https://openprompt.tech/terms';

/**
 * What the agents can get wrong.
 *
 * Shown on the onboarding acceptance step and at every point where a user first
 * hands over access, because a limitation disclosed only in a document nobody
 * opened is not disclosed.
 */
export const AGENT_LIMITATIONS: string[] = [
  'AI output can be wrong. Generated code, commit messages, and rewritten prompts may contain mistakes, insecure patterns, or confident-sounding claims that are simply false. Review everything before you rely on it.',
  'Agents edit real files. In Agent Mode a coding agent creates, changes, and deletes files in the folders you grant it, and runs commands on your machine. Work in version control and commit before you start, so anything unwanted can be undone.',
  'Local CLI agents (Claude, Codex, Cursor, Antigravity) run under your own accounts and licences. What they send, retain, and charge for is governed by that vendor, not by OpenPrompt.',
  'Hosted agents run on Amazon Bedrock. Model availability, rate limits, and occasional outright failures come with the service; a task can stop midway, and a stopped task can leave partial edits behind.',
  'File and prompt monitoring is best effort. OpenPrompt can miss a prompt, attribute one to the wrong project, or record a change late - it is a record of your work, not an audit log.',
  'Nothing here is professional advice. OpenPrompt does not review your code for security, licensing, or compliance.',
];

// ---- permissions (see src-tauri/src/permissions.rs for the gate) ----

export type PermissionKind = 'folders' | 'agent' | 'cli' | 'ide';

/** What one permission prompt says: what is being allowed, and what it means. */
export type PermissionCopy = {
  title: string;
  /** One line under the title - the ask, in plain terms. */
  summary: string;
  /** Exactly what this permission allows, itemised. */
  allows: string[];
  /** What can go wrong with it, drawn from AGENT_LIMITATIONS where relevant. */
  caveats: string[];
  /** The button that grants it. */
  action: string;
};

/**
 * The prompts, per permission. Written to satisfy the App Store rule that a
 * request explains *why* before the system asks: the user should be able to
 * decide from this text alone, without opening the policy.
 */
export const PERMISSION_COPY: Record<PermissionKind, PermissionCopy> = {
  folders: {
    title: 'Allow access to this project’s folders',
    summary:
      'OpenPrompt needs to read and write inside the folders you picked, on this machine only.',
    allows: [
      'Read file paths and file contents inside these folders, to attribute prompts and track changes',
      'Create, change, and delete files in them when you revert a change or run an agent',
      'Write project context files your IDE reads, when you turn that on',
    ],
    caveats: [
      'Nothing outside these folders is read.',
      'Monitoring is best effort - a prompt or change can be missed or attributed late.',
    ],
    action: 'Allow access',
  },
  agent: {
    title: 'Allow AI-powered changes on this project',
    summary:
      'Agent Mode will read this project’s files and let a coding agent change them to carry out your task.',
    allows: [
      'Send file contents and your task description to the agent you selected',
      'Let that agent create, change, and delete files in this project',
      'Let it run commands in this project’s folders',
    ],
    caveats: [
      'AI output can be wrong, including code that looks right and is not.',
      'A stopped or failed task can leave partial edits behind - commit your work first.',
      'A hosted agent sends this project’s content to Amazon Bedrock; a local CLI sends it to that vendor under your own account.',
    ],
    action: 'Allow for this project',
  },
  cli: {
    title: 'Allow this coding agent to run',
    summary:
      'OpenPrompt will start this CLI on your machine and hand it the project folders you work in.',
    allows: [
      'Start the CLI as a subprocess when a feature needs it',
      'Give it your prompt, project context, and the files it asks for',
      'Let it edit files and run commands in Agent Mode',
    ],
    caveats: [
      'It runs under your own account with that vendor, and their terms, privacy policy, and pricing apply.',
      'Requests made through it never reach OpenPrompt’s servers.',
      'Its output can be wrong - review changes before you keep them.',
    ],
    action: 'Allow',
  },
  ide: {
    title: 'Allow monitoring your IDE’s files',
    summary:
      'OpenPrompt reads the local files your AI IDEs write, so prompts you type there are captured into your projects.',
    allows: [
      'Watch the chat and session files Cursor, Claude, Codex and Antigravity keep on this machine',
      'Read the prompts in them, and attribute each to a project by its folder',
    ],
    caveats: [
      'These files hold what you typed into those tools, including anything you pasted in.',
      'Captured prompts stay on this machine unless you use a hosted feature.',
      'Capture is best effort - prompts can be missed, or attributed to the wrong project.',
    ],
    action: 'Allow monitoring',
  },
};

/** The store key a grant is recorded under - must match permissions.rs. */
export const permissionKey = (kind: PermissionKind, id?: string): string =>
  kind === 'ide' ? 'ide' : `${kind}:${id ?? ''}`;
