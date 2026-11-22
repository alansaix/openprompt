// A project's Batches pane: the pit commands, one project at a time.
// Pit keeps prompts, the files they changed and their usage, in batches, and
// a batch takes commits as a branch does. A pit commit is a message over some
// prompts. Nothing of git's is here: no git commit, no branch, no working
// tree. That is the Repos side.
import * as React from 'react';
import { createPortal } from 'react-dom';
import { toast } from 'sonner';
import {
  ArrowDownToLineIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  CloudCheckIcon,
  CloudUploadIcon,
  FolderInputIcon,
  GitCommitHorizontalIcon,
  PlusIcon,
  RefreshCwIcon,
  Trash2Icon,
  UploadIcon,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { PaneEmpty, SourceLogo } from '@/components/workspace/shared';
import { ToolbarSegment, topBarCellClass } from '@/components/project-picker';
import { PithubMark } from '@/components/pithub-card';
import { PIT_FULL_NAME, WEB_NAME } from '@/lib/legal';
import { usePithubConnect } from '@/lib/use-pithub';
import { fmtAgo, fmtCompact, fmtInt, fmtMoment } from '@/lib/usage';
import { cn } from '@/lib/utils';
import {
  pitCheckout,
  pitCommit,
  pitCreateBatch,
  pitDeleteBatch,
  pitFetch,
  pitMovePrompts,
  pitMoveToBatch,
  pitPush,
  pitShow,
  pitStatus,
  pitUndoCommit,
  type PitBatch,
  type PitCommit,
  type PitFile,
  type PitPrompt,
  type PitStatus,
  type PitTotals,
} from '@/store';

type Named = { id: string; name: string };

type Props = {
  projectId: string;
  /** Where a prompt can move to: the other projects. */
  others: Named[];
  onOpenPrompt: (prompt: PitPrompt) => void;
  /** A move or a fetch changed what the rest of the workspace shows. */
  onChanged: () => void;
  /** The workspace top bar's slot for Fetch, Push and Refresh. */
  toolbar: HTMLElement | null;
};

const plural = (n: number, word: string) => `${fmtInt(n)} ${word}${n === 1 ? '' : 's'}`;

const sectionTitle = 'text-[13px] font-medium text-foreground';

/** A batch's key in the list: main has no id. */
const keyOf = (batch: PitBatch) => batch.id ?? 'main';

export function BatchesPane({ projectId, others, onOpenPrompt, onChanged, toolbar }: Props) {
  const [status, setStatus] = React.useState<PitStatus | null>(null);
  const [error, setError] = React.useState('');
  const [busy, setBusy] = React.useState<'' | 'push' | 'fetch' | 'load'>('load');
  const [name, setName] = React.useState('');
  const [opened, setOpened] = React.useState('');
  /** Bumped by every command, so an opened batch reads its prompts again. */
  const [stamp, setStamp] = React.useState(0);

  const load = React.useCallback(
    () =>
      pitStatus(projectId)
        .then(s => {
          setStatus(s);
          setError('');
        })
        .catch(e => setError(String(e))),
    [projectId]
  );
  // Connected here, Push and Fetch light up at once.
  const pithub = usePithubConnect(() => void load());

  React.useEffect(() => {
    setStatus(null);
    setOpened('');
    setName('');
    setBusy('load');
    void load().finally(() => setBusy(''));
  }, [load]);

  /** One command, then the state it left. */
  const run = async (what: typeof busy, command: () => Promise<void>) => {
    setBusy(what);
    try {
      await command();
    } catch (e) {
      toast.error(String(e));
    }
    await load();
    setStamp(n => n + 1);
    setBusy('');
  };

  const push = () =>
    run('push', async () => {
      const out = await pitPush(projectId);
      toast(`Pushed to ${WEB_NAME}`, {
        description: out.sent
          ? 'It shows this project as it is now.'
          : 'Nothing had changed since the last push.',
      });
    });

  const fetch = () =>
    run('fetch', async () => {
      const out = await pitFetch(projectId);
      toast(
        out.prompts
          ? `Fetched ${plural(out.prompts, 'prompt')} from your other devices`
          : `Nothing new on ${WEB_NAME}`
      );
      if (out.prompts) onChanged();
    });

  const create = () =>
    run('load', async () => {
      const made = await pitCreateBatch(projectId, name, true);
      setName('');
      setOpened(made.batch);
      toast(`Batch "${name.trim()}" made`, { description: 'New prompts join it from now on.' });
    });

  const checkout = (batch: PitBatch) =>
    run('load', async () => {
      await pitCheckout(projectId, batch.id);
      toast(`On ${batch.title}`, { description: 'New prompts join it from now on.' });
    });

  const remove = (batch: PitBatch) =>
    run('load', async () => {
      if (!batch.id) return;
      const back = await pitDeleteBatch(batch.id);
      toast(`Batch "${batch.title}" deleted`, {
        description: back ? `${plural(back, 'prompt')} went back to main.` : undefined,
      });
      onChanged();
    });

  const commit = (batch: PitBatch, message: string) =>
    run('load', async () => {
      const made = await pitCommit(projectId, batch.id, message);
      toast(`Committed ${plural(made.prompts, 'prompt')} in ${batch.title}`, {
        description: 'A pit commit. Nothing was committed in git.',
      });
    });

  const undoCommit = (undone: PitCommit) =>
    run('load', async () => {
      const back = await pitUndoCommit(undone.id);
      toast('Commit undone', { description: `${plural(back, 'prompt')} not committed again.` });
    });

  const moveToBatch = (prompt: PitPrompt, to: PitBatch) =>
    run('load', async () => {
      if (await pitMoveToBatch(projectId, [prompt.id], to.id)) toast(`Moved to ${to.title}`);
      onChanged();
    });

  const moveToProject = (prompt: PitPrompt, to: Named) =>
    run('load', async () => {
      if (await pitMovePrompts([prompt.id], to.id)) toast(`Moved to ${to.name}`);
      onChanged();
    });

  if (!status) {
    return error ? (
      <PaneEmpty title="Batches could not be read" description={error} />
    ) : (
      <PaneEmpty title="Reading the project…" />
    );
  }

  const all = [status.main, ...status.batches];
  const working = busy !== '';

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* In the workspace's top bar, where the git side keeps its Fetch and Push. */}
      {toolbar &&
        createPortal(
          <>
            <button
              type="button"
              className={topBarCellClass}
              disabled={working || !status.pithub}
              title="pit fetch: the prompts, batches and commits your other devices pushed"
              onClick={fetch}
            >
              <ToolbarSegment compact label="Fetch" className="pointer-events-none">
                <ArrowDownToLineIcon
                  className={cn('size-4 shrink-0 opacity-70', busy === 'fetch' && 'animate-pulse')}
                />
                <span className="min-w-0 truncate">{busy === 'fetch' ? 'Fetching…' : 'Fetch'}</span>
              </ToolbarSegment>
            </button>
            <button
              type="button"
              className={topBarCellClass}
              disabled={working || !status.pithub}
              title={`pit push: send this project's batches, commits, prompts and usage to ${WEB_NAME}. It pushes no code.`}
              onClick={push}
            >
              <ToolbarSegment compact label="Push" className="pointer-events-none">
                <UploadIcon
                  className={cn('size-4 shrink-0 opacity-70', busy === 'push' && 'animate-pulse')}
                />
                <span className="min-w-0 truncate">
                  {busy === 'push'
                    ? 'Pushing…'
                    : status.waiting
                      ? `Push · ${status.waiting}`
                      : 'Push'}
                </span>
              </ToolbarSegment>
            </button>
            <button
              type="button"
              className={topBarCellClass}
              disabled={working}
              title="pit status: read the project again"
              onClick={() => run('load', async () => {})}
            >
              <ToolbarSegment compact label="Refresh" className="pointer-events-none">
                <RefreshCwIcon
                  className={cn('size-4 shrink-0 opacity-70', busy === 'load' && 'animate-spin')}
                />
                <span className="min-w-0 truncate">Refresh</span>
              </ToolbarSegment>
            </button>
          </>,
          toolbar
        )}

      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-5 px-4 py-6 md:px-8">
          <header className="px-1">
            <h1 className="text-xl font-semibold tracking-tight">Batches</h1>
            <p className="mt-1 text-sm text-muted-foreground">
              {PIT_FULL_NAME} works like git for your prompts: batches are branches, commits keep
              their prompts together, and push sends them to {WEB_NAME}.
            </p>
          </header>
          {/* Push and Fetch are greyed out until then: connect right here, in one line. */}
          {status.pithub ? (
            <div className="flex flex-wrap items-center gap-3 rounded-xl border bg-card px-4 py-3">
              {status.waiting > 0 ? (
                <CloudUploadIcon className="size-4 shrink-0 text-muted-foreground" />
              ) : (
                <CloudCheckIcon className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
              )}
              <span className="min-w-0 flex-1 text-sm">
                {status.pushedAt
                  ? `Pushed ${fmtAgo(status.pushedAt, Date.now())}`
                  : 'Not pushed yet'}
                <span className="text-muted-foreground">
                  {status.waiting > 0
                    ? ` · ${plural(status.waiting, 'new prompt')} waiting`
                    : status.pushedAt
                      ? ' · up to date'
                      : ''}
                </span>
              </span>
              <Button variant="outline" size="sm" disabled={working} onClick={fetch}>
                <ArrowDownToLineIcon className={cn(busy === 'fetch' && 'animate-pulse')} />
                {busy === 'fetch' ? 'Fetching…' : 'Fetch'}
              </Button>
              <Button variant="outline" size="sm" disabled={working} onClick={push}>
                <UploadIcon className={cn(busy === 'push' && 'animate-pulse')} />
                {busy === 'push' ? 'Pushing…' : 'Push'}
              </Button>
            </div>
          ) : (
            <div className="flex flex-wrap items-center gap-2 rounded-xl border bg-card px-4 py-3">
              <PithubMark className="size-4 shrink-0" />
              <span className="text-sm">Connect {WEB_NAME} to push and fetch</span>
              <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
                {pithub.connecting ? 'Waiting for you to sign in in the browser…' : ''}
              </span>
              {pithub.connecting ? (
                <Button variant="outline" size="sm" className="h-7" onClick={pithub.cancel}>
                  Cancel
                </Button>
              ) : (
                <Button size="sm" className="h-7" onClick={() => void pithub.connect()}>
                  Connect
                </Button>
              )}
            </div>
          )}

          <section className="flex flex-col gap-3">
            <form
              className="flex gap-2"
              onSubmit={e => {
                e.preventDefault();
                if (!working && name.trim()) create();
              }}
            >
              <Input
                value={name}
                placeholder="Name a new batch, like a branch: login page"
                aria-label="Name of the new batch"
                onChange={e => setName(e.target.value)}
              />
              <Button
                type="submit"
                disabled={working || !name.trim()}
                title="pit batch: make a batch and switch to it. New prompts join it."
              >
                <PlusIcon className="size-3.5" />
                New batch
              </Button>
            </form>
            <ul className="divide-y overflow-hidden rounded-xl border bg-card text-sm">
              {all.map(batch => (
                <BatchRow
                  key={keyOf(batch)}
                  projectId={projectId}
                  batch={batch}
                  stamp={stamp}
                  open={opened === keyOf(batch)}
                  busy={working}
                  batches={all}
                  others={others}
                  onToggle={() => setOpened(k => (k === keyOf(batch) ? '' : keyOf(batch)))}
                  onCheckout={() => checkout(batch)}
                  onDelete={() => remove(batch)}
                  onCommit={message => commit(batch, message)}
                  onUndoCommit={undoCommit}
                  onOpenPrompt={onOpenPrompt}
                  onMoveToBatch={moveToBatch}
                  onMoveToProject={moveToProject}
                />
              ))}
            </ul>
            <p className="px-1 text-xs text-muted-foreground">
              Uncommitted prompts can be moved to another batch or project.
            </p>
          </section>
        </div>
      </div>
    </div>
  );
}

function Totals({ totals }: { totals: PitTotals }) {
  return (
    <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
      {plural(totals.prompts, 'prompt')} · {plural(totals.files, 'file')}{' '}
      <span className="text-gh-added">+{fmtInt(totals.added)}</span>{' '}
      <span className="text-gh-deleted">-{fmtInt(totals.removed)}</span> ·{' '}
      {fmtCompact(totals.tokens)} tokens
    </span>
  );
}

function PromptRow({ prompt, onOpen }: { prompt: PitPrompt; onOpen: () => void }) {
  return (
    <button
      type="button"
      className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-1 py-0.5 text-left hover:bg-muted/60"
      onClick={onOpen}
    >
      <SourceLogo source={prompt.source} className="size-4 shrink-0" />
      <span className="min-w-0 flex-1 truncate">{prompt.text}</span>
      <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
        {prompt.own ? '' : 'other device · '}
        {prompt.files > 0 ? `${plural(prompt.files, 'file')} · ` : ''}
        {prompt.tokens > 0 ? `${fmtCompact(prompt.tokens)} tokens · ` : ''}
        {fmtAgo(prompt.at, Date.now())}
      </span>
    </button>
  );
}

/** One line of `pit log`; opened, it is `pit show`. */
function BatchRow({
  projectId,
  batch,
  stamp,
  open,
  busy,
  batches,
  others,
  onToggle,
  onCheckout,
  onDelete,
  onCommit,
  onUndoCommit,
  onOpenPrompt,
  onMoveToBatch,
  onMoveToProject,
}: {
  projectId: string;
  batch: PitBatch;
  stamp: number;
  open: boolean;
  busy: boolean;
  /** Every batch of the project, main first: where a prompt can move to. */
  batches: PitBatch[];
  others: Named[];
  onToggle: () => void;
  onCheckout: () => void;
  onDelete: () => void;
  onCommit: (message: string) => void;
  onUndoCommit: (commit: PitCommit) => void;
  onOpenPrompt: (prompt: PitPrompt) => void;
  onMoveToBatch: (prompt: PitPrompt, to: PitBatch) => void;
  onMoveToProject: (prompt: PitPrompt, to: Named) => void;
}) {
  const [shown, setShown] = React.useState<{
    commits: PitCommit[];
    prompts: PitPrompt[];
    files: PitFile[];
  } | null>(null);
  const [message, setMessage] = React.useState('');
  React.useEffect(() => {
    if (!open) return;
    let live = true;
    pitShow(projectId, batch.id)
      .then(
        b => live && setShown({ commits: b.commitList, prompts: b.promptList, files: b.fileList })
      )
      .catch(e => toast.error(String(e)));
    return () => {
      live = false;
    };
  }, [open, projectId, batch.id, stamp]);
  // a commit was made: its message is used
  React.useEffect(() => setMessage(''), [batch.commits]);

  const Chevron = open ? ChevronDownIcon : ChevronRightIcon;
  const elsewhere = batches.filter(b => b.id !== batch.id);
  return (
    <li>
      <div className="flex items-center gap-2 px-3 py-2.5">
        <button
          type="button"
          aria-expanded={open}
          className="flex min-w-0 flex-1 items-center gap-2 text-left"
          onClick={onToggle}
        >
          <Chevron className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="min-w-0 truncate font-medium">{batch.title}</span>
          {batch.current && (
            <span className="shrink-0 rounded-full bg-emerald-500/10 px-2 py-0.5 text-xs font-medium text-emerald-700 dark:text-emerald-400">
              Checked out
            </span>
          )}
          <span className="min-w-0 flex-1" />
          {batch.commits > 0 && (
            <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
              {plural(batch.commits, 'commit')} ·
            </span>
          )}
          <Totals totals={batch} />
        </button>
        {/* pit checkout, the last column. The checked-out batch has none: it wears a badge.
            One width in every row, so the column lines up. */}
        <span className="flex h-6 w-20 shrink-0 justify-end">
          {!batch.current && (
            <Button
              variant="outline"
              size="sm"
              className="h-6 px-2 text-xs"
              disabled={busy}
              title="pit checkout: new prompts join this batch from now on"
              onClick={onCheckout}
            >
              Check out
            </Button>
          )}
        </span>
      </div>
      {open && (
        <div className="flex flex-col gap-4 border-t bg-muted/30 px-4 py-3 text-sm">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
            {batch.id ? (
              <span>
                Made {batch.createdAt ? fmtMoment(batch.createdAt) : ''}
                {batch.pushedAt ? ` · pushed ${fmtMoment(batch.pushedAt)}` : ' · not pushed yet'}
              </span>
            ) : (
              <span>Every prompt of the project that is in no other batch.</span>
            )}
            {batch.id && (
              <Button
                variant="ghost"
                size="sm"
                className="ml-auto h-6 px-1.5 text-xs"
                disabled={busy}
                title="Delete this batch. Its prompts and commits go back to main."
                onClick={onDelete}
              >
                <Trash2Icon className="size-3" />
                Delete batch
              </Button>
            )}
          </div>
          {batch.usage.length > 0 && (
            <table className="w-full text-xs tabular-nums">
              <thead className="text-muted-foreground">
                <tr>
                  <th className="text-left font-normal">Model</th>
                  <th className="text-right font-normal">Prompts</th>
                  <th className="text-right font-normal">Input</th>
                  <th className="text-right font-normal">Output</th>
                  <th className="text-right font-normal">Cached</th>
                </tr>
              </thead>
              <tbody>
                {batch.usage.map(u => (
                  <tr key={u.model}>
                    <td>{u.model || 'Unknown model'}</td>
                    <td className="text-right">{fmtInt(u.prompts)}</td>
                    <td className="text-right">{fmtCompact(u.input)}</td>
                    <td className="text-right">{fmtCompact(u.output)}</td>
                    <td className="text-right">{fmtCompact(u.cached)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          {shown === null ? (
            <p className="text-xs text-muted-foreground">Reading its prompts…</p>
          ) : shown.prompts.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              No prompts here yet.{' '}
              {batch.current ? 'The next one captured joins it.' : 'Check it out or move one in.'}
            </p>
          ) : (
            <>
              <div className="flex flex-col gap-1.5">
                <p className={sectionTitle}>
                  Not committed{batch.uncommitted > 0 ? ` (${fmtInt(batch.uncommitted)})` : ''}
                </p>
                {batch.uncommitted === 0 ? (
                  <p className="text-xs text-muted-foreground">
                    Every prompt here is in a commit.{' '}
                    {batch.current
                      ? 'The next one captured waits here.'
                      : 'Check this batch out to add more.'}
                  </p>
                ) : (
                  <>
                    <form
                      className="flex gap-2"
                      onSubmit={e => {
                        e.preventDefault();
                        if (!busy && message.trim()) onCommit(message);
                      }}
                    >
                      <Input
                        value={message}
                        className="h-8"
                        placeholder="Commit message: what these prompts did"
                        aria-label={`Commit message for ${batch.title}`}
                        onChange={e => setMessage(e.target.value)}
                      />
                      <Button
                        type="submit"
                        size="sm"
                        className="h-8 shrink-0"
                        disabled={busy || !message.trim()}
                        title="pit commit: keep these prompts together under this message. Nothing is committed in git."
                      >
                        <GitCommitHorizontalIcon className="size-3.5" />
                        Commit ({fmtInt(batch.uncommitted)})
                      </Button>
                    </form>
                    <ul className="flex flex-col">
                      {shown.prompts
                        .filter(p => !p.commit)
                        .map(p => (
                          <li key={p.id} className="flex items-center gap-1">
                            <PromptRow prompt={p} onOpen={() => onOpenPrompt(p)} />
                            {(elsewhere.length > 0 || (p.own && others.length > 0)) && (
                              <DropdownMenu>
                                <DropdownMenuTrigger
                                  render={
                                    <Button
                                      variant="ghost"
                                      size="icon"
                                      className="size-7 shrink-0"
                                      disabled={busy}
                                      title="Move this prompt"
                                      aria-label="Move this prompt"
                                    />
                                  }
                                >
                                  <FolderInputIcon className="size-3.5" />
                                </DropdownMenuTrigger>
                                <DropdownMenuContent align="end" className="min-w-44">
                                  {elsewhere.length > 0 && (
                                    <DropdownMenuGroup>
                                      <DropdownMenuLabel>Move to batch</DropdownMenuLabel>
                                      {elsewhere.map(b => (
                                        <DropdownMenuItem
                                          key={keyOf(b)}
                                          onClick={() => onMoveToBatch(p, b)}
                                        >
                                          {b.title}
                                        </DropdownMenuItem>
                                      ))}
                                    </DropdownMenuGroup>
                                  )}
                                  {elsewhere.length > 0 && p.own && others.length > 0 && (
                                    <DropdownMenuSeparator />
                                  )}
                                  {p.own && others.length > 0 && (
                                    <DropdownMenuGroup>
                                      <DropdownMenuLabel>Move to project</DropdownMenuLabel>
                                      {others.map(o => (
                                        <DropdownMenuItem
                                          key={o.id}
                                          onClick={() => onMoveToProject(p, o)}
                                        >
                                          {o.name}
                                        </DropdownMenuItem>
                                      ))}
                                    </DropdownMenuGroup>
                                  )}
                                </DropdownMenuContent>
                              </DropdownMenu>
                            )}
                          </li>
                        ))}
                    </ul>
                  </>
                )}
              </div>
              {shown.commits.length > 0 && (
                <div className="flex flex-col gap-1.5">
                  <p className={sectionTitle}>Commits ({fmtInt(shown.commits.length)})</p>
                  <ul className="flex flex-col gap-2">
                    {shown.commits.map(c => (
                      <li key={c.id} className="rounded-lg border bg-card">
                        <div className="flex items-center gap-2 px-2 py-1.5">
                          <GitCommitHorizontalIcon className="size-3.5 shrink-0 text-muted-foreground" />
                          <span className="min-w-0 flex-1 truncate font-medium" title={c.message}>
                            {c.message}
                          </span>
                          <span className="shrink-0 text-xs text-muted-foreground">
                            {fmtAgo(c.at, Date.now())} ·
                          </span>
                          <Totals totals={c} />
                          <Button
                            variant="ghost"
                            size="sm"
                            className="h-6 shrink-0 px-1.5 text-xs"
                            disabled={busy}
                            title="Undo this commit. Its prompts stay in the batch, in no commit."
                            onClick={() => onUndoCommit(c)}
                          >
                            Undo
                          </Button>
                        </div>
                        <ul className="flex flex-col border-t p-1">
                          {shown.prompts
                            .filter(p => p.commit === c.id)
                            .map(p => (
                              <li key={p.id} className="flex">
                                <PromptRow prompt={p} onOpen={() => onOpenPrompt(p)} />
                              </li>
                            ))}
                        </ul>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              {batch.prompts > shown.prompts.length && (
                <p className="text-xs text-muted-foreground">
                  Newest {fmtInt(shown.prompts.length)} of {fmtInt(batch.prompts)}. The rest are in
                  Captures.
                </p>
              )}
              {shown.files.length > 0 && (
                <div className="flex flex-col gap-1">
                  <p className={sectionTitle}>Files changed</p>
                  <ul className="flex flex-col">
                    {shown.files.map(f => (
                      <li
                        key={`${f.repo}\0${f.path}`}
                        className="flex items-center gap-2 px-1 py-0.5"
                      >
                        <span
                          className="min-w-0 flex-1 truncate font-mono text-xs"
                          title={`${f.repo}/${f.path}`}
                        >
                          <span className="text-muted-foreground">{f.repo}/</span>
                          {f.path}
                        </span>
                        <span className="shrink-0 text-xs tabular-nums">
                          <span className="text-gh-added">+{fmtInt(f.added)}</span>{' '}
                          <span className="text-gh-deleted">-{fmtInt(f.removed)}</span>
                        </span>
                      </li>
                    ))}
                  </ul>
                  <p className="text-xs text-muted-foreground">
                    Open a prompt to see the lines it changed.
                  </p>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </li>
  );
}
