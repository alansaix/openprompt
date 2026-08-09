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

type Line = {
  type: 'ctx' | 'add' | 'del' | 'gap';
  text: string;
  oldN?: number;
  newN?: number;
  // gap lines carry the collapsed unchanged lines so the UI can expand them
  hidden?: Line[];
};

/** Line diff: trim common prefix/suffix, LCS on the changed middle (with a
 *  size cap — huge middles render as full remove + full add), then collapse
 *  long unchanged runs GitHub-style. */
function diffLines(beforeText: string, afterText: string): Line[] {
  // empty text = no lines (''.split gives ['']) so created/deleted files
  // render as pure adds/removes without a phantom empty row
  const a = beforeText === '' ? [] : beforeText.split('\n');
  const b = afterText === '' ? [] : afterText.split('\n');
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  let endA = a.length;
  let endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  const midA = a.slice(start, endA);
  const midB = b.slice(start, endB);
  const m = midA.length;
  const n = midB.length;
  const keepA = new Array<boolean>(m).fill(false);
  const keepB = new Array<boolean>(n).fill(false);
  if (m * n > 0 && m * n <= 250_000) {
    const dp = Array.from({ length: m + 1 }, () => new Uint32Array(n + 1));
    for (let i = m - 1; i >= 0; i--)
      for (let j = n - 1; j >= 0; j--)
        dp[i][j] =
          midA[i] === midB[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (midA[i] === midB[j]) {
        keepA[i++] = true;
        keepB[j++] = true;
      } else if (dp[i + 1][j] >= dp[i][j + 1]) i++;
      else j++;
    }
  }
  const lines: Line[] = [];
  for (let k = 0; k < start; k++) lines.push({ type: 'ctx', text: a[k], oldN: k + 1, newN: k + 1 });
  let i = 0;
  let j = 0;
  while (i < m || j < n) {
    if (i < m && !keepA[i]) {
      lines.push({ type: 'del', text: midA[i], oldN: start + i + 1 });
      i++;
    } else if (j < n && !keepB[j]) {
      lines.push({ type: 'add', text: midB[j], newN: start + j + 1 });
      j++;
    } else {
      lines.push({ type: 'ctx', text: midA[i], oldN: start + i + 1, newN: start + j + 1 });
      i++;
      j++;
    }
  }
  const shift = b.length - a.length;
  for (let k = endA; k < a.length; k++)
    lines.push({ type: 'ctx', text: a[k], oldN: k + 1, newN: k + 1 + shift });
  // collapse unchanged runs longer than 7 to 3 lines each side + an
  // expandable gap holding the rest (nothing is ever dropped)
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

function DiffRow({ line }: { line: Line }) {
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
}

type DiffChange = {
  path: string;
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

/** One file's before/after as a GitHub-style split diff. Used for a prompt's
 *  recorded changes and, in the repository panel, for uncommitted files. */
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
  const added = lines.filter(l => l.type === 'add').length;
  const removed = lines.filter(l => l.type === 'del').length;
  return (
    // shrink-0: without it the flex-col scroll parent squeezes each file card
    // to fit and overflow-hidden clips the rows — diffs must keep their full
    // height and let the parent scroll instead
    <div className="shrink-0 overflow-hidden border-b border-border bg-diff-canvas">
      <div className="flex items-center gap-2 border-b border-border bg-diff-panel px-3 py-2.5">
        <span className="min-w-0 truncate text-sm font-normal leading-relaxed text-foreground">
          {change.path}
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
          Binary file — text diff not shown
          {change.beforeSize != null || change.afterSize != null
            ? ` (${change.beforeSize ?? 0} → ${change.afterSize ?? 0} bytes)`
            : ''}
        </p>
      ) : (
        <div className="overflow-x-auto font-mono text-xs leading-5">
          <div className="min-w-full w-max">
            {lines.map((l, i) => {
              if (l.type !== 'gap') return <DiffRow key={i} line={l} />;
              if (expanded.has(i))
                return (l.hidden ?? []).map((h, j) => <DiffRow key={`${i}-${j}`} line={h} />);
              return (
                <button
                  key={i}
                  type="button"
                  className="block w-full cursor-pointer bg-diff-hunk px-3 py-0.5 text-center text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                  onClick={() => setExpanded(prev => new Set(prev).add(i))}
                >
                  ⋯ show {l.hidden?.length ?? 0} unchanged lines ⋯
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}

/** Is this prompt's file still uncommitted in the working tree?
 *
 *  A prompt's paths are relative to the folder it was captured in, git's are
 *  relative to the repository root — `prefix` bridges the two when a project
 *  watches a subdirectory of a repo. `undefined` = we can't tell (no repo). */
function uncommitted(git: GitProject | null, change: FileChange): boolean | undefined {
  const repo = git?.repos.find(r => r.isRepo && r.folder === change.folder);
  if (!repo) return undefined;
  const full = `${repo.prefix ?? ''}${change.path}`;
  return repo.files.some(f => f.path === full);
}

/** GitHub-Desktop-style side panel: the prompt itself, every file it changed
 *  with before/after diffs, and a selective revert for just this prompt.
 *
 *  The counts here are *this prompt's*. The project's own uncommitted total is
 *  shown next to them, labelled, and never added in — a prompt's edits may
 *  already be committed and the working tree holds edits no prompt made. */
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
          toast.warning(`Skipped ${change.path} — the file changed again since this prompt`);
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
          {/* where and when this prompt was typed, including the branch it was
              typed on — captured at the moment it landed (see git.rs) */}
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
          {/* the two totals, side by side and never added together */}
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
              No file changes recorded for this prompt. Changes are tracked from the folder your IDE
              was editing when the prompt was captured — send a prompt from Cursor/Claude first.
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
