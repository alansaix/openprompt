/** Pit’s name in full, wherever a short “Pit” could be read as OpenPrompt. */
export const PIT_FULL_NAME = 'Pit (Prompt Information Tracker)';
/** The website and account Pit pushes to and fetches from, like git and a remote. */
export const WEB_NAME = 'OpenPrompt web';

/** In-app permission copy: what each permission prompt says. */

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
    summary: 'Read this project’s files, and restore them on revert.',
    allows: ['Read files in this project’s folders', 'Restore files when you revert'],
    caveats: ['Nothing outside these folders is read.', 'Pit does not upload these files.'],
    action: 'Allow for this project',
  },
  ide: {
    title: 'Allow monitoring your AI tools’ files',
    summary: 'Capture the prompts you type in your AI tools.',
    allows: ['Read your AI tools’ session files on this machine'],
    caveats: ['Prompts stay here unless you push with Pit or use Enhance. Pit sends no code.'],
    action: 'Allow monitoring',
  },
};

/** The store key a grant is recorded under - must match permissions.rs. */
export const permissionKey = (kind: PermissionKind, id?: string): string =>
  kind === 'ide' ? 'ide' : `${kind}:${id ?? ''}`;
