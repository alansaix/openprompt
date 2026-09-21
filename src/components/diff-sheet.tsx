import * as React from 'react';
import { toast } from 'sonner';
import { CopyIcon, GitBranchIcon, Undo2Icon } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from '@/components/ui/sheet';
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
import {
  getChanges,
  revertChange,
  revertPrompt,
  type FileChange,
  type GitProject,
  type Prompt,
} from '@/store';
import { folderBasename } from '@/components/workspace/shared';

type Line = {
  type: 'ctx' | 'add' | 'del' | 'gap';
  text: string;
  oldN?: number;
  newN?: number;
  // gap lines carry the collapsed unchanged lines so the UI can expand them
  hidden?: Line[];
};

/** Split on newlines; treat CRLF and CR as LF so line-ending-only files look unchanged. */
function splitLines(text: string): string[] {
  if (text === '') return [];
  return text.replace(/\r\n/g, '\n').replace(/\r/g, '\n').split('\n');
}

function lcsKeep(
  a: string[],
  b: string[],
  as: number,
  ae: number,
  bs: number,
  be: number,
  keepA: boolean[],
  keepB: boolean[]
) {
  const m = ae - as;
  const n = be - bs;
  const dp = Array.from({ length: m + 1 }, () => new Uint32Array(n + 1));
  for (let i = m - 1; i >= 0; i--)
    for (let j = n - 1; j >= 0; j--)
      dp[i][j] =
        a[as + i] === b[bs + j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (a[as + i] === b[bs + j]) {
      keepA[as + i] = true;
      keepB[bs + j] = true;
      i++;
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) i++;
    else j++;
  }
}

/** Unique lines that appear once on each side, in order — git patience anchors. */
function uniqueAnchors(
  a: string[],
  b: string[],
  as: number,
  ae: number,
  bs: number,
  be: number
): [number, number][] {
  const countA = new Map<string, number>();
  const countB = new Map<string, number>();
  for (let i = as; i < ae; i++) countA.set(a[i]!, (countA.get(a[i]!) ?? 0) + 1);
  for (let j = bs; j < be; j++) countB.set(b[j]!, (countB.get(b[j]!) ?? 0) + 1);
  const posB = new Map<string, number>();
  for (let j = bs; j < be; j++) {
    const line = b[j]!;
    if (countB.get(line) === 1 && countA.get(line) === 1) posB.set(line, j);
  }
  const anchors: [number, number][] = [];
  let lastJ = bs - 1;
  for (let i = as; i < ae; i++) {
    const j = posB.get(a[i]!);
    if (j === undefined || j <= lastJ) continue;
    anchors.push([i, j]);
    lastJ = j;
  }
  return anchors;
}

function matchRange(
  a: string[],
  b: string[],
  as: number,
  ae: number,
  bs: number,
  be: number,
  keepA: boolean[],
  keepB: boolean[]
) {
  while (as < ae && bs < be && a[as] === b[bs]) {
    keepA[as] = true;
    keepB[bs] = true;
    as++;
    bs++;
  }
  while (ae > as && be > bs && a[ae - 1] === b[be - 1]) {
    ae--;
    be--;
    keepA[ae] = true;
    keepB[be] = true;
  }
  if (as >= ae || bs >= be) return;
  const m = ae - as;
  const n = be - bs;
  if (m * n <= 250_000) {
    lcsKeep(a, b, as, ae, bs, be, keepA, keepB);
    return;
  }
  const anchors = uniqueAnchors(a, b, as, ae, bs, be);
  if (anchors.length === 0) {
    if (m * n <= 1_000_000) lcsKeep(a, b, as, ae, bs, be, keepA, keepB);
    return;
  }
  let ai = as;
  let bi = bs;
  for (const [i, j] of anchors) {
    matchRange(a, b, ai, i, bi, j, keepA, keepB);
    keepA[i] = true;
    keepB[j] = true;
    ai = i + 1;
    bi = j + 1;
  }
  matchRange(a, b, ai, ae, bi, be, keepA, keepB);
}

/** Line diff: common ends, then LCS (or unique-line anchors if the middle is large). */
function diffLines(beforeText: string, afterText: string): Line[] {
  const a = splitLines(beforeText);
  const b = splitLines(afterText);
  const keepA = new Array<boolean>(a.length).fill(false);
  const keepB = new Array<boolean>(b.length).fill(false);
  matchRange(a, b, 0, a.length, 0, b.length, keepA, keepB);
  const lines: Line[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && !keepA[i]) {
      lines.push({ type: 'del', text: a[i]!, oldN: i + 1 });
      i++;
    } else if (j < b.length && !keepB[j]) {
      lines.push({ type: 'add', text: b[j]!, newN: j + 1 });
      j++;
    } else {
      lines.push({ type: 'ctx', text: a[i]!, oldN: i + 1, newN: j + 1 });
      i++;
      j++;
    }
  }
  // Collapse unchanged runs longer than 7 to 3 lines each side plus a gap.
  const out: Line[] = [];
  let run: Line[] = [];
  const flush = (last: boolean) => {
    const head = out.length === 0;
    if (run.length > 7) {
      if (!head) out.push(...run.slice(0, 3));
      out.push({
        type: 'gap',
        text: '',
        hidden: run.slice(head ? 0 : 3, last ? run.length : -3),
      });
      if (!last) out.push(...run.slice(-3));
    } else out.push(...run);
    run = [];
  };
  for (const l of lines) {
    if (l.type === 'ctx') run.push(l);
    else {
      flush(false);
      out.push(l);
    }
  }
  flush(true);
  return out;
}

/**
 * Rows drawn before "Show more". Every row is four DOM nodes, and a new or
 * deleted file is all rows - thousands of them, inserted in one blocking commit
 * right after the click. Past this the rest waits for the user to ask.
 */
const ROW_BUDGET = 400;
/** Rows each "Show more" adds - big enough to be quick, small enough not to stall. */
const ROW_STEP = 2000;

const DiffRow = React.memo(function DiffRow({ line }: { line: Line }) {
  const isAdd = line.type === 'add';
  const isDel = line.type === 'del';
  const gutterBg = isAdd ? 'bg-diff-add-gutter' : isDel ? 'bg-diff-del-gutter' : '';
  return (
    <div
      className={
        'flex w-full ' + (isAdd ? 'bg-diff-add-bg' : isDel ? 'bg-diff-del-bg' : 'bg-diff-canvas')
      }
    >
      <span
        className={`w-10 shrink-0 select-none pr-1 text-right text-xs tabular-nums text-diff-line-num ${gutterBg}`}
      >
        {line.oldN ?? ''}
      </span>
      <span
        className={`w-10 shrink-0 select-none pr-2 text-right text-xs tabular-nums text-diff-line-num ${gutterBg}`}
      >
        {line.newN ?? ''}
      </span>
      <span
        className={
          'w-4 shrink-0 select-none text-xs font-medium ' +
          (isAdd ? 'text-diff-add-fg' : isDel ? 'text-diff-del-fg' : 'text-transparent')
        }
      >
        {isAdd ? '+' : isDel ? '-' : ' '}
      </span>
      <span className="whitespace-pre pr-4 text-xs text-diff-code">{line.text}</span>
    </div>
  );
});

type DiffChange = {
  path: string;
  folder?: string | null;
  before?: string | null;
  after?: string | null;
  reverted?: boolean;
  binary?: boolean | 'image';
  mime?: string;
  beforeB64?: string | null;
  afterB64?: string | null;
  beforeSize?: number;
  afterSize?: number;
};

function ImagePane({ label, b64, mime }: { label: string; b64?: string | null; mime?: string }) {
  return (
    <div className="flex min-w-0 flex-1 flex-col gap-2">
      <p className="text-xs font-medium text-muted-foreground">{label}</p>
      {b64 ? (
        <div className="overflow-auto rounded-lg border bg-[repeating-conic-gradient(#80808020_0%_25%,transparent_0%_50%)_50%/16px_16px] p-3">
          <img
            src={`data:${mime ?? 'image/png'};base64,${b64}`}
            alt={label}
            className="mx-auto max-h-80 max-w-full object-contain"
          />
        </div>
      ) : (
        <p className="rounded-lg border border-dashed px-3 py-8 text-center text-sm text-muted-foreground">
          {label === 'Before' ? 'File did not exist' : 'File removed'}
        </p>
      )}
    </div>
  );
}

/** One file's before/after as a GitHub-style split diff. */
export function FileDiff({
  change,
  uncommitted,
  onDiscard,
  discardBusy,
}: {
  change: DiffChange;
  /** Shown only where it's known: whether this file is still uncommitted. */
  uncommitted?: boolean;
  /** Prompt diffs only: restore this one file to its pre-prompt content. */
  onDiscard?: () => void;
  discardBusy?: boolean;
}) {
  const isImage = change.binary === 'image';
  const isBinary = change.binary === true;
  const lines = React.useMemo(
    () => (isImage || isBinary ? [] : diffLines(change.before ?? '', change.after ?? '')),
    [change.before, change.after, isImage, isBinary]
  );
  // gap indices the user has expanded back to full content
  const [expanded, setExpanded] = React.useState<ReadonlySet<number>>(new Set());
  const [rowLimit, setRowLimit] = React.useState(ROW_BUDGET);
  // Another file in the same slot starts collapsed and short again.
  const [shownFor, setShownFor] = React.useState(lines);
  if (shownFor !== lines) {
    setShownFor(lines);
    setExpanded(new Set());
    setRowLimit(ROW_BUDGET);
  }
  const { added, removed } = React.useMemo(() => {
    let add = 0;
    let del = 0;
    for (const l of lines) {
      if (l.type === 'add') add++;
      else if (l.type === 'del') del++;
    }
    return { added: add, removed: del };
  }, [lines]);

  // What fits in the row budget, gaps as one row each unless expanded.
  const { rows, hiddenRows } = React.useMemo(() => {
    const rows: React.ReactNode[] = [];
    let used = 0;
    let hiddenRows = 0;
    lines.forEach((l, i) => {
      const open = l.type === 'gap' && expanded.has(i);
      const size = open ? (l.hidden?.length ?? 0) : 1;
      if (used >= rowLimit) {
        hiddenRows += size;
        return;
      }
      if (l.type !== 'gap') rows.push(<DiffRow key={i} line={l} />);
      else if (open) {
        const room = rowLimit - used;
        (l.hidden ?? [])
          .slice(0, room)
          .forEach((h, j) => rows.push(<DiffRow key={`${i}-${j}`} line={h} />));
        hiddenRows += Math.max(0, size - room);
      } else
        rows.push(
          <button
            key={i}
            type="button"
            className="block w-full cursor-pointer bg-diff-hunk px-3 py-0.5 text-center text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
            onClick={() => setExpanded(prev => new Set(prev).add(i))}
          >
            ⋯ show {l.hidden?.length ?? 0} unchanged lines ⋯
          </button>
        );
      used += size;
    });
    return { rows, hiddenRows };
  }, [lines, expanded, rowLimit]);
  return (
    // shrink-0 so the flex parent does not squeeze cards and clip the diff rows.
    <div className="shrink-0 overflow-hidden border-b border-border bg-diff-canvas">
      <div className="flex items-center gap-2 border-b border-border bg-diff-panel px-3 py-2.5">
        <span className="min-w-0 truncate text-sm font-normal leading-relaxed text-foreground">
          {change.folder ? `${folderBasename(change.folder)}/${change.path}` : change.path}
        </span>
        {!isImage && !isBinary ? (
          <Badge
            variant="outline"
            className="ml-auto shrink-0 gap-1.5 border-border font-mono text-[11px]"
          >
            <span className="text-diff-add-fg">+{added}</span>
            <span className="text-diff-del-fg">-{removed}</span>
          </Badge>
        ) : (
          <Badge variant="outline" className="ml-auto shrink-0 text-xs">
            {isImage ? 'image' : 'binary'}
          </Badge>
        )}
        {isImage && !change.beforeB64 && (
          <Badge variant="secondary" className="shrink-0 text-xs">
            new file
          </Badge>
        )}
        {isImage && !change.afterB64 && (
          <Badge variant="destructive" className="shrink-0 text-xs">
            deleted
          </Badge>
        )}
        {!isImage && change.before === null && (
          <Badge variant="secondary" className="shrink-0 text-xs">
            new file
          </Badge>
        )}
        {!isImage && change.after === null && (
          <Badge variant="destructive" className="shrink-0 text-xs">
            deleted
          </Badge>
        )}
        {change.reverted && (
          <Badge variant="outline" className="shrink-0 text-xs">
            reverted
          </Badge>
        )}
        {uncommitted !== undefined && (
          <Badge
            variant={uncommitted ? 'secondary' : 'outline'}
            className="shrink-0 text-xs"
            title={
              uncommitted
                ? 'Still uncommitted in the working tree'
                : 'No longer differs from the last commit'
            }
          >
            {uncommitted ? 'uncommitted' : 'committed'}
          </Badge>
        )}
        {onDiscard && !change.reverted && (
          <Button
            variant="ghost"
            size="sm"
            className="h-6 shrink-0 gap-1 px-1.5 text-xs text-destructive hover:text-destructive"
            disabled={discardBusy}
            title="Restore just this file to its content before this prompt"
            onClick={onDiscard}
          >
            <Undo2Icon className="size-3" />
            Revert
          </Button>
        )}
      </div>
      {isImage ? (
        <div className="flex flex-col gap-4 p-4 sm:flex-row">
          <ImagePane label="Before" b64={change.beforeB64} mime={change.mime} />
          <ImagePane label="After" b64={change.afterB64} mime={change.mime} />
        </div>
      ) : isBinary ? (
        <p className="px-4 py-8 text-center text-sm text-muted-foreground">
          Binary file - text diff not shown
          {change.beforeSize != null || change.afterSize != null
            ? ` (${change.beforeSize ?? 0} → ${change.afterSize ?? 0} bytes)`
            : ''}
        </p>
      ) : (
        <div className="overflow-x-auto font-mono text-xs leading-5">
          <div className="min-w-full w-max">{rows}</div>
          {hiddenRows > 0 && (
            <button
              type="button"
              className="sticky left-0 block w-full cursor-pointer border-t border-border bg-diff-hunk px-3 py-1.5 text-center text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
              onClick={() => setRowLimit(n => n + ROW_STEP)}
            >
              Show {Math.min(hiddenRows, ROW_STEP).toLocaleString()} more of{' '}
              {hiddenRows.toLocaleString()} remaining lines
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/** Is this prompt's file still uncommitted in the working tree? */
function uncommitted(git: GitProject | null, change: FileChange): boolean | undefined {
  const repo = git?.repos.find(r => r.isRepo && r.folder === change.folder);
  if (!repo) return undefined;
  const full = `${repo.prefix ?? ''}${change.path}`;
  return repo.files.some(f => f.path === full);
}

/** Side panel: the prompt, per-file diffs, and a selective revert. */
export function DiffSheet({
  prompt,
  git,
  onOpenChange,
  onOpenRepo,
  onReverted,
}: {
  prompt: Prompt | null;
  /** Repository state of the whole project (see App.tsx). */
  git: GitProject | null;
  onOpenChange: (open: boolean) => void;
  onOpenRepo: () => void;
  onReverted: () => void;
}) {
  const [changes, setChanges] = React.useState<FileChange[]>([]);
  const [busy, setBusy] = React.useState(false);
  const [revertOpen, setRevertOpen] = React.useState(false);
  const [discardTarget, setDiscardTarget] = React.useState<FileChange | null>(null);
  const promptId = prompt?.id;
  React.useEffect(() => {
    if (promptId)
      getChanges(promptId)
        .then(setChanges)
        .catch(() => setChanges([]));
    else setChanges([]);
  }, [promptId]);

  const revertable = changes.some(c => !c.reverted);
  const pendingCount = changes.filter(c => !c.reverted).length;
  const revert = () => {
    if (!promptId) return;
    setRevertOpen(false);
    setBusy(true);
    revertPrompt(promptId)
      .then(res => {
        if (res.reverted.length) toast(`Reverted ${res.reverted.length} file(s)`);
        if (res.skipped.length)
          toast.warning(`Skipped (changed since this prompt): ${res.skipped.join(', ')}`);
        return getChanges(promptId).then(setChanges);
      })
      .then(onReverted)
      .catch(e => toast.error(String(e)))
      .finally(() => setBusy(false));
  };

  // per-file discard: undo one file of this prompt, leave the rest alone
  const discardFile = (change: FileChange) => {
    if (!promptId) return;
    setDiscardTarget(null);
    setBusy(true);
    revertChange(change.id)
      .then(res => {
        if (res.reverted.length) toast(`Discarded ${change.path}`);
        if (res.skipped.length)
          toast.warning(`Skipped ${change.path} - the file changed again since this prompt`);
        return getChanges(promptId).then(setChanges);
      })
      .then(onReverted)
      .catch(e => toast.error(String(e)))
      .finally(() => setBusy(false));
  };

  return (
    <Sheet open={prompt !== null} onOpenChange={onOpenChange}>
      <AlertDialog open={revertOpen} onOpenChange={open => !busy && setRevertOpen(open)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Revert all file changes?</AlertDialogTitle>
            <AlertDialogDescription>
              This restores {pendingCount} file{pendingCount === 1 ? '' : 's'} to how they were
              before this prompt. Files that changed again since then are skipped.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={busy}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              className="h-9 bg-destructive text-white hover:bg-destructive/90"
              disabled={busy}
              onClick={e => {
                e.preventDefault();
                revert();
              }}
            >
              Revert all
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <AlertDialog
        open={discardTarget !== null}
        onOpenChange={open => !busy && !open && setDiscardTarget(null)}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Revert this file?</AlertDialogTitle>
            <AlertDialogDescription>
              {discardTarget
                ? `Restore ${discardTarget.path} to how it was before this prompt. Other files from this prompt stay as they are.`
                : ''}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9" disabled={busy}>
              Cancel
            </AlertDialogCancel>
            <AlertDialogAction
              className="h-9 bg-destructive text-white hover:bg-destructive/90"
              disabled={busy || !discardTarget}
              onClick={e => {
                e.preventDefault();
                if (discardTarget) discardFile(discardTarget);
              }}
            >
              Revert file
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <SheetContent side="right" className="w-full gap-0 sm:max-w-2xl! lg:max-w-3xl!">
        <SheetHeader className="border-b pr-12">
          <SheetTitle>Prompt</SheetTitle>
          <SheetDescription className="max-h-40 overflow-y-auto whitespace-pre-wrap">
            {prompt?.text}
          </SheetDescription>
          <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
            <Badge variant="outline" className="font-normal">
              {prompt?.source}
            </Badge>
            {prompt?.at ? <span>{new Date(prompt.at).toLocaleString()}</span> : null}
            {prompt?.branch ? (
              <Badge variant="outline" className="gap-1 font-normal" title="Branch at capture time">
                <GitBranchIcon className="size-3" />
                {prompt.branch}
                {prompt.commit ? ` · ${prompt.commit}` : ''}
              </Badge>
            ) : null}
            {prompt?.folder ? (
              <span className="max-w-full truncate font-mono" title={prompt.folder}>
                {prompt.folder}
              </span>
            ) : null}
          </div>
          {/* Two totals, never added together. */}
          <div className="mt-1 flex flex-wrap items-center gap-2 text-xs">
            <span>
              <span className="font-medium">{changes.length}</span> file(s) changed by this prompt
            </span>
            {git && git.repoCount > 0 && (
              <>
                <span className="text-muted-foreground">·</span>
                <button
                  type="button"
                  className="text-muted-foreground underline-offset-4 hover:underline"
                  onClick={onOpenRepo}
                >
                  {git.changed} uncommitted in the project overall
                </button>
              </>
            )}
          </div>
          <div className="mt-2 flex items-center gap-2">
            <Button
              variant="outline"
              size="sm"
              className="ml-auto shrink-0"
              onClick={() =>
                prompt &&
                navigator.clipboard
                  .writeText(prompt.text)
                  .then(() => toast('Copied to clipboard'))
                  .catch(() => {})
              }
            >
              <CopyIcon />
              Copy
            </Button>
            {changes.length > 0 && (
              <Button
                variant="destructive"
                size="sm"
                disabled={!revertable || busy}
                title="Restore every file this prompt changed to its previous content"
                onClick={() => setRevertOpen(true)}
              >
                <Undo2Icon />
                {busy ? 'Reverting…' : revertable ? 'Revert all files' : 'Reverted'}
              </Button>
            )}
          </div>
        </SheetHeader>
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4">
          {changes.length === 0 ? (
            <p className="text-sm text-muted-foreground">
              No file changes recorded for this prompt. Changes are tracked across every folder
              added to this project.
            </p>
          ) : (
            changes.map(c => (
              <FileDiff
                key={c.id}
                change={c}
                uncommitted={uncommitted(git, c)}
                onDiscard={() => setDiscardTarget(c)}
                discardBusy={busy}
              />
            ))
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
}
