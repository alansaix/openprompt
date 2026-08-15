import * as React from 'react';
import { open } from '@tauri-apps/plugin-dialog';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { FolderPlusIcon, GitBranchIcon, Loader2Icon, PlusIcon, XIcon } from 'lucide-react';
import {
  githubClone,
  githubStatus,
  gitInitRepository,
  gitRepositoryOptions,
  type GitHubStatus,
} from '@/store';

/** Human names for the template keys the backend offers. */
const IGNORE_LABELS: Record<string, string> = {
  general: 'General',
  node: 'Node',
  rust: 'Rust',
  python: 'Python',
  go: 'Go',
};
const LICENSE_LABELS: Record<string, string> = { mit: 'MIT' };

/** Keep in sync with create_project max in src-tauri/src/commands.rs */
export const MAX_PROJECT_NAME_LEN = 40;
export const MAX_PROJECT_FOLDERS = 5;

export function CreateProjectDialog({
  open: dialogOpen,
  onOpenChange,
  onCreate,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreate: (name: string, folders: string[]) => void;
}) {
  const [name, setName] = React.useState('');
  const [folders, setFolders] = React.useState<string[]>([]);

  const [repo, setRepo] = React.useState('');
  const [cloning, setCloning] = React.useState(false);
  const [cloneError, setCloneError] = React.useState('');
  const [gh, setGh] = React.useState<GitHubStatus | null>(null);
  // Starting a repository from scratch: the same details GitHub Desktop asks
  // for, so the folder this project watches arrives already set up.
  /**
   * Which panel is open, and which route the folders actually came from.
   *
   * They are separate on purpose. The three buttons are tabs - always
   * clickable, so anyone can look at what each route offers. `source` is the
   * one that has been *used*, and only it constrains anything: starting a
   * repository, adding folders you already have and cloning are three answers
   * to the same question, so a project takes one. Switching tabs is free;
   * mixing is what the panels refuse, and they say why.
   */
  const [tab, setTab] = React.useState<'' | 'new' | 'existing' | 'clone'>('');
  const [source, setSource] = React.useState<'' | 'new' | 'existing' | 'clone'>('');
  /** The folder being added on the "Add Existing" route, before it is added. */
  const [existingPath, setExistingPath] = React.useState('');
  const [existingError, setExistingError] = React.useState('');
  const [initing, setIniting] = React.useState(false);
  const [initError, setInitError] = React.useState('');
  const [repoName, setRepoName] = React.useState('');
  const [parentDir, setParentDir] = React.useState('');
  const [description, setDescription] = React.useState('');
  const [withReadme, setWithReadme] = React.useState(true);
  const [ignore, setIgnore] = React.useState('general');
  const [license, setLicense] = React.useState('');
  const [options, setOptions] = React.useState<{
    gitignore: string[];
    licenses: string[];
    defaultPath: string;
  } | null>(null);

  React.useEffect(() => {
    if (!dialogOpen) return;
    gitRepositoryOptions()
      .then(o => {
        setOptions(o);
        // The path field starts somewhere sensible rather than empty.
        setParentDir(p => p || o.defaultPath);
      })
      .catch(() => setOptions(null));
  }, [dialogOpen]);

  React.useEffect(() => {
    if (!dialogOpen) return;
    githubStatus()
      .then(setGh)
      .catch(() => setGh(null));
  }, [dialogOpen]);

  const reset = () => {
    setName('');
    setFolders([]);
    setRepo('');
    setExistingPath('');
    setExistingError('');
    setCloneError('');
    setInitError('');
    setRepoName('');
    setDescription('');
    setWithReadme(true);
    setIgnore('general');
    setLicense('');
    setTab('');
    setSource('');
  };

  const close = () => {
    reset();
    onOpenChange(false);
  };

  /** True while another route already provided this project's folders. */
  const takenBy = (r: 'new' | 'existing' | 'clone') => source !== '' && source !== r;
  const SOURCE_LABEL: Record<string, string> = {
    new: 'a new repository',
    existing: 'folders you already have',
    clone: 'a clone',
  };
  /** Shown inside a panel whose route is not the one this project took. */
  const takenNote = (r: 'new' | 'existing' | 'clone') =>
    takenBy(r)
      ? `This project was started with ${SOURCE_LABEL[source]}. Remove the folders below to use this instead.`
      : '';

  /** Drop back to no route once the last folder goes. */
  const removeFolder = (folder: string) => {
    const next = folders.filter(x => x !== folder);
    setFolders(next);
    // The last folder going releases the route, so all three are usable again.
    if (next.length === 0) setSource('');
  };

  /**
   * Show one route's panel. The three are alternatives, so choosing one is a
   * switch rather than a toggle - what is below the buttons always belongs to
   * the open route.
   */
  const selectRoute = (next: 'new' | 'existing' | 'clone') => {
    setTab(current => (current === next ? '' : next));
    setInitError('');
    setCloneError('');
    setExistingError('');
    // The repository is named after the project by default.
    if (next === 'new') setRepoName(r => r || name.trim());
  };

  /** Fill the Local Path field from a folder picker. */
  const chooseExisting = async () => {
    const picked = await open({ directory: true, multiple: false, title: 'Local path' });
    if (!picked || Array.isArray(picked)) return;
    setExistingPath(picked);
    setExistingError('');
  };

  /** Add the folder in the field to this project. */
  const addExisting = () => {
    const path = existingPath.trim().replace(/[/\\]+$/, '');
    if (!path || takenBy('existing') || folders.length >= MAX_PROJECT_FOLDERS) return;
    if (folders.includes(path)) {
      setExistingError('That folder is already on this project.');
      return;
    }
    setFolders(f => [...f, path]);
    setExistingPath('');
    setExistingError('');
    setSource('existing');
  };

  /** Pick the folder the new repository is created *in*. */
  const chooseParent = async () => {
    const picked = await open({ directory: true, multiple: false, title: 'Local path' });
    if (!picked || Array.isArray(picked)) return;
    setParentDir(picked);
  };

  /**
   * Start a repository the project can grow into: a folder, `git init`, the
   * files the form asked for, and one commit holding them - then add it as this
   * project's folder.
   */
  const initRepo = async () => {
    const n = (repoName.trim() || name.trim()).trim();
    if (!n || !parentDir.trim() || initing || takenBy('new')) return;
    if (folders.length >= MAX_PROJECT_FOLDERS) return;
    setIniting(true);
    setInitError('');
    try {
      const made = await gitInitRepository({
        name: n,
        parentDir: parentDir.trim(),
        description: description.trim(),
        readme: withReadme,
        gitignore: ignore,
        license,
      });
      setFolders(f => (f.includes(made.path) ? f : [...f, made.path]));
      // The project takes the repository's name unless one was typed already.
      setName(current => current.trim() || made.name.slice(0, MAX_PROJECT_NAME_LEN));
      setSource('new');
    } catch (e) {
      setInitError(String(e));
    } finally {
      setIniting(false);
    }
  };

  const clone = async () => {
    const r = repo.trim();
    if (!r || cloning || takenBy('clone') || folders.length >= MAX_PROJECT_FOLDERS) return;
    const dest = await open({ directory: true, multiple: false, title: 'Clone into folder' });
    if (!dest || Array.isArray(dest)) return;
    setCloning(true);
    setCloneError('');
    try {
      const cloned = await githubClone(r, dest);
      setFolders(f =>
        f.includes(cloned.path) || f.length >= MAX_PROJECT_FOLDERS ? f : [...f, cloned.path]
      );
      setName(n => n.trim() || cloned.name.slice(0, MAX_PROJECT_NAME_LEN));
      setRepo('');
      setSource('clone');
    } catch (e) {
      setCloneError(String(e));
    } finally {
      setCloning(false);
    }
  };

  const canCreate =
    name.trim().length > 0 && name.trim().length <= MAX_PROJECT_NAME_LEN && folders.length > 0;
  /** Any long-running route is in flight - the dialog stays put until it lands. */
  const busy = cloning || initing;

  const create = () => {
    if (!canCreate) return;
    onCreate(name.trim(), folders);
    reset();
    onOpenChange(false);
  };

  return (
    <AlertDialog
      open={dialogOpen}
      onOpenChange={next => {
        if (next) onOpenChange(true);
      }}
    >
      <AlertDialogContent className="grid max-h-[calc(100dvh-2rem)] w-[calc(100vw-1.5rem)] grid-rows-[auto_minmax(0,1fr)_auto] gap-5 overflow-hidden sm:!max-w-lg">
        <AlertDialogHeader className="relative w-full place-items-start text-left">
          <AlertDialogTitle className="pr-8 text-lg font-semibold">Create Project</AlertDialogTitle>
          <button
            type="button"
            className="absolute top-0 right-0 rounded-md p-1 text-muted-foreground hover:bg-muted hover:text-foreground disabled:pointer-events-none disabled:opacity-50"
            aria-label="Close"
            disabled={busy}
            onClick={close}
          >
            <XIcon className="size-4" />
          </button>
        </AlertDialogHeader>

        <div className="flex w-full min-h-0 flex-col gap-4 overflow-y-auto text-left">
          <div className="flex flex-col gap-4">
            <Label htmlFor="new-project-name" className="font-normal text-muted-foreground">
              Project Name
            </Label>
            <Input
              id="new-project-name"
              className="h-9"
              autoFocus
              placeholder="e.g. OpenPrompt"
              value={name}
              maxLength={MAX_PROJECT_NAME_LEN}
              onChange={e => setName(e.target.value.slice(0, MAX_PROJECT_NAME_LEN))}
              onKeyDown={e => {
                if (e.key === 'Enter' && canCreate) create();
              }}
            />
          </div>

          <div className="flex flex-col gap-4">
            <Label className="font-normal text-muted-foreground">
              Select Folder(s){' '}
              <span className="tabular-nums">
                ({folders.length}/{MAX_PROJECT_FOLDERS})
              </span>
            </Label>
            {source !== '' && (
              <p className="-mt-2 text-xs text-muted-foreground">
                {source === 'new'
                  ? 'Started as a new repository.'
                  : source === 'clone'
                    ? 'Cloned from GitHub.'
                    : 'Using folders you already have.'}{' '}
                Remove the folders below to start this project a different way.
              </p>
            )}
            <div className="flex flex-col gap-2">
              <div className="grid min-w-0 grid-cols-3 gap-2">
                <button
                  type="button"
                  onClick={() => selectRoute('new')}
                  title="git init, with a README, .gitignore and licence"
                  aria-pressed={tab === 'new'}
                  className="flex h-9 min-w-0 items-center justify-center gap-1.5 rounded-lg bg-muted px-1.5 text-sm font-medium text-foreground transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-40"
                >
                  <FolderPlusIcon className="size-4 shrink-0" />
                  <span className="truncate">New Repository</span>
                </button>
                <button
                  type="button"
                  onClick={() => selectRoute('existing')}
                  title="Add a folder you already have, repository or not"
                  aria-pressed={tab === 'existing'}
                  className="flex h-9 min-w-0 items-center justify-center gap-1.5 rounded-lg bg-muted px-1.5 text-sm font-medium text-foreground transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-40"
                >
                  <PlusIcon className="size-4 shrink-0" />
                  <span className="truncate">Add Existing</span>
                </button>
                <button
                  type="button"
                  onClick={() => selectRoute('clone')}
                  title="Clone a GitHub repository and add it"
                  aria-pressed={tab === 'clone'}
                  className="flex h-9 min-w-0 items-center justify-center gap-1.5 rounded-lg bg-muted px-1.5 text-sm font-medium text-foreground transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-40"
                >
                  <GitBranchIcon className="size-4 shrink-0" />
                  <span className="truncate">Clone</span>
                </button>
              </div>
              {tab === 'new' && (
                <div className="space-y-3 rounded-lg border bg-muted/40 p-3">
                  {takenNote('new') && (
                    <p className="rounded-md border border-dashed px-3 py-2 text-xs text-muted-foreground">
                      {takenNote('new')}
                    </p>
                  )}

                  <div className="space-y-1.5">
                    <Label htmlFor="repo-name" className="text-xs text-muted-foreground">
                      Name
                    </Label>
                    <Input
                      id="repo-name"
                      className="h-9"
                      placeholder="repository name"
                      value={repoName}
                      disabled={initing}
                      onChange={e => setRepoName(e.target.value)}
                    />
                  </div>

                  <div className="space-y-1.5">
                    <Label htmlFor="repo-path" className="text-xs text-muted-foreground">
                      Local Path
                    </Label>
                    <div className="flex gap-2">
                      <Input
                        id="repo-path"
                        className="h-9 min-w-0 flex-1"
                        placeholder="repository path"
                        value={parentDir}
                        disabled={initing}
                        onChange={e => setParentDir(e.target.value)}
                      />
                      <button
                        type="button"
                        onClick={() => void chooseParent()}
                        disabled={initing}
                        className="h-9 shrink-0 rounded-lg bg-muted px-3 text-sm font-medium transition-colors hover:bg-muted/80 disabled:pointer-events-none disabled:opacity-50"
                      >
                        Choose…
                      </button>
                    </div>
                  </div>

                  <div className="space-y-1.5">
                    <Label htmlFor="repo-description" className="text-xs text-muted-foreground">
                      Description
                    </Label>
                    <Input
                      id="repo-description"
                      className="h-9"
                      value={description}
                      disabled={initing}
                      onChange={e => setDescription(e.target.value)}
                    />
                  </div>

                  <label className="flex items-center gap-2 text-sm">
                    <input
                      type="checkbox"
                      className="size-4"
                      checked={withReadme}
                      disabled={initing}
                      onChange={e => setWithReadme(e.target.checked)}
                    />
                    Initialize this repository with a README
                  </label>

                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <div className="space-y-1.5">
                      <Label htmlFor="repo-ignore" className="text-xs text-muted-foreground">
                        Git Ignore
                      </Label>
                      <select
                        id="repo-ignore"
                        className="h-9 w-full rounded-md border bg-background px-2 text-sm"
                        value={ignore}
                        disabled={initing}
                        onChange={e => setIgnore(e.target.value)}
                      >
                        <option value="">None</option>
                        {(options?.gitignore ?? []).map(k => (
                          <option key={k} value={k}>
                            {IGNORE_LABELS[k] ?? k}
                          </option>
                        ))}
                      </select>
                    </div>
                    <div className="space-y-1.5">
                      <Label htmlFor="repo-license" className="text-xs text-muted-foreground">
                        License
                      </Label>
                      <select
                        id="repo-license"
                        className="h-9 w-full rounded-md border bg-background px-2 text-sm"
                        value={license}
                        disabled={initing}
                        onChange={e => setLicense(e.target.value)}
                      >
                        <option value="">None</option>
                        {(options?.licenses ?? []).map(k => (
                          <option key={k} value={k}>
                            {LICENSE_LABELS[k] ?? k.toUpperCase()}
                          </option>
                        ))}
                      </select>
                    </div>
                  </div>

                  <button
                    type="button"
                    onClick={() => void initRepo()}
                    disabled={
                      takenBy('new') ||
                      folders.length >= MAX_PROJECT_FOLDERS ||
                      !(repoName.trim() || name.trim()) ||
                      !parentDir.trim() ||
                      initing
                    }
                    className="flex h-9 w-full items-center justify-center gap-2 rounded-lg bg-primary text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                  >
                    {initing ? (
                      <>
                        <Loader2Icon className="size-4 animate-spin" />
                        Creating…
                      </>
                    ) : (
                      'Create Repository'
                    )}
                  </button>
                  {initError && (
                    <p className="text-sm whitespace-pre-line text-destructive">{initError}</p>
                  )}
                </div>
              )}
              {tab === 'existing' && (
                <div className="space-y-3 rounded-lg border bg-muted/40 p-3">
                  {takenNote('existing') && (
                    <p className="rounded-md border border-dashed px-3 py-2 text-xs text-muted-foreground">
                      {takenNote('existing')}
                    </p>
                  )}

                  <div className="space-y-1.5">
                    <Label htmlFor="existing-path" className="text-xs text-muted-foreground">
                      Local Path
                    </Label>
                    <div className="flex gap-2">
                      <Input
                        id="existing-path"
                        className="h-9 min-w-0 flex-1"
                        placeholder="repository path"
                        value={existingPath}
                        onChange={e => setExistingPath(e.target.value)}
                        onKeyDown={e => {
                          if (e.key === 'Enter') addExisting();
                        }}
                      />
                      <button
                        type="button"
                        onClick={() => void chooseExisting()}
                        className="h-9 shrink-0 rounded-lg bg-muted px-3 text-sm font-medium transition-colors hover:bg-muted/80"
                      >
                        Choose…
                      </button>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={addExisting}
                    disabled={
                      takenBy('existing') ||
                      !existingPath.trim() ||
                      folders.length >= MAX_PROJECT_FOLDERS
                    }
                    className="flex h-9 w-full items-center justify-center rounded-lg bg-primary text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                  >
                    Add Repository
                  </button>
                  {existingError && <p className="text-sm text-destructive">{existingError}</p>}
                  <p className="text-xs text-muted-foreground">
                    Any folder works - a repository or not. Add up to {MAX_PROJECT_FOLDERS}.
                  </p>
                </div>
              )}
              {tab === 'clone' && (
                <div className="space-y-2 rounded-lg border bg-muted/40 p-3">
                  {takenNote('clone') && (
                    <p className="rounded-md border border-dashed px-3 py-2 text-xs text-muted-foreground">
                      {takenNote('clone')}
                    </p>
                  )}

                  <Input
                    className="h-9"
                    placeholder="owner/repo or https://github.com/owner/repo"
                    value={repo}
                    disabled={cloning}
                    onChange={e => setRepo(e.target.value)}
                    onKeyDown={e => {
                      if (e.key === 'Enter') void clone();
                    }}
                  />
                  <button
                    type="button"
                    onClick={() => void clone()}
                    disabled={
                      takenBy('clone') ||
                      folders.length >= MAX_PROJECT_FOLDERS ||
                      !repo.trim() ||
                      cloning
                    }
                    className="flex h-9 w-full items-center justify-center gap-2 rounded-lg bg-primary text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:pointer-events-none disabled:opacity-50"
                  >
                    {cloning ? (
                      <>
                        <Loader2Icon className="size-4 animate-spin" />
                        Cloning…
                      </>
                    ) : (
                      'Choose folder & clone'
                    )}
                  </button>
                  {cloneError && <p className="text-sm text-destructive">{cloneError}</p>}
                  <p className="text-xs text-muted-foreground">
                    {gh?.connected
                      ? `Cloning as @${gh.login} - private repositories work.`
                      : 'Public repositories only - connect GitHub in Settings for private ones.'}
                  </p>
                </div>
              )}
              {folders.length > 0 && (
                <ul className="flex max-h-40 shrink-0 flex-col gap-1 overflow-y-auto">
                  {folders.map(f => (
                    <li
                      key={f}
                      className="flex h-9 items-center gap-2 rounded-lg border bg-muted/40 px-3 text-sm"
                    >
                      <span className="truncate" title={f}>
                        {f}
                      </span>
                      <button
                        type="button"
                        className="ml-auto shrink-0 text-muted-foreground hover:text-foreground"
                        title="Remove"
                        onClick={() => removeFolder(f)}
                      >
                        <XIcon className="size-3.5" />
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </div>
        </div>

        <AlertDialogFooter>
          <AlertDialogCancel className="h-9" disabled={busy} onClick={close}>
            Cancel
          </AlertDialogCancel>
          <AlertDialogAction className="h-9" disabled={!canCreate || busy} onClick={create}>
            Create
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
