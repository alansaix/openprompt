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
import { cn } from '@/lib/utils';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { defaultChoice, ProjectMatchChoice, useProjectMatches } from '@/components/project-devices';
import {
  githubClone,
  githubStatus,
  gitInitRepository,
  gitRepositoryOptions,
  teamCheckFolders,
  type GitHubStatus,
} from '@/store';

/** Keep in sync with create_project max in src-tauri/src/commands.rs */
export const MAX_PROJECT_NAME_LEN = 40;
export const MAX_PROJECT_FOLDERS = 5;

export function CreateProjectDialog({
  open: dialogOpen,
  onOpenChange,
  onCreate,
  initialRoute = '',
  mode = 'project',
  repos = [],
  watched = {},
  initialFolders,
  onAddRepos,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /**
   * `link` is the uid of a project on the user's other devices to join, `''`
   * for a separate one, or undefined when there was nothing to choose.
   */
  onCreate: (name: string, folders: string[], link?: string) => void;
  /** Open straight onto one route's panel - the landing rows point at these. */
  initialRoute?: '' | 'new' | 'existing' | 'clone';
  /**
   * `repo` adds repositories to the list and makes no project: a repository
   * comes first, and a project is made from repositories afterwards.
   */
  mode?: 'project' | 'repo';
  /** Every repository on the OpenPrompt list, whether or not a project monitors it. */
  repos?: string[];
  /** Repository path → the project that already monitors it. */
  watched?: Record<string, string>;
  /** Repositories ticked when the dialog opens. */
  initialFolders?: string[];
  /** Puts them on the list, and answers with what the list calls them. */
  onAddRepos?: (folders: string[]) => Promise<string[]>;
}) {
  // A project is a name and repositories already on the list. Adding a
  // repository is the Repos tab's dialog, not a step of this one.
  const repoMode = mode === 'repo';
  const [name, setName] = React.useState('');
  const [folders, setFolders] = React.useState<string[]>([]);
  /** Set by a Create attempt; the missing-field states clear themselves as fields fill. */
  const [tried, setTried] = React.useState(false);

  const [repo, setRepo] = React.useState('');
  const [cloning, setCloning] = React.useState(false);
  const [cloneError, setCloneError] = React.useState('');
  const [gh, setGh] = React.useState<GitHubStatus | null>(null);
  /** Open panel (`tab`) vs the route that supplied folders (`source`). Don't mix. */
  const [tab, setTab] = React.useState<'' | 'new' | 'existing' | 'clone'>('');
  const [source, setSource] = React.useState<'' | 'new' | 'existing' | 'clone'>('');
  /** The folder being added on the "Add Existing" route, before it is added. */
  const [existingPath, setExistingPath] = React.useState('');
  const [existingError, setExistingError] = React.useState('');
  const [initing, setIniting] = React.useState(false);
  const [initError, setInitError] = React.useState('');
  /** Set only when git had no identity and the account's was used instead. */
  const [initIdentity, setInitIdentity] = React.useState('');
  const [repoName, setRepoName] = React.useState('');
  const [parentDir, setParentDir] = React.useState('');
  const [description, setDescription] = React.useState('');
  const [withReadme, setWithReadme] = React.useState(true);
  // "None" by default, as GitHub Desktop does — the old default named a
  // hand-written "general" template that the full collection has no equivalent of.
  const [ignore, setIgnore] = React.useState('');
  const [license, setLicense] = React.useState('');
  const [options, setOptions] = React.useState<{
    gitignore: string[];
    licenses: string[];
    defaultPath: string;
  } | null>(null);

  // A team that lists its repositories allows only clones of them: no new
  // repository, and Clone picks from the list rather than taking any URL.
  const { repos: listed } = useTeamRules();

  // The same project may already be on another of the user's devices: same
  // name, or a repository in common. Asked, never assumed from the name.
  // Only a project is matched against the account's other devices.
  const found = useProjectMatches(name, repoMode ? [] : folders);
  /** The uid to join, or '' for a separate project. */
  const [choice, setChoice] = React.useState('');
  /** Set once the user picks; until then the choice follows what was found. */
  const [chose, setChose] = React.useState(false);
  React.useEffect(() => {
    const list = found?.suggestions ?? [];
    if (!chose || (choice && !list.some(m => m.uid === choice))) {
      setChoice(defaultChoice(list));
      setChose(false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only when the matches change
  }, [found]);

  React.useEffect(() => {
    if (dialogOpen) setTab(listed && initialRoute === 'new' ? 'clone' : initialRoute);
  }, [dialogOpen, initialRoute, listed]);

  const startWith = (initialFolders ?? []).join('\n');
  React.useEffect(() => {
    if (!dialogOpen || !startWith) return;
    setFolders(startWith.split('\n'));
  }, [dialogOpen, startWith]);

  React.useEffect(() => {
    if (!dialogOpen) return;
    gitRepositoryOptions()
      .then(o => {
        setOptions(o);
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
    setIgnore('');
    setLicense('');
    setTab('');
    setSource('');
    setTried(false);
    setChoice('');
    setChose(false);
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
    if (next.length === 0) setSource('');
  };

  /** Open one route's panel, or close it if already selected. */
  const selectRoute = (next: 'new' | 'existing' | 'clone') => {
    setTab(current => (current === next ? '' : next));
    setInitError('');
    setCloneError('');
    setExistingError('');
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
  const addExisting = async () => {
    const path = existingPath.trim().replace(/[/\\]+$/, '');
    if (!path || takenBy('existing') || folders.length >= MAX_PROJECT_FOLDERS) return;
    if (folders.includes(path)) {
      setExistingError('That folder is already on this project.');
      return;
    }
    if (listed) {
      // said now, on Add, rather than when Create is refused
      try {
        await teamCheckFolders([path]);
      } catch (e) {
        setExistingError(String(e));
        return;
      }
    }
    setFolders(f => [...f, path]);
    setExistingPath('');
    setExistingError('');
    setSource('existing');
    // On the Repos tab this is the add itself, not a draft for the footer button.
    if (repoMode) void onAddRepos?.([path]);
  };

  /** Pick the folder the new repository is created *in*. */
  const chooseParent = async () => {
    const picked = await open({ directory: true, multiple: false, title: 'Local path' });
    if (!picked || Array.isArray(picked)) return;
    setParentDir(picked);
  };

  /** git init with the form's files, then add the new folder to this project. */
  const initRepo = async () => {
    const n = (repoName.trim() || name.trim()).trim();
    if (!n || !parentDir.trim() || initing || takenBy('new')) return;
    if (folders.length >= MAX_PROJECT_FOLDERS) return;
    setIniting(true);
    setInitError('');
    setInitIdentity('');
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
      setName(current => current.trim() || made.name.slice(0, MAX_PROJECT_NAME_LEN));
      setInitIdentity(made.identity ?? '');
      setSource('new');
      if (repoMode) void onAddRepos?.([made.path]);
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
      if (repoMode) void onAddRepos?.([cloned.path]);
    } catch (e) {
      setCloneError(String(e));
    } finally {
      setCloning(false);
    }
  };

  const nameMissing = tried && !name.trim();
  const foldersMissing = tried && folders.length === 0;
  /** Any long-running route is in flight - the dialog stays put until it lands. */
  const busy = cloning || initing;

  /** Create, or show what is still missing. Never silently does nothing. */
  const create = () => {
    if (busy) return;
    setTried(true);
    if (repoMode) {
      if (folders.length === 0) return;
      // Each route already saved its repository. This only closes.
      reset();
      onOpenChange(false);
      return;
    }
    if (!name.trim()) {
      document.getElementById('new-project-name')?.focus();
      return;
    }
    if (folders.length === 0) return;
    onCreate(name.trim(), folders, found ? choice : undefined);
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
          <AlertDialogTitle className="pr-8 text-lg font-semibold">
            {repoMode ? 'Add Repository' : 'Create Project'}
          </AlertDialogTitle>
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

        {/* overflow-y-auto forces overflow-x too, so the invalid ring on a full-width
            input clips at the edges - the negative margin buys it room to draw. */}
        <div className="-mx-1 flex w-[calc(100%+0.5rem)] min-h-0 flex-col gap-4 overflow-y-auto px-1 text-left">
          <div className={cn('flex flex-col gap-4', repoMode && 'hidden')}>
            <Label htmlFor="new-project-name" className="font-normal text-muted-foreground">
              Project Name
            </Label>
            <Input
              id="new-project-name"
              className="h-9"
              autoFocus
              required
              placeholder="e.g. OpenPrompt"
              value={name}
              maxLength={MAX_PROJECT_NAME_LEN}
              aria-invalid={nameMissing}
              aria-describedby={nameMissing ? 'new-project-name-error' : undefined}
              onChange={e => setName(e.target.value.slice(0, MAX_PROJECT_NAME_LEN))}
              onKeyDown={e => {
                if (e.key === 'Enter') create();
              }}
            />
            {nameMissing && (
              <p
                id="new-project-name-error"
                role="alert"
                className="-mt-2 text-xs text-destructive"
              >
                Required
              </p>
            )}
          </div>

          <div className="flex flex-col gap-4">
            <Label className="font-normal text-muted-foreground">
              {repoMode ? 'Repositories' : 'Select Repositories'}{' '}
              <span className="tabular-nums">
                ({folders.length}/{MAX_PROJECT_FOLDERS})
              </span>
            </Label>
            {foldersMissing && (
              <p role="alert" className="-mt-2 text-xs text-destructive">
                {repoMode ? 'Add a folder' : 'Select a repository'}
              </p>
            )}
            {repoMode && source !== '' && (
              <p className="-mt-2 text-xs text-muted-foreground">
                {source === 'new'
                  ? 'Started as a new repository.'
                  : source === 'clone'
                    ? 'Cloned from GitHub.'
                    : 'Using folders you already have.'}{' '}
                Remove the folders below to start this project a different way.
              </p>
            )}
            {!repoMode && repos.length === 0 && (
              <p className="rounded-md border border-dashed px-3 py-2 text-xs text-muted-foreground">
                Add a repository on the Repos tab first. A project only monitors repositories
                already in OpenPrompt.
              </p>
            )}
            {!repoMode && repos.length > 0 && (
              <ul className="flex max-h-40 flex-col divide-y overflow-y-auto rounded-md border">
                {repos.map(r => {
                  const owner = watched[r];
                  const on = folders.includes(r);
                  return (
                    <li key={r}>
                      <label
                        className={cn(
                          'flex items-center gap-2 px-3 py-2 text-sm',
                          owner ? 'text-muted-foreground' : 'cursor-pointer hover:bg-muted/60'
                        )}
                      >
                        <input
                          type="checkbox"
                          className="size-4 shrink-0 accent-primary"
                          checked={on}
                          disabled={!!owner || (!on && folders.length >= MAX_PROJECT_FOLDERS)}
                          onChange={() =>
                            setFolders(on ? folders.filter(x => x !== r) : [...folders, r])
                          }
                        />
                        <span className="min-w-0 flex-1 truncate" title={r}>
                          {r.split(/[/\\]/).filter(Boolean).pop() ?? r}
                        </span>
                        {owner && (
                          <span className="shrink-0 text-xs text-muted-foreground">In {owner}</span>
                        )}
                      </label>
                    </li>
                  );
                })}
              </ul>
            )}
            {/* The routes make or find a repository, so only that dialog shows them. */}
            <div className={cn('flex flex-col gap-2', !repoMode && 'hidden')}>
              <div className="grid min-w-0 grid-cols-3 gap-2">
                {(
                  [
                    [
                      'new',
                      'New Repository',
                      'git init, with a README, .gitignore and licence',
                      FolderPlusIcon,
                    ],
                    [
                      'existing',
                      'Add Existing',
                      'Add a folder you already have, repository or not',
                      PlusIcon,
                    ],
                    ['clone', 'Clone', 'Clone a GitHub repository and add it', GitBranchIcon],
                  ] as const
                ).map(([id, label, title, Icon]) => {
                  const on = tab === id;
                  const locked = id === 'new' && listed !== null;
                  return (
                    <button
                      key={id}
                      type="button"
                      onClick={() => selectRoute(id)}
                      title={locked ? LOCKED_BY_TEAM : title}
                      disabled={locked}
                      aria-pressed={on}
                      className={cn(
                        'flex min-h-9 min-w-0 flex-col items-center justify-center gap-0.5 rounded-lg px-1.5 py-1.5 text-center text-xs font-medium leading-tight disabled:pointer-events-none disabled:opacity-50 sm:flex-row sm:gap-1.5 sm:text-sm',
                        on
                          ? 'bg-primary text-primary-foreground hover:bg-primary/90'
                          : 'bg-muted text-foreground hover:bg-muted/80'
                      )}
                    >
                      <Icon className="size-4 shrink-0" />
                      <span className="max-w-full text-balance">{label}</span>
                    </button>
                  );
                })}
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
                        className="h-9 shrink-0 rounded-lg border border-border bg-background px-3 text-sm font-medium hover:bg-muted disabled:pointer-events-none disabled:opacity-50"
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
                        {/* The name is the template's own file name, as in
                            GitHub Desktop — no separate label table to drift. */}
                        {(options?.gitignore ?? []).map(k => (
                          <option key={k} value={k}>
                            {k}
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
                        {/* Already the licence's own name ("MIT License",
                            "GNU GPLv3"), and already ordered with the featured
                            ones first — render it as the backend sends it. */}
                        {(options?.licenses ?? []).map(k => (
                          <option key={k} value={k}>
                            {k}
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
                  {/* Git had no author of its own, so the account supplied one —
                      say which, rather than commit under a surprise address. */}
                  {initIdentity && (
                    <p className="text-xs text-muted-foreground">
                      Git had no name and email set, so the first commit was authored as{' '}
                      <span className="font-medium">{initIdentity}</span>. This was saved to the new
                      repository only.
                    </p>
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
                          if (e.key === 'Enter') void addExisting();
                        }}
                      />
                      <button
                        type="button"
                        onClick={() => void chooseExisting()}
                        className="h-9 shrink-0 rounded-lg border border-border bg-background px-3 text-sm font-medium hover:bg-muted"
                      >
                        Choose…
                      </button>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void addExisting()}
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
                    {listed
                      ? "Only a clone of one of your team's repositories."
                      : `Any folder works - a repository or not. Add up to ${MAX_PROJECT_FOLDERS}.`}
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

                  {listed ? (
                    listed.length === 0 ? (
                      <p className="text-sm text-muted-foreground">
                        Your team hasn&apos;t listed any repositories yet - ask your team owner to
                        add one.
                      </p>
                    ) : (
                      <select
                        aria-label="Repository"
                        className="h-9 w-full rounded-md border bg-background px-2 text-sm"
                        value={repo}
                        disabled={cloning}
                        onChange={e => setRepo(e.target.value)}
                      >
                        <option value="">Choose one of your team&apos;s repositories</option>
                        {listed.map(r => (
                          <option key={r} value={r}>
                            {r}
                          </option>
                        ))}
                      </select>
                    )
                  ) : (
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
                  )}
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

          {found && (
            <ProjectMatchChoice
              matches={found.suggestions}
              devices={found.devices}
              choice={choice}
              onChoice={uid => {
                setChoice(uid);
                setChose(true);
              }}
            />
          )}
        </div>

        <AlertDialogFooter>
          <AlertDialogCancel className="h-9" disabled={busy} onClick={close}>
            Cancel
          </AlertDialogCancel>
          <AlertDialogAction className="h-9" disabled={busy} onClick={create}>
            {repoMode ? 'Add' : 'Create'}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
