// The right-hand detail views: a prompt's diff, and a commit's contents.

import { CopyIcon, GitBranchIcon, Undo2Icon } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { FileDiff } from '@/components/diff-sheet';
import { type FileChange, type GitCommit, type Prompt } from '@/store';

export function PromptDiffPane({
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

export function CommitDetailPane({
  commit,
  openPath,
  onOpenPath,
}: {
  commit: GitCommit | null;
  openPath: string;
  onOpenPath: (path: string) => void;
}) {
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
            <button
              key={f.path}
              type="button"
              className={
                'flex w-full items-center gap-3 border-b px-4 py-2.5 text-left text-sm last:border-b-0 ' +
                (openPath === f.path ? 'bg-muted' : 'hover:bg-muted/50')
              }
              onClick={() => onOpenPath(f.path)}
            >
              <span className="truncate font-mono">{f.path}</span>
              <span className="ml-auto shrink-0 font-mono text-emerald-600 dark:text-emerald-400">
                +{f.added ?? '—'}
              </span>
              <span className="shrink-0 font-mono text-red-600 dark:text-red-400">
                -{f.removed ?? '—'}
              </span>
            </button>
          ))}
        </div>
        {commit.changes.length > 0 ? (
          <p className="text-sm text-muted-foreground">
            Select a file to see line changes from this commit.
          </p>
        ) : null}
      </div>
    </div>
  );
}
