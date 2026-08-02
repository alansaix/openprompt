import * as React from 'react';
import { toast } from 'sonner';
import {
  CopyIcon,
  FileDiffIcon,
  FolderPlusIcon,
  GitBranchIcon,
  GitCommitVerticalIcon,
  HistoryIcon,
  PlusIcon,
  RefreshCwIcon,
  SparklesIcon,
  StarIcon,
  Trash2Icon,
  Undo2Icon,
  UploadIcon,
} from 'lucide-react';
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from '@/components/ui/empty';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Separator } from '@/components/ui/separator';
import { SidebarTrigger } from '@/components/ui/sidebar';
import { FileDiff } from '@/components/diff-sheet';
import {
  laneColor,
  layoutCommits,
  parseRefs,
  type CommitRef,
  type GraphRow,
} from '@/lib/commit-graph';
import {
  getChanges,
  gitAction,
  gitBranches,
  gitFileDiff,
  gitInfo,
  gitLog,
  githubStatus,
  projectFolders,
  revertPrompt,
  suggestCommit,
  type FileChange,
  type GitBranches,
  type GitCommit,
  type GitFile,
  type GitHubStatus,
  type GitInfo,
  type Project,
  type Prompt,
} from '@/store';

export type WorkspaceTab = 'prompts' | 'changes' | 'history';

const selectClass =
  'h-9 rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30';

const BRANCH_PREFIXES = ['feature', 'fix', 'chore', 'dev', 'release', ''] as const;

const SOURCE_META: Record<string, { label: string; logo: string; invertDark?: boolean }> = {
  claude: { label: 'Claude', logo: '/sources/claude.svg' },
  cursor: { label: 'Cursor', logo: '/sources/cursor.svg', invertDark: true },
  antigravity: { label: 'Antigravity', logo: '/sources/antigravity.svg' },
};

function sourceMeta(source: string) {
  const key = source.trim().toLowerCase();
  return SOURCE_META[key] ?? { label: source || 'Unknown', logo: '' };
}

const STATUS_MARK: Record<GitFile['status'], { mark: string; className: string; label: string }> = {
  added: { mark: 'A', className: 'text-emerald-600 dark:text-emerald-400', label: 'Added' },
  modified: { mark: 'M', className: 'text-amber-600 dark:text-amber-400', label: 'Modified' },
  deleted: { mark: 'D', className: 'text-red-600 dark:text-red-400', label: 'Deleted' },
  renamed: { mark: 'R', className: 'text-sky-600 dark:text-sky-400', label: 'Renamed' },
};

type SourceFilter = 'all' | 'claude' | 'cursor' | 'antigravity';
type DateSort = 'newest' | 'oldest';

type Props = {
  project: Project;
  prompts: (Prompt & { project: string })[];
  tab: WorkspaceTab;
  onTab: (t: WorkspaceTab) => void;
  query: string;
  onQuery: (q: string) => void;
  sourceFilter: SourceFilter;
  onSourceFilter: (s: SourceFilter) => void;
  dateSort: DateSort;
  onDateSort: (d: DateSort) => void;
  favOnly: boolean;
  onFavOnly: (v: boolean) => void;
  onToggleFavorite: (id: string, favorite: boolean) => void;
  hasOlder: boolean;
  loadingOlder: boolean;
  onLoadOlder: () => void;
  scanning: boolean;
  onRescan: () => void;
  onPromptReverted: () => void;
};

/** GitHub Desktop–style workspace: branch bar, Prompts/Changes tabs in the
 *  center, full diff on the right. Replaces the separate repository panel. */
export function ProjectWorkspace({
  project,
  prompts,
  tab,
  onTab,
  query,
  onQuery,
  sourceFilter,
  onSourceFilter,
  dateSort,
  onDateSort,
  favOnly,
  onFavOnly,
  onToggleFavorite,
  hasOlder,
  loadingOlder,
  onLoadOlder,
  scanning,
  onRescan,
  onPromptReverted,
}: Props) {
  const folders = React.useMemo(() => projectFolders(project), [project]);
  const [folder, setFolder] = React.useState(folders[0] ?? '');
  const [info, setInfo] = React.useState<GitInfo | null>(null);
  const [branches, setBranches] = React.useState<GitBranches | null>(null);
  const [commits, setCommits] = React.useState<GitCommit[]>([]);
  const [unticked, setUnticked] = React.useState<ReadonlySet<string>>(new Set());
  const [openPath, setOpenPath] = React.useState('');
  const [diff, setDiff] = React.useState<{
    path: string;
    before: string | null;
    after: string | null;
  } | null>(null);
  const [openCommit, setOpenCommit] = React.useState<GitCommit | null>(null);
  const [selectedPrompt, setSelectedPrompt] = React.useState<Prompt | null>(null);
  const [promptChanges, setPromptChanges] = React.useState<FileChange[]>([]);
  const [promptBusy, setPromptBusy] = React.useState(false);
  const [summary, setSummary] = React.useState('');
  const [description, setDescription] = React.useState('');
  const [busy, setBusy] = React.useState('');
  const [newBranch, setNewBranch] = React.useState<{
    prefix: string;
    name: string;
    from: string;
  } | null>(null);
  const [confirmDiscard, setConfirmDiscard] = React.useState<string[] | null>(null);
  const [gh, setGh] = React.useState<GitHubStatus | null>(null);

  React.useEffect(() => {
    if (!folders.includes(folder)) setFolder(folders[0] ?? '');
  }, [folders, folder]);

  React.useEffect(() => {
    githubStatus()
      .then(setGh)
      .catch(() => setGh({ connected: false }));
  }, []);

  // drop selection when switching projects or folders
  React.useEffect(() => {
    setSelectedPrompt(null);
    setOpenPath('');
    setOpenCommit(null);
    setUnticked(new Set());
    setSummary('');
    setDescription('');
  }, [project.id, folder]);

  const refresh = React.useCallback(() => {
    if (!folder) {
      setInfo(null);
      setBranches(null);
      setCommits([]);
      return;
    }
    gitInfo(folder)
      .then(setInfo)
      .catch(() => setInfo(null));
    gitBranches(folder)
      .then(setBranches)
      .catch(() => setBranches(null));
    gitLog(folder, 50)
      .then(setCommits)
      .catch(() => setCommits([]));
  }, [folder]);

  React.useEffect(() => {
    refresh();
    const t = setInterval(refresh, 5000);
    return () => clearInterval(t);
  }, [refresh]);

  React.useEffect(() => {
    if (!folder || !openPath || (tab !== 'changes' && tab !== 'history')) {
      if (tab !== 'changes') setDiff(null);
      return;
    }
    let live = true;
    gitFileDiff(folder, openPath)
      .then(d => live && setDiff(d))
      .catch(() => live && setDiff(null));
    return () => {
      live = false;
    };
  }, [folder, openPath, info?.changed, tab]);

  const promptId = selectedPrompt?.id;
  React.useEffect(() => {
    if (!promptId) {
      setPromptChanges([]);
      return;
    }
    getChanges(promptId)
      .then(setPromptChanges)
      .catch(() => setPromptChanges([]));
  }, [promptId]);

  const files = info?.files ?? [];
  const staged = files.filter(f => f.staged && !f.untracked);
  const unstaged = files.filter(f => !f.staged || f.untracked);
  const selected = files.map(f => f.path).filter(p => !unticked.has(p));
  const isGithubRemote = /github\.com/i.test(info?.remote ?? '');
  // ahead, or a branch that has never been published
  const canPush = !!info?.isRepo && ((info.ahead ?? 0) > 0 || (!!info.branch && !info.upstream));
  const needsGithub = canPush && isGithubRemote && !gh?.connected;

  const run = async (label: string, fn: () => Promise<unknown>, done?: string) => {
    if (busy) return;
    setBusy(label);
    try {
      await fn();
      if (done) toast(done);
      refresh();
      if (label === 'fetch') {
        const next = await gitInfo(folder).catch(() => null);
        const pushable =
          !!next?.isRepo && ((next.ahead ?? 0) > 0 || (!!next.branch && !next.upstream));
        const remoteIsGh = /github\.com/i.test(next?.remote ?? '');
        if (pushable && remoteIsGh && !gh?.connected) {
          toast.message('Connect GitHub to push', {
            description:
              'Open Settings → GitHub and paste a personal access token with repo scope.',
          });
        }
      }
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy('');
    }
  };

  const commit = () =>
    run(
      'commit',
      async () => {
        const message = description.trim()
          ? `${summary.trim()}\n\n${description.trim()}`
          : summary.trim();
        await gitAction(folder, 'commit', { message, paths: selected });
        setSummary('');
        setDescription('');
        setUnticked(new Set());
        setOpenPath('');
      },
      'Committed'
    );

  const generateMessage = () =>
    run('generate', async () => {
      const s = await suggestCommit(folder, selected);
      setSummary(s.summary);
      setDescription(s.description);
      if (s.source === 'prompts') {
        // Could be "not connected" (the user disconnected it) or a real
        // failure — the backend's reason is the honest thing to show.
        toast.message(
          s.prompts === 0
            ? 'Wrote the message from the file names'
            : 'Wrote the message from the prompts that changed these files',
          { description: s.error }
        );
      }
    });

  const revertSelectedPrompt = () => {
    if (!promptId) return;
    setPromptBusy(true);
    revertPrompt(promptId)
      .then(res => {
        if (res.reverted.length) toast(`Reverted ${res.reverted.length} file(s)`);
        if (res.skipped.length)
          toast.warning(`Skipped (changed since this prompt): ${res.skipped.join(', ')}`);
        return getChanges(promptId).then(setPromptChanges);
      })
      .then(onPromptReverted)
      .catch(e => toast.error(String(e)))
      .finally(() => setPromptBusy(false));
  };

  const branch = info?.branch ?? branches?.current ?? null;
  const isRepo = info?.isRepo === true;

  const tabBtn = (id: WorkspaceTab, label: React.ReactNode) => (
    <button
      type="button"
      className={
        'relative h-11 px-4 text-sm transition-colors ' +
        (tab === id
          ? 'font-medium text-foreground after:absolute after:inset-x-2 after:bottom-0 after:h-0.5 after:bg-primary'
          : 'text-muted-foreground hover:text-foreground')
      }
      onClick={() => onTab(id)}
    >
      {label}
    </button>
  );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* GitHub Desktop–style top bar: sidebar toggle · branch · sync */}
      <div className="flex shrink-0 flex-wrap items-center gap-2.5 border-b px-3 py-3 sm:px-4">
        <SidebarTrigger className="-ml-0.5 shrink-0" />
        <Separator
          orientation="vertical"
          className="mr-0.5 hidden h-4 data-vertical:self-auto sm:block"
        />
        <FolderPicker folders={folders} folder={folder} onFolder={setFolder} />
        {folders.length > 0 && isRepo && (
          <>
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <Button
                    variant="outline"
                    size="sm"
                    className="h-9 gap-2"
                    title="Current branch"
                  />
                }
              >
                <GitBranchIcon />
                <span className="max-w-52 truncate">{branch ?? 'detached HEAD'}</span>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" className="max-h-96 w-72 overflow-y-auto">
                <DropdownMenuItem
                  onClick={() =>
                    setNewBranch({
                      prefix: 'feature',
                      name: '',
                      from: branches?.default ?? branch ?? '',
                    })
                  }
                >
                  <PlusIcon />
                  New branch…
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                {/* Base UI requires labels inside a Group — a bare
                    DropdownMenuLabel throws and blanks the whole app */}
                <DropdownMenuGroup>
                  <DropdownMenuLabel>Local branches</DropdownMenuLabel>
                  {(branches?.local ?? []).map(b => (
                    <DropdownMenuItem
                      key={b.name}
                      onClick={() =>
                        b.name !== branch &&
                        run(
                          'checkout',
                          () => gitAction(folder, 'checkout', { name: b.name }),
                          `On ${b.name}`
                        )
                      }
                    >
                      <GitBranchIcon className={b.name === branch ? 'opacity-100' : 'opacity-30'} />
                      <span className="truncate">{b.name}</span>
                      <span className="ml-auto shrink-0 text-xs text-muted-foreground">{b.at}</span>
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuGroup>
                {(branches?.remote ?? []).length > 0 && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuGroup>
                      <DropdownMenuLabel>Remote branches</DropdownMenuLabel>
                      {(branches?.remote ?? []).slice(0, 20).map(b => (
                        <DropdownMenuItem
                          key={b.name}
                          onClick={() =>
                            run(
                              'checkout',
                              () =>
                                gitAction(folder, 'checkout', {
                                  name: b.name.replace(/^[^/]+\//, ''),
                                }),
                              'Branch checked out'
                            )
                          }
                        >
                          <GitBranchIcon className="opacity-30" />
                          <span className="truncate">{b.name}</span>
                        </DropdownMenuItem>
                      ))}
                    </DropdownMenuGroup>
                  </>
                )}
              </DropdownMenuContent>
            </DropdownMenu>

            <Button
              variant="outline"
              size="sm"
              className="h-9"
              disabled={!!busy}
              title="git fetch --all --prune"
              onClick={() => run('fetch', () => gitAction(folder, 'fetch'), 'Fetched')}
            >
              <RefreshCwIcon className={busy === 'fetch' ? 'animate-spin' : undefined} />
              Fetch origin
            </Button>
            {canPush && (
              <Button
                variant={needsGithub ? 'outline' : 'default'}
                size="sm"
                className="h-9"
                disabled={!!busy}
                title={
                  needsGithub
                    ? 'Connect GitHub in Settings to push'
                    : info?.upstream
                      ? `Push ${info.ahead ?? 0} commit(s)`
                      : 'Publish branch to origin'
                }
                onClick={() => {
                  if (needsGithub) {
                    toast.message('Connect GitHub to push', {
                      description:
                        'Open Settings → GitHub and paste a personal access token with repo scope.',
                    });
                    return;
                  }
                  run(
                    'push',
                    () => gitAction(folder, 'push'),
                    info?.upstream ? 'Pushed' : 'Branch published'
                  );
                }}
              >
                <UploadIcon />
                {needsGithub
                  ? 'Connect GitHub to push'
                  : info?.upstream
                    ? `Push${(info.ahead ?? 0) > 0 ? ` ${info.ahead}` : ''}`
                    : 'Publish branch'}
              </Button>
            )}
            <Badge variant="outline" className="ml-auto shrink-0" title="Uncommitted files">
              {info?.changed ?? 0} uncommitted
            </Badge>
          </>
        )}
        {folders.length > 0 && info && !isRepo && (
          <span className="text-sm text-muted-foreground">Not a git repository</span>
        )}
      </div>

      {/* Prompts | Changes | History */}
      <div className="flex shrink-0 items-center gap-1 border-b px-3">
        {tabBtn('prompts', `Prompts${prompts.length ? ` (${prompts.length})` : ''}`)}
        {tabBtn('changes', `Changes${files.length ? ` (${files.length})` : ''}`)}
        {tabBtn(
          'history',
          <span className="inline-flex items-center gap-2">
            <HistoryIcon className="size-4" />
            History
          </span>
        )}
      </div>

      <div className="flex min-h-0 flex-1">
        {/* Center column */}
        <div className="flex w-full min-w-0 shrink-0 flex-col border-r sm:w-[min(100%,26rem)] lg:w-[28rem] xl:w-[30rem]">
          {tab === 'prompts' ? (
            <PromptsPane
              prompts={prompts}
              selectedId={selectedPrompt?.id ?? ''}
              onSelect={setSelectedPrompt}
              query={query}
              onQuery={onQuery}
              sourceFilter={sourceFilter}
              onSourceFilter={onSourceFilter}
              dateSort={dateSort}
              onDateSort={onDateSort}
              favOnly={favOnly}
              onFavOnly={onFavOnly}
              onToggleFavorite={onToggleFavorite}
              hasOlder={hasOlder}
              loadingOlder={loadingOlder}
              onLoadOlder={onLoadOlder}
              scanning={scanning}
              onRescan={onRescan}
            />
          ) : tab === 'changes' ? (
            <ChangesPane
              files={files}
              staged={staged}
              unstaged={unstaged}
              selected={selected}
              unticked={unticked}
              setUnticked={setUnticked}
              openPath={openPath}
              onOpenPath={setOpenPath}
              summary={summary}
              onSummary={setSummary}
              description={description}
              onDescription={setDescription}
              branch={branch}
              busy={busy}
              onCommit={commit}
              onGenerate={generateMessage}
              onDiscard={() => setConfirmDiscard(selected)}
              isRepo={isRepo}
              hasFolder={folders.length > 0}
            />
          ) : (
            <HistoryPane
              commits={commits}
              openHash={openCommit?.hash ?? ''}
              onSelect={setOpenCommit}
            />
          )}
        </div>

        {/* Right: full diff */}
        <div className="hidden min-h-0 min-w-0 flex-1 flex-col overflow-hidden sm:flex">
          {tab === 'prompts' ? (
            <PromptDiffPane
              prompt={selectedPrompt}
              changes={promptChanges}
              busy={promptBusy}
              onCopy={() =>
                selectedPrompt &&
                navigator.clipboard
                  .writeText(selectedPrompt.text)
                  .then(() => toast('Copied to clipboard'))
                  .catch(() => {})
              }
              onRevert={revertSelectedPrompt}
            />
          ) : tab === 'changes' ? (
            <div className="min-h-0 flex-1 overflow-y-auto p-6">
              {diff ? (
                <FileDiff change={diff} />
              ) : (
                <p className="pt-4 text-sm text-muted-foreground">
                  {files.length === 0
                    ? 'No local changes — the working tree is clean.'
                    : 'Select a file to see what changed since the last commit.'}
                </p>
              )}
            </div>
          ) : (
            <CommitDetailPane commit={openCommit} />
          )}
        </div>
      </div>

      <AlertDialog open={newBranch !== null} onOpenChange={o => !o && setNewBranch(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>New branch</AlertDialogTitle>
            <AlertDialogDescription>
              Branch off {newBranch?.from || 'the current branch'}, commit your work, push, open a
              pull request.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <div className="flex flex-col gap-3">
            <div className="flex items-center gap-2">
              <select
                className={selectClass}
                aria-label="Branch prefix"
                value={newBranch?.prefix ?? ''}
                onChange={e => setNewBranch(b => b && { ...b, prefix: e.target.value })}
              >
                {BRANCH_PREFIXES.map(p => (
                  <option key={p || 'none'} value={p}>
                    {p ? `${p}/` : 'no prefix'}
                  </option>
                ))}
              </select>
              <Input
                autoFocus
                className="h-8 flex-1"
                placeholder="branch-name"
                value={newBranch?.name ?? ''}
                onChange={e => setNewBranch(b => b && { ...b, name: e.target.value })}
              />
            </div>
            <div className="flex items-center gap-2">
              <Label className="text-xs text-muted-foreground">Based on</Label>
              <select
                className={selectClass}
                aria-label="Base branch"
                value={newBranch?.from ?? ''}
                onChange={e => setNewBranch(b => b && { ...b, from: e.target.value })}
              >
                {(branches?.local ?? []).map(b => (
                  <option key={b.name} value={b.name}>
                    {b.name}
                  </option>
                ))}
              </select>
            </div>
          </div>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              disabled={!newBranch?.name.trim()}
              onClick={() => {
                const b = newBranch;
                setNewBranch(null);
                if (!b?.name.trim()) return;
                const name = b.prefix ? `${b.prefix}/${b.name.trim()}` : b.name.trim();
                run(
                  'branch',
                  () => gitAction(folder, 'branch', { name, from: b.from }),
                  `Created and switched to ${name}`
                );
              }}
            >
              Create branch
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog open={confirmDiscard !== null} onOpenChange={o => !o && setConfirmDiscard(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Discard {confirmDiscard?.length} file(s)?</AlertDialogTitle>
            <AlertDialogDescription>
              Their uncommitted changes are thrown away and untracked files are deleted. This cannot
              be undone.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9"
              variant="destructive"
              onClick={() => {
                const paths = confirmDiscard ?? [];
                setConfirmDiscard(null);
                setOpenPath('');
                run(
                  'discard',
                  () => gitAction(folder, 'discard', { paths }),
                  `Discarded ${paths.length} file(s)`
                );
              }}
            >
              Discard changes
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

function FolderPicker({
  folders,
  folder,
  onFolder,
}: {
  folders: string[];
  folder: string;
  onFolder: (f: string) => void;
}) {
  if (folders.length === 0) {
    return <span className="text-sm text-muted-foreground">No folders linked</span>;
  }
  return (
    <select
      className={`${selectClass} max-w-72`}
      aria-label="Project folder"
      value={folder}
      onChange={e => onFolder(e.target.value)}
      title={folder}
    >
      {folders.map(f => (
        <option key={f} value={f}>
          {f.split(/[/\\]/).pop() || f}
        </option>
      ))}
    </select>
  );
}

function PromptsPane({
  prompts,
  selectedId,
  onSelect,
  query,
  onQuery,
  sourceFilter,
  onSourceFilter,
  dateSort,
  onDateSort,
  favOnly,
  onFavOnly,
  onToggleFavorite,
  hasOlder,
  loadingOlder,
  onLoadOlder,
  scanning,
  onRescan,
}: {
  prompts: (Prompt & { project: string })[];
  selectedId: string;
  onSelect: (p: Prompt) => void;
  query: string;
  onQuery: (q: string) => void;
  sourceFilter: SourceFilter;
  onSourceFilter: (s: SourceFilter) => void;
  dateSort: DateSort;
  onDateSort: (d: DateSort) => void;
  favOnly: boolean;
  onFavOnly: (v: boolean) => void;
  onToggleFavorite: (id: string, favorite: boolean) => void;
  hasOlder: boolean;
  loadingOlder: boolean;
  onLoadOlder: () => void;
  scanning: boolean;
  onRescan: () => void;
}) {
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-3 py-2.5">
        <select
          className={`${selectClass} shrink-0`}
          value={sourceFilter}
          aria-label="Filter by source"
          onChange={e => onSourceFilter(e.target.value as SourceFilter)}
        >
          <option value="all">All sources</option>
          <option value="claude">Claude</option>
          <option value="cursor">Cursor</option>
          <option value="antigravity">Antigravity</option>
        </select>
        <select
          className={`${selectClass} shrink-0`}
          value={dateSort}
          aria-label="Sort by date"
          onChange={e => onDateSort(e.target.value as DateSort)}
        >
          <option value="newest">Newest</option>
          <option value="oldest">Oldest</option>
        </select>
        <Button
          variant="outline"
          size="icon"
          className="size-9 shrink-0"
          title={favOnly ? 'Show all prompts' : 'Show favorites only'}
          aria-pressed={favOnly}
          onClick={() => onFavOnly(!favOnly)}
        >
          <StarIcon className={favOnly ? 'fill-yellow-400 text-yellow-400' : undefined} />
        </Button>
        <Button
          variant="outline"
          size="icon"
          className="size-9 shrink-0"
          disabled={scanning}
          title="Scan for file changes"
          onClick={onRescan}
        >
          <RefreshCwIcon className={scanning ? 'animate-spin' : undefined} />
        </Button>
      </div>
      <div className="shrink-0 border-b px-3 py-2.5">
        <Input
          className="h-9"
          value={query}
          placeholder="Filter prompts…"
          onChange={e => onQuery(e.target.value)}
        />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {prompts.length === 0 ? (
          <Empty className="border-0 py-16">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <FolderPlusIcon />
              </EmptyMedia>
              <EmptyTitle>No prompts yet</EmptyTitle>
              <EmptyDescription>
                Link a folder, then send prompts from your IDE — they land here.
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div className="flex flex-col gap-1 p-2">
            {prompts.map(pr => {
              const src = sourceMeta(pr.source);
              const active = selectedId === pr.id;
              return (
                <button
                  key={pr.id}
                  type="button"
                  className={
                    'flex w-full flex-col gap-2 rounded-lg px-4 py-3.5 text-left transition-colors ' +
                    (active ? 'bg-muted' : 'hover:bg-muted/50')
                  }
                  onClick={() => onSelect(pr)}
                >
                  <div className="flex items-center gap-2.5">
                    {src.logo ? (
                      <img
                        src={src.logo}
                        alt={src.label}
                        title={src.label}
                        className={
                          src.invertDark ? 'size-4 shrink-0 dark:invert' : 'size-4 shrink-0'
                        }
                      />
                    ) : (
                      <span className="text-xs text-muted-foreground">{src.label.slice(0, 1)}</span>
                    )}
                    {pr.changes ? (
                      <Badge variant="secondary" className="h-6 gap-1 px-2 text-xs">
                        <FileDiffIcon className="size-3.5" />
                        {pr.changes}
                      </Badge>
                    ) : null}
                    {pr.branch ? (
                      <Badge
                        variant="outline"
                        className="h-6 max-w-36 gap-1 truncate px-2 font-normal text-xs"
                        title={pr.branch}
                      >
                        <GitBranchIcon className="size-3" />
                        {pr.branch}
                      </Badge>
                    ) : null}
                    <span
                      role="button"
                      tabIndex={0}
                      title={pr.favorite ? 'Unfavorite' : 'Favorite'}
                      className="ml-auto cursor-pointer text-muted-foreground hover:text-yellow-500"
                      onClick={e => {
                        e.stopPropagation();
                        onToggleFavorite(pr.id, !pr.favorite);
                      }}
                    >
                      <StarIcon
                        className={
                          pr.favorite ? 'size-4 fill-yellow-400 text-yellow-400' : 'size-4'
                        }
                      />
                    </span>
                  </div>
                  <p className="line-clamp-4 whitespace-pre-wrap text-sm leading-relaxed">
                    {pr.text}
                  </p>
                  <span className="text-xs text-muted-foreground">
                    {new Date(pr.at).toLocaleString()}
                  </span>
                </button>
              );
            })}
            {hasOlder && (
              <Button
                variant="ghost"
                size="sm"
                className="mx-2 my-3"
                disabled={loadingOlder}
                onClick={onLoadOlder}
              >
                {loadingOlder ? 'Loading…' : 'Load older prompts'}
              </Button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function FileRow({
  file,
  checked,
  active,
  onToggle,
  onOpen,
}: {
  file: GitFile;
  checked: boolean;
  active: boolean;
  onToggle: (v: boolean) => void;
  onOpen: () => void;
}) {
  const s = STATUS_MARK[file.status];
  return (
    <div
      className={
        'flex items-center gap-3 px-4 py-2.5 text-sm ' + (active ? 'bg-muted' : 'hover:bg-muted/50')
      }
    >
      <Checkbox
        checked={checked}
        aria-label={`Include ${file.path}`}
        onCheckedChange={v => onToggle(v === true)}
      />
      <button
        type="button"
        className="min-w-0 flex-1 truncate text-left"
        title={file.from ? `${file.from} → ${file.path}` : file.path}
        onClick={onOpen}
      >
        <span className="truncate font-mono text-sm">{file.path}</span>
      </button>
      {file.conflicted && (
        <span className="shrink-0 text-sm text-destructive" title="Conflicted">
          !
        </span>
      )}
      <span
        className={`shrink-0 rounded px-1.5 py-0.5 font-mono text-xs font-semibold ${s.className} bg-current/10`}
        title={file.untracked ? 'Untracked' : s.label}
      >
        {s.mark}
      </span>
    </div>
  );
}

function ChangesPane({
  files,
  staged,
  unstaged,
  selected,
  unticked,
  setUnticked,
  openPath,
  onOpenPath,
  summary,
  onSummary,
  description,
  onDescription,
  branch,
  busy,
  onCommit,
  onGenerate,
  onDiscard,
  isRepo,
  hasFolder,
}: {
  files: GitFile[];
  staged: GitFile[];
  unstaged: GitFile[];
  selected: string[];
  unticked: ReadonlySet<string>;
  setUnticked: React.Dispatch<React.SetStateAction<ReadonlySet<string>>>;
  openPath: string;
  onOpenPath: (p: string) => void;
  summary: string;
  onSummary: (s: string) => void;
  description: string;
  onDescription: (d: string) => void;
  branch: string | null;
  busy: string;
  onCommit: () => void;
  onGenerate: () => void;
  onDiscard: () => void;
  isRepo: boolean;
  hasFolder: boolean;
}) {
  const togglePath = (path: string, include: boolean) =>
    setUnticked(prev => {
      const next = new Set(prev);
      if (include) next.delete(path);
      else next.add(path);
      return next;
    });

  if (!hasFolder) {
    return (
      <p className="p-6 text-sm leading-relaxed text-muted-foreground">
        This project has no folders. Add one in project settings.
      </p>
    );
  }
  if (!isRepo) {
    return (
      <p className="p-6 text-sm leading-relaxed text-muted-foreground">
        This folder is not a git repository, so there are no uncommitted changes to show.
      </p>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center gap-3 border-b px-4 py-3 text-sm text-muted-foreground">
        <Checkbox
          id="select-all-files"
          checked={files.length > 0 && selected.length === files.length}
          disabled={files.length === 0}
          onCheckedChange={v =>
            setUnticked(v === true ? new Set() : new Set(files.map(f => f.path)))
          }
        />
        <Label htmlFor="select-all-files" className="text-sm font-normal">
          {files.length === 0
            ? '0 changed files'
            : `${selected.length} of ${files.length} selected`}
        </Label>
        {selected.length > 0 && (
          <button
            type="button"
            className="ml-auto flex items-center gap-1.5 text-sm text-destructive hover:underline"
            title="Discard the selected files' changes"
            onClick={onDiscard}
          >
            <Trash2Icon className="size-4" />
            Discard
          </button>
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto">
        {files.length === 0 ? (
          <div className="flex flex-col items-center gap-3 px-6 py-16 text-center">
            <p className="text-base font-medium">No local changes</p>
            <p className="max-w-xs text-sm text-muted-foreground">
              There are no uncommitted changes in this repository.
            </p>
          </div>
        ) : (
          <>
            {staged.length > 0 && (
              <div>
                <div className="sticky top-0 z-10 border-b bg-background/95 px-4 py-2 text-xs font-medium tracking-wide text-muted-foreground uppercase backdrop-blur">
                  Staged · {staged.length}
                </div>
                {staged.map(f => (
                  <FileRow
                    key={`s-${f.path}`}
                    file={f}
                    checked={!unticked.has(f.path)}
                    active={openPath === f.path}
                    onToggle={v => togglePath(f.path, v)}
                    onOpen={() => onOpenPath(f.path)}
                  />
                ))}
              </div>
            )}
            {unstaged.length > 0 && (
              <div>
                <div className="sticky top-0 z-10 border-b bg-background/95 px-4 py-2 text-xs font-medium tracking-wide text-muted-foreground uppercase backdrop-blur">
                  {staged.length > 0 ? 'Changes' : 'Changed files'} · {unstaged.length}
                </div>
                {unstaged.map(f => (
                  <FileRow
                    key={`u-${f.path}`}
                    file={f}
                    checked={!unticked.has(f.path)}
                    active={openPath === f.path}
                    onToggle={v => togglePath(f.path, v)}
                    onOpen={() => onOpenPath(f.path)}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </div>

      <div className="shrink-0 space-y-3 border-t p-4">
        <div className="flex items-center gap-2">
          <Input
            className="h-10 flex-1"
            placeholder={selected.length === 1 ? `Update ${selected[0]}` : 'Summary (required)'}
            value={summary}
            onChange={e => onSummary(e.target.value)}
          />
          <Button
            variant="outline"
            size="icon"
            className="size-10 shrink-0"
            disabled={selected.length === 0 || !!busy}
            title="Write the message with Claude, from the diff of the selected files"
            onClick={onGenerate}
          >
            <SparklesIcon className={busy === 'generate' ? 'animate-pulse' : undefined} />
          </Button>
        </div>
        <textarea
          className="min-h-24 w-full resize-y rounded-lg border border-input bg-transparent px-3 py-2.5 text-sm leading-relaxed outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
          placeholder="Description"
          value={description}
          onChange={e => onDescription(e.target.value)}
        />
        <Button
          className="h-10 w-full"
          disabled={!summary.trim() || selected.length === 0 || !!busy}
          onClick={onCommit}
        >
          <GitCommitVerticalIcon />
          {busy === 'commit'
            ? 'Committing…'
            : `Commit ${selected.length} file${selected.length === 1 ? '' : 's'} to ${branch ?? 'HEAD'}`}
        </Button>
      </div>
    </div>
  );
}

/* Commit graph geometry. Rows are a fixed height because the rail is drawn per
 * row: a line leaving the bottom of one SVG has to meet the top of the next. */
const ROW_H = 62;
const LANE_W = 16;
const RAIL_PAD = 10;
const NODE_R = 4;

/** One row of the branch graph: the lines through it and this commit's node. */
function CommitRail({ row, lanes, selected }: { row: GraphRow; lanes: number; selected: boolean }) {
  const width = RAIL_PAD * 2 + (lanes - 1) * LANE_W;
  const x = (lane: number) => RAIL_PAD + lane * LANE_W;
  const mid = ROW_H / 2;
  const color = laneColor(row.lane);
  /** S-curve between two lanes; a straight line when they're the same one. */
  const path = (from: number, to: number, y1: number, y2: number) =>
    from === to
      ? `M ${x(from)} ${y1} L ${x(to)} ${y2}`
      : `M ${x(from)} ${y1} C ${x(from)} ${(y1 + y2) / 2}, ${x(to)} ${(y1 + y2) / 2}, ${x(to)} ${y2}`;

  return (
    <svg
      width={width}
      height={ROW_H}
      viewBox={`0 0 ${width} ${ROW_H}`}
      className="shrink-0"
      aria-hidden="true"
    >
      {row.through.map(lane => (
        <line
          key={`t${lane}`}
          x1={x(lane)}
          y1={0}
          x2={x(lane)}
          y2={ROW_H}
          stroke={laneColor(lane)}
          strokeWidth={2}
          strokeLinecap="round"
        />
      ))}
      {row.incoming.map(lane => (
        <path
          key={`i${lane}`}
          d={path(lane, row.lane, 0, mid)}
          fill="none"
          stroke={laneColor(lane)}
          strokeWidth={2}
          strokeLinecap="round"
        />
      ))}
      {row.outgoing.map(lane => (
        <path
          key={`o${lane}`}
          d={path(row.lane, lane, mid, ROW_H)}
          fill="none"
          stroke={laneColor(lane)}
          strokeWidth={2}
          strokeLinecap="round"
        />
      ))}
      <circle
        cx={x(row.lane)}
        cy={mid}
        r={selected ? NODE_R + 1.5 : NODE_R}
        fill={row.merge ? 'var(--background)' : color}
        stroke={color}
        strokeWidth={2}
      />
    </svg>
  );
}

const REF_STYLE: Record<CommitRef['kind'], string> = {
  head: 'border-primary/40 bg-primary/10 text-foreground',
  branch: 'border-border bg-muted text-muted-foreground',
  remote: 'border-border bg-transparent text-muted-foreground',
  tag: 'border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-400',
};

function HistoryPane({
  commits,
  openHash,
  onSelect,
}: {
  commits: GitCommit[];
  openHash: string;
  onSelect: (c: GitCommit) => void;
}) {
  const graph = React.useMemo(() => layoutCommits(commits), [commits]);

  if (commits.length === 0) {
    return <p className="p-6 text-sm text-muted-foreground">No commits yet.</p>;
  }
  return (
    <div className="min-h-0 flex-1 overflow-y-auto py-2 pr-2">
      {commits.map((c, i) => {
        const row = graph.rows[i];
        const refs = parseRefs(c.refs);
        return (
          <button
            key={c.hash}
            type="button"
            style={{ height: ROW_H }}
            className={
              'flex w-full items-stretch rounded-r-lg text-left text-sm ' +
              (openHash === c.hash ? 'bg-muted' : 'hover:bg-muted/50')
            }
            onClick={() => onSelect(c)}
          >
            {row ? (
              <CommitRail row={row} lanes={graph.lanes} selected={openHash === c.hash} />
            ) : null}
            <span className="flex min-w-0 flex-1 flex-col justify-center gap-1 pl-2 pr-3">
              <span className="flex min-w-0 items-center gap-1.5">
                {refs.slice(0, 2).map(r => (
                  <span
                    key={r.kind + r.label}
                    className={
                      'shrink-0 rounded border px-1.5 py-px text-[11px] leading-4 ' +
                      REF_STYLE[r.kind]
                    }
                    title={r.kind === 'tag' ? `tag ${r.label}` : r.label}
                  >
                    {r.label}
                  </span>
                ))}
                <span className="truncate font-medium leading-snug">{c.subject}</span>
              </span>
              <span className="flex items-center gap-2.5 text-xs text-muted-foreground">
                <span className="font-mono">{c.short}</span>
                <span className="truncate">{c.author}</span>
                {row?.merge ? <span className="shrink-0">merge</span> : null}
                <span className="ml-auto shrink-0">{new Date(c.at).toLocaleDateString()}</span>
              </span>
            </span>
          </button>
        );
      })}
    </div>
  );
}

function PromptDiffPane({
  prompt,
  changes,
  busy,
  onCopy,
  onRevert,
}: {
  prompt: Prompt | null;
  changes: FileChange[];
  busy: boolean;
  onCopy: () => void;
  onRevert: () => void;
}) {
  if (!prompt) {
    return (
      <div className="flex flex-1 items-center justify-center p-12">
        <p className="text-sm text-muted-foreground">Select a prompt to see its file changes.</p>
      </div>
    );
  }
  const revertable = changes.some(c => !c.reverted);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="shrink-0 space-y-3 border-b px-6 py-5">
        <p className="max-h-40 overflow-y-auto whitespace-pre-wrap text-sm leading-relaxed">
          {prompt.text}
        </p>
        <div className="flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
          <Badge variant="outline" className="font-normal">
            {prompt.source}
          </Badge>
          <span>{new Date(prompt.at).toLocaleString()}</span>
          {prompt.branch ? (
            <Badge variant="outline" className="gap-1.5 font-normal">
              <GitBranchIcon className="size-3.5" />
              {prompt.branch}
              {prompt.commit ? ` · ${prompt.commit}` : ''}
            </Badge>
          ) : null}
        </div>
        <div className="flex items-center gap-2.5 pt-1">
          <span className="text-sm text-muted-foreground">
            <span className="font-medium text-foreground">{changes.length}</span> file
            {changes.length === 1 ? '' : 's'} changed by this prompt
          </span>
          <Button variant="outline" size="sm" className="ml-auto shrink-0" onClick={onCopy}>
            <CopyIcon />
            Copy
          </Button>
          {changes.length > 0 && (
            <Button
              variant="destructive"
              size="sm"
              disabled={!revertable || busy}
              onClick={onRevert}
            >
              <Undo2Icon />
              {busy ? 'Reverting…' : revertable ? 'Revert' : 'Reverted'}
            </Button>
          )}
        </div>
      </div>
      <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
        {changes.length === 0 ? (
          <p className="text-sm text-muted-foreground">No file changes recorded for this prompt.</p>
        ) : (
          changes.map(c => <FileDiff key={c.id} change={c} />)
        )}
      </div>
    </div>
  );
}

function CommitDetailPane({ commit }: { commit: GitCommit | null }) {
  if (!commit) {
    return (
      <div className="flex flex-1 items-center justify-center p-12">
        <p className="text-sm text-muted-foreground">
          Select a commit to see the files it changed.
        </p>
      </div>
    );
  }
  return (
    <div className="min-h-0 flex-1 overflow-y-auto p-6">
      <div className="space-y-5">
        <div className="space-y-2">
          <h2 className="text-lg font-medium leading-snug">{commit.subject}</h2>
          <p className="text-sm text-muted-foreground">
            <span className="font-mono">{commit.short}</span> · {commit.author} ·{' '}
            {new Date(commit.at).toLocaleString()}
          </p>
          {commit.refs ? <p className="text-sm text-muted-foreground">{commit.refs}</p> : null}
        </div>
        <div className="flex items-center gap-3 text-sm">
          <Badge variant="outline">
            {commit.files} file{commit.files === 1 ? '' : 's'}
          </Badge>
          <span className="text-emerald-600 dark:text-emerald-400">+{commit.added}</span>
          <span className="text-red-600 dark:text-red-400">-{commit.removed}</span>
        </div>
        <div className="overflow-hidden rounded-lg border">
          {commit.changes.map(f => (
            <div
              key={f.path}
              className="flex items-center gap-3 border-b px-4 py-2.5 text-sm last:border-b-0"
            >
              <span className="truncate font-mono">{f.path}</span>
              <span className="ml-auto shrink-0 font-mono text-emerald-600 dark:text-emerald-400">
                +{f.added ?? '—'}
              </span>
              <span className="shrink-0 font-mono text-red-600 dark:text-red-400">
                -{f.removed ?? '—'}
              </span>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
