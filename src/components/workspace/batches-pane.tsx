// A project's Batches pane: the pit commands, one project at a time.
// Pit keeps prompts, the files they changed and their usage, in batches, and
// a batch takes commits as a branch does. A pit commit is a message over some
// prompts. Nothing of git's is here: no git commit, no branch, no working
// tree. That is the Repos side.
import * as React from 'react';
import { createPortal } from 'react-dom';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';
import {
  ChevronDownIcon,
  ChevronRightIcon,
  FileIcon,
  FolderGit2Icon,
  FolderInputIcon,
  GitCommitHorizontalIcon,
  InboxIcon,
  PlusIcon,
  RefreshCwIcon,
  SendIcon,
  SparklesIcon,
  Trash2Icon,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import { useConfirm } from '@/components/confirm-dialog';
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
import { ResizableCell, ToolbarSegment, topBarCellClass } from '@/components/project-picker';
import { PithubMark } from '@/components/pithub-card';
import { PIT_FULL_NAME, WEB_NAME } from '@/lib/legal';
import { BusyBar, runJob, useJob } from '@/lib/jobs';
import { usePithubConnect } from '@/lib/use-pithub';
import { fmtAgo, fmtCompact, fmtInt, fmtMoment } from '@/lib/usage';
import { cn } from '@/lib/utils';
import {
  PIT_CHANGED_EVENT,
  pitCheckout,
  pitCommit,
  pitCreateBatch,
  pitDeleteBatch,
  pitMovePrompts,
  pitMoveToBatch,
  pitPull,
  pitPush,
  pitShow,
  pitStatus,
  pitSuggestCommit,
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
  /** A move or a pull changed what the rest of the workspace shows. */
  onChanged: () => void;
  /** The workspace top bar's slot for Pull, Push and Refresh. */
  toolbar: HTMLElement | null;
};

const plural = (n: number, word: string) => `${fmtInt(n)} ${word}${n === 1 ? '' : 's'}`;

/** A batch's key in the list: main has no id. */
const keyOf = (batch: PitBatch) => batch.id ?? 'main';

export function BatchesPane({ projectId, others, onOpenPrompt, onChanged, toolbar }: Props) {
  const [status, setStatus] = React.useState<PitStatus | null>(null);
  const [error, setError] = React.useState('');
  const [busy, setBusy] = React.useState<'' | 'load'>('load');
  // Push and pull run outside the pane, so they go on when you leave the tab.
  const job = useJob(`pit:${projectId}`);
  const [name, setName] = React.useState('');
  const [opened, setOpened] = React.useState('');
  /** Bumped by every command, so an opened batch reads its prompts again. */
  const [stamp, setStamp] = React.useState(0);
  const [confirmDialog, confirm] = useConfirm();
  // The project shown now. A slower answer for the one before it is dropped:
  // its batches must not be listed, or deleted, under this project.
  const shownFor = React.useRef(projectId);
  shownFor.current = projectId;

  const load = React.useCallback(
    () =>
      pitStatus(projectId)
        .then(s => {
          if (shownFor.current !== projectId) return;
          setStatus(s);
          setError('');
        })
        .catch(e => {
          if (shownFor.current === projectId) setError(String(e));
        }),
    [projectId]
  );
  // Connected here, Push and Pull light up at once.
  const pithub = usePithubConnect(() => void load());

  React.useEffect(() => {
    let live = true;
    setStatus(null);
    setOpened('');
    setName('');
    setBusy('load');
    void load().finally(() => live && setBusy(''));
    return () => {
      live = false;
    };
  }, [load]);

  // A batch switched or made elsewhere - the notch can switch one: read again.
  React.useEffect(() => {
    const un = listen<string | null>(PIT_CHANGED_EVENT, e => {
      if (e.payload === null || e.payload === projectId) void load();
    });
    return () => void un.then(f => f());
  }, [projectId, load]);

  // A push or pull that ended, here or while the pane was closed: read again.
  const jobWas = React.useRef(job);
  React.useEffect(() => {
    if (jobWas.current && !job) {
      void load();
      setStamp(n => n + 1);
    }
    jobWas.current = job;
  }, [job, load]);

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
    void runJob(`pit:${projectId}`, 'push', async () => {
      const out = await pitPush(projectId);
      toast(`Pushed to ${WEB_NAME}`, {
        description: out.sent
          ? 'It shows this project as it is now.'
          : 'Nothing had changed since the last push.',
      });
    });

  const pull = () =>
    void runJob(`pit:${projectId}`, 'pull', async () => {
      const out = await pitPull(projectId);
      toast(
        out.prompts
          ? `Pulled ${plural(out.prompts, 'prompt')} from your other devices`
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

  /** Asked first: the batch itself cannot be brought back. */
  const remove = (batch: PitBatch) => {
    const id = batch.id;
    if (!id) return;
    const moving = [
      batch.prompts ? plural(batch.prompts, 'prompt') : '',
      batch.commits ? plural(batch.commits, 'commit') : '',
    ].filter(Boolean);
    confirm({
      title: `Delete batch "${batch.title}"?`,
      description: `${
        moving.length
          ? `Its ${moving.join(' and ')} ${
              batch.prompts + batch.commits === 1 ? 'goes' : 'go'
            } back to main; nothing is deleted. `
          : ''
      }${batch.current ? 'New prompts join main from now on. ' : ''}The batch itself cannot be brought back.`,
      action: 'Delete batch',
      onConfirm: () =>
        void run('load', async () => {
          const back = await pitDeleteBatch(id);
          toast(`Batch "${batch.title}" deleted`, {
            description: back ? `${plural(back, 'prompt')} went back to main.` : undefined,
          });
          onChanged();
        }),
    });
  };

  /** Answers whether the commit was made, so the row keeps a message that was not used. */
  const commit = async (batch: PitBatch, message: string) => {
    let done = false;
    await run('load', async () => {
      const made = await pitCommit(projectId, batch.id, message);
      done = true;
      toast(`Committed ${plural(made.prompts, 'prompt')} in ${batch.title}`, {
        description: 'A pit commit. Nothing was committed in git.',
      });
    });
    return done;
  };

  /** Asked first: the commit and its message are gone once undone. */
  const undoCommit = (undone: PitCommit) =>
    confirm({
      title: 'Undo this commit?',
      description: `"${undone.message}" is deleted. Its ${plural(
        undone.prompts,
        'prompt'
      )} ${undone.prompts === 1 ? 'stays' : 'stay'} in the batch, in no commit, and can be committed again.`,
      action: 'Undo commit',
      onConfirm: () =>
        void run('load', async () => {
          const back = await pitUndoCommit(undone.id);
          toast('Commit undone', {
            description: `${plural(back, 'prompt')} not committed again.`,
          });
        }),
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
  const working = busy !== '' || job !== '';

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {confirmDialog}
      {/* In the workspace's top bar, where the git side keeps its Pull and Push. */}
      {toolbar &&
        createPortal(
          <>
            <ResizableCell id="pit-pull" min={88} initial={112} max={220}>
              <button
                type="button"
                className={cn(
                  topBarCellClass,
                  'relative',
                  job === 'pull' && 'disabled:opacity-100'
                )}
                disabled={working || !status.pithub}
                aria-busy={job === 'pull'}
                title={`pit pull: the prompts, batches and commits your other devices pushed to ${WEB_NAME}`}
                onClick={pull}
              >
                <ToolbarSegment label="Pull" className="pointer-events-none">
                  <InboxIcon className="size-4 shrink-0 opacity-70" />
                  <span className="min-w-0 truncate">{job === 'pull' ? 'Pulling…' : 'Pull'}</span>
                </ToolbarSegment>
                <BusyBar on={job === 'pull'} />
              </button>
            </ResizableCell>
            <ResizableCell id="pit-push" min={88} initial={112} max={220}>
              <button
                type="button"
                className={cn(
                  topBarCellClass,
                  'relative',
                  job === 'push' && 'disabled:opacity-100'
                )}
                disabled={working || !status.pithub}
                aria-busy={job === 'push'}
                title={`pit push: send this project's batches, commits, prompts and usage to ${WEB_NAME}. It pushes no code.\n${
                  status.pushedAt
                    ? `Pushed ${fmtAgo(status.pushedAt, Date.now())}`
                    : 'Not pushed yet'
                }${status.waiting ? ` · ${plural(status.waiting, 'new prompt')} waiting` : ''}`}
                onClick={push}
              >
                <ToolbarSegment label="Push" className="pointer-events-none">
                  <SendIcon className="size-4 shrink-0 opacity-70" />
                  <span className="min-w-0 truncate">
                    {job === 'push'
                      ? 'Pushing…'
                      : status.waiting
                        ? `Push · ${status.waiting}`
                        : 'Push'}
                  </span>
                </ToolbarSegment>
                <BusyBar on={job === 'push'} />
              </button>
            </ResizableCell>
            <ResizableCell id="pit-refresh" min={88} initial={112} max={220}>
              <button
                type="button"
                className={topBarCellClass}
                disabled={working}
                title="pit status: read the project again"
                onClick={() => run('load', async () => {})}
              >
                <ToolbarSegment label="Refresh" className="pointer-events-none">
                  <RefreshCwIcon
                    className={cn('size-4 shrink-0 opacity-70', busy === 'load' && 'animate-spin')}
                  />
                  <span className="min-w-0 truncate">Refresh</span>
                </ToolbarSegment>
              </button>
            </ResizableCell>
          </>,
          toolbar
        )}

      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="flex w-full flex-col gap-5 px-4 py-6 md:px-8">
          <header className="px-1">
            <h1 className="text-xl font-semibold tracking-tight">Batches</h1>
            <p className="mt-1 text-sm text-muted-foreground">
              {PIT_FULL_NAME} works like git for your prompts: batches are branches, commits keep
              their prompts together, and push sends them to {WEB_NAME}.
            </p>
          </header>
          {/* Pull and Push in the top bar are greyed out until then: connect here. */}
          {!status.pithub && (
            <div className="flex flex-wrap items-center gap-2 rounded-xl border bg-card px-4 py-3">
              <PithubMark className="size-4 shrink-0" />
              <span className="text-sm">Connect {WEB_NAME} to push and pull</span>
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
  /** Resolves true once the commit is made, false when it failed. */
  onCommit: (message: string) => Promise<boolean>;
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
  /** The last `pit show` failed: said where the list goes when no earlier one left a list to show. */
  const [unread, setUnread] = React.useState(false);
  const [message, setMessage] = React.useState('');
  React.useEffect(() => {
    if (!open) return;
    let live = true;
    setUnread(false);
    pitShow(projectId, batch.id)
      .then(
        b => live && setShown({ commits: b.commitList, prompts: b.promptList, files: b.fileList })
      )
      .catch(e => {
        if (!live) return;
        setUnread(true);
        toast.error(String(e));
      });
    return () => {
      live = false;
    };
  }, [open, projectId, batch.id, stamp]);
  /** The message is used once its commit is made. One typed since then stays. */
  const commit = () =>
    void onCommit(message).then(made => made && setMessage(m => (m === message ? '' : m)));
  const [generating, setGenerating] = React.useState(false);
  /** The message from the prompts waiting here and what they changed, as Repos does from a diff. */
  const generate = () => {
    setGenerating(true);
    pitSuggestCommit(projectId, batch.id)
      .then(s => {
        setMessage(s.message);
        // Show the backend reason: "not connected" or a real failure.
        if (s.source === 'prompts')
          toast.message(
            s.prompts === 1
              ? 'Wrote the message from the prompt'
              : 'Wrote the message from the first prompt',
            { description: s.error }
          );
      })
      .catch(e => toast.error(String(e)))
      .finally(() => setGenerating(false));
  };

  const Chevron = open ? ChevronDownIcon : ChevronRightIcon;
  const elsewhere = batches.filter(b => b.id !== batch.id);
  const [view, setView] = React.useState<'uncommitted' | 'committed' | 'files' | 'models'>(
    'uncommitted'
  );
  // Each part of the batch is a tab, so what is shown is named at the top.
  const tabs = [
    { id: 'uncommitted', label: 'Not committed', count: batch.uncommitted, dot: 'bg-gh-modified' },
    { id: 'committed', label: 'Committed', count: batch.commits, dot: 'bg-gh-added' },
    { id: 'files', label: 'Files changed', count: batch.files, dot: '' },
    { id: 'models', label: 'Models', count: batch.usage.length, dot: '' },
  ] as const;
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
          <section className="overflow-hidden rounded-lg border bg-card">
            <div role="tablist" className="flex h-10 overflow-x-auto border-b">
              {tabs.map(t => (
                <button
                  key={t.id}
                  type="button"
                  role="tab"
                  aria-selected={view === t.id}
                  className={cn(
                    'relative flex shrink-0 items-center gap-1.5 px-3 text-sm transition-colors',
                    view === t.id
                      ? 'font-medium text-foreground after:absolute after:inset-x-1 after:bottom-0 after:h-0.5 after:bg-primary'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                  onClick={() => setView(t.id)}
                >
                  {t.dot && <span className={cn('size-2 rounded-full', t.dot)} aria-hidden />}
                  {t.label}
                  <span className="rounded-full bg-muted px-1.5 text-xs text-muted-foreground tabular-nums">
                    {fmtInt(t.count)}
                  </span>
                </button>
              ))}
            </div>
            {view === 'models' ? (
              batch.usage.length === 0 ? (
                <p className="px-3 py-2.5 text-xs text-muted-foreground">
                  No token usage recorded yet.
                </p>
              ) : (
                <table className="w-full text-xs tabular-nums">
                  <thead className="text-muted-foreground">
                    <tr className="border-b">
                      <th className="px-3 py-1.5 text-left font-normal">Model</th>
                      <th className="px-3 py-1.5 text-right font-normal">Prompts</th>
                      <th className="px-3 py-1.5 text-right font-normal">Input</th>
                      <th className="px-3 py-1.5 text-right font-normal">Output</th>
                      <th className="px-3 py-1.5 text-right font-normal">Cached</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y">
                    {batch.usage.map(u => (
                      <tr key={u.model}>
                        <td className="px-3 py-1.5">{u.model || 'Unknown model'}</td>
                        <td className="px-3 py-1.5 text-right">{fmtInt(u.prompts)}</td>
                        <td className="px-3 py-1.5 text-right">{fmtCompact(u.input)}</td>
                        <td className="px-3 py-1.5 text-right">{fmtCompact(u.output)}</td>
                        <td className="px-3 py-1.5 text-right">{fmtCompact(u.cached)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )
            ) : shown === null ? (
              <p className="px-3 py-2.5 text-xs text-muted-foreground">
                {unread
                  ? 'Its prompts could not be read. Refresh to try again.'
                  : 'Reading its prompts…'}
              </p>
            ) : shown.prompts.length === 0 ? (
              <p className="px-3 py-2.5 text-xs text-muted-foreground">
                No prompts here yet.{' '}
                {batch.current ? 'The next one captured joins it.' : 'Check it out or move one in.'}
              </p>
            ) : (
              <>
                {view === 'uncommitted' && (
                  <>
                    {batch.uncommitted === 0 ? (
                      <p className="px-3 py-2.5 text-xs text-muted-foreground">
                        Every prompt here is in a commit.{' '}
                        {batch.current
                          ? 'The next one captured waits here.'
                          : 'Check this batch out to add more.'}
                      </p>
                    ) : (
                      <>
                        <form
                          className="flex gap-2 border-b px-3 py-2"
                          onSubmit={e => {
                            e.preventDefault();
                            if (!busy && !generating && message.trim()) commit();
                          }}
                        >
                          <div className="relative min-w-0 flex-1">
                            <Input
                              value={message}
                              className="h-8 pr-9"
                              placeholder="Commit message: what these prompts did"
                              aria-label={`Commit message for ${batch.title}`}
                              onChange={e => setMessage(e.target.value)}
                            />
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon"
                              className="absolute top-0.5 right-0.5 size-7 text-muted-foreground hover:text-foreground"
                              disabled={busy || generating}
                              title="Generate commit message with AI, from these prompts and the files they changed"
                              aria-label="Generate commit message with AI"
                              onClick={generate}
                            >
                              <SparklesIcon className={generating ? 'animate-pulse' : undefined} />
                            </Button>
                          </div>
                          <Button
                            type="submit"
                            size="sm"
                            className="h-8 shrink-0"
                            disabled={busy || generating || !message.trim()}
                            title="pit commit: keep these prompts together under this message. Nothing is committed in git."
                          >
                            <GitCommitHorizontalIcon className="size-3.5" />
                            Commit ({fmtInt(batch.uncommitted)})
                          </Button>
                        </form>
                        <ul className="flex flex-col divide-y">
                          {shown.prompts
                            .filter(p => !p.commit)
                            .map(p => (
                              <li key={p.id} className="flex items-center gap-1 px-2 py-0.5">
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
                  </>
                )}

                {view === 'committed' && (
                  <>
                    {shown.commits.length === 0 ? (
                      <p className="px-3 py-2.5 text-xs text-muted-foreground">
                        No commits yet. Commit prompts from the Not committed tab to keep them
                        together.
                      </p>
                    ) : (
                      <ul className="flex flex-col divide-y">
                        {shown.commits.map(c => (
                          <li key={c.id}>
                            <div className="flex items-center gap-2 bg-muted/30 px-3 py-1.5">
                              <GitCommitHorizontalIcon className="size-3.5 shrink-0 text-gh-added" />
                              <span
                                className="min-w-0 flex-1 truncate font-medium"
                                title={c.message}
                              >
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
                            <ul className="flex flex-col py-0.5 pr-2 pl-7">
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
                    )}
                  </>
                )}

                {view !== 'files' && batch.prompts > shown.prompts.length && (
                  <p className="border-t px-3 py-1.5 text-xs text-muted-foreground">
                    Newest {fmtInt(shown.prompts.length)} of {fmtInt(batch.prompts)}. The rest are
                    in Captures.
                  </p>
                )}

                {view === 'files' &&
                  (shown.files.length === 0 ? (
                    <p className="px-3 py-2.5 text-xs text-muted-foreground">No files changed.</p>
                  ) : (
                    <>
                      {byRepo(shown.files).map(([repo, files]) => (
                        <div key={repo} className="border-b last:border-0">
                          <div className="flex items-center gap-2 bg-muted/30 px-3 py-1.5 text-xs">
                            <FolderGit2Icon className="size-3.5 shrink-0 text-muted-foreground" />
                            <span className="min-w-0 flex-1 truncate font-medium">{repo}</span>
                            <span className="shrink-0 text-muted-foreground tabular-nums">
                              {plural(files.length, 'file')}
                            </span>
                          </div>
                          <ul className="flex flex-col py-0.5">
                            {files.map(f => {
                              const cut = f.path.lastIndexOf('/') + 1;
                              return (
                                <li
                                  key={f.path}
                                  className="flex items-center gap-2 py-0.5 pr-3 pl-8"
                                  title={`${f.repo}/${f.path}`}
                                >
                                  <FileIcon className="size-3.5 shrink-0 text-muted-foreground" />
                                  <span className="min-w-0 flex-1 truncate text-xs">
                                    <span className="font-medium">{f.path.slice(cut)}</span>
                                    {cut > 0 && (
                                      <span className="ml-1.5 text-muted-foreground">
                                        {f.path.slice(0, cut - 1)}
                                      </span>
                                    )}
                                  </span>
                                  <span className="shrink-0 text-xs tabular-nums">
                                    <span className="text-gh-added">+{fmtInt(f.added)}</span>{' '}
                                    <span className="text-gh-deleted">-{fmtInt(f.removed)}</span>
                                  </span>
                                </li>
                              );
                            })}
                          </ul>
                        </div>
                      ))}
                      <p className="border-t px-3 py-1.5 text-xs text-muted-foreground">
                        Open a prompt to see the lines it changed.
                      </p>
                    </>
                  ))}
              </>
            )}
          </section>
        </div>
      )}
    </li>
  );
}

/** Files under their repository, in the order pit gave them. */
function byRepo(files: PitFile[]): [string, PitFile[]][] {
  const groups = new Map<string, PitFile[]>();
  for (const f of files) groups.set(f.repo, [...(groups.get(f.repo) ?? []), f]);
  return [...groups];
}
