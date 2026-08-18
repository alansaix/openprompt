/** In-app permission copy and agent limitations. Policies live at openprompt.tech; bump LEGAL_UPDATED when they change. */

export const LEGAL_UPDATED = '2026-08-15';
export const PRIVACY_URL = 'https://openprompt.tech/privacy';
export const TERMS_URL = 'https://openprompt.tech/terms';

/** Agent caveats shown at onboarding and each first-time permission grant. */
export const AGENT_LIMITATIONS: string[] = [
  'AI output can be wrong. Generated code, commit messages, and rewritten prompts may contain mistakes, insecure patterns, or confident-sounding claims that are simply false. Review everything before you rely on it.',
  'Agents edit real files. In Agent Mode a coding agent creates, changes, and deletes files in the folders you grant it, and runs commands on your machine. Work in version control and commit before you start, so anything unwanted can be undone.',
  'Local CLI agents (Claude, Codex, Cursor, Antigravity) run under your own accounts and licences. What they send, retain, and charge for is governed by that vendor, not by OpenPrompt.',
  'Hosted agents run on Amazon Bedrock. Model availability, rate limits, and occasional outright failures come with the service; a task can stop midway, and a stopped task can leave partial edits behind.',
  'File and prompt monitoring is best effort. OpenPrompt can miss a prompt, attribute one to the wrong project, or record a change late - it is a record of your work, not an audit log.',
  'Nothing here is professional advice. OpenPrompt does not review your code for security, licensing, or compliance.',
];

// ---- permissions (see src-tauri/src/permissions.rs for the gate) ----

export type PermissionKind = 'project' | 'cli' | 'ide';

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

/** Per-permission prompt copy: what it allows and what can go wrong, shown before the system ask. */
export const PERMISSION_COPY: Record<PermissionKind, PermissionCopy> = {
  project: {
    title: 'Allow OpenPrompt to work on this project',
    summary:
      'Read and change files in this project’s folders, and let the agent you chose work on them.',
    allows: [
      'Read file paths and contents inside this project’s folders, to attribute prompts and track changes',
      'Create, change, and delete files there when you revert a change or run an agent',
      'Send those files and your task to the agent you selected, and let it run commands in the project',
    ],
    caveats: [
      'Nothing outside this project’s folders is read.',
      'AI output can be wrong, including code that looks right and is not.',
      'A stopped or failed task can leave partial edits behind - commit your work first.',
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
