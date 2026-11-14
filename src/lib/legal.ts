/** In-app permission copy. Policies at openprompt.tech; bump LEGAL_UPDATED on change. */

export const LEGAL_UPDATED = '2026-08-15';
export const PRIVACY_URL = 'https://openprompt.tech/privacy';
export const TERMS_URL = 'https://openprompt.tech/terms';

/** What to know before relying on the app, shown with the agreement at onboarding. */
export const LIMITATIONS: string[] = [
  'AI output can be wrong. Generated commit messages and rewritten prompts may contain mistakes or confident-sounding claims that are simply false. Review everything before you rely on it.',
  'Your AI tools (Claude, Codex, Cursor, Antigravity, Copilot) run under your own accounts and licences. What they send, retain, and charge for is governed by that vendor, not by OpenPrompt.',
  'File and prompt monitoring is best effort. OpenPrompt can miss a prompt, attribute one to the wrong project, or record a change late - it is a record of your work, not an audit log.',
  'Nothing here is professional advice. OpenPrompt does not review your code for security, licensing, or compliance.',
];

// ---- permissions (see src-tauri/src/permissions.rs for the gate) ----

export type PermissionKind = 'project' | 'ide';

/** What one permission prompt says: what is being allowed, and what it means. */
export type PermissionCopy = {
  title: string;
  /** One line under the title - the ask, in plain terms. */
  summary: string;
  /** Exactly what this permission allows, itemised. */
  allows: string[];
  /** What can go wrong with it. */
  caveats: string[];
  /** The button that grants it. */
  action: string;
};

/** Per-permission prompt copy: what it allows and what can go wrong. */
export const PERMISSION_COPY: Record<PermissionKind, PermissionCopy> = {
  project: {
    title: 'Allow OpenPrompt to work on this project',
    summary:
      'Read the files in this project’s folders, and put them back when you revert a change.',
    allows: [
      'Read file paths and contents inside this project’s folders, to attribute prompts and track changes',
      'Create, change, and delete files there when you revert a prompt or one of its files',
    ],
    caveats: [
      'Nothing outside this project’s folders is read.',
      'A revert puts a file back as it was before the prompt. Files changed again since are skipped.',
    ],
    action: 'Allow for this project',
  },
  ide: {
    title: 'Allow monitoring your AI tools’ files',
    summary:
      'OpenPrompt reads the local files your AI IDEs and CLI tools write, so prompts you type there are captured into your projects.',
    allows: [
      'Watch the chat and session files Cursor, Claude, Codex, Antigravity, VS Code and Copilot CLI keep on this machine',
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
