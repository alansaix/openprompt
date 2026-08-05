// The right-hand detail views: a prompt's diff, a commit's contents, and —
// when the top switcher is on Agents — the collaborative pipeline.

import { CopyIcon, GitBranchIcon, Undo2Icon } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { AgentModeView } from '@/components/agent-mode-view';
import { FileDiff } from '@/components/diff-sheet';
import { type FileChange, type GitCommit, type Prompt } from '@/store';

/** Agent Mode replaces the whole right-hand detail area when the top view
 *  switcher is flipped — the left sidebar (Prompts / Changes / History) stays
 *  exactly where it is, so switching views never moves the layout. */
export function AgentModePane({ projectId, folder }: { projectId: string; folder: string }) {
  return <AgentModeView projectId={projectId} folder={folder} />;
}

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
      <div className="shrink-0 space-y-2 border-b bg-diff-panel px-4 py-3">
        <p className="max-h-32 overflow-y-auto whitespace-pre-wrap text-sm font-normal leading-relaxed text-foreground">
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
        <div className="flex items-center gap-2 pt-0.5">
          <span className="text-sm text-muted-foreground">
            <span className="text-foreground">{changes.length}</span> file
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
      <div className="flex min-h-0 flex-1 flex-col gap-0 overflow-y-auto bg-diff-canvas">
        {changes.length === 0 ? (
          <p className="px-4 pt-4 text-sm text-muted-foreground">
            No file changes recorded for this prompt.
          </p>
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
          <h2 className="text-sm font-normal leading-relaxed">{commit.subject}</h2>
          {commit.body ? (
            <p className="whitespace-pre-wrap text-sm font-normal leading-relaxed text-muted-foreground">
              {commit.body}
            </p>
          ) : null}
          <p className="text-sm text-muted-foreground">
            {commit.short} · {commit.author} · {new Date(commit.at).toLocaleString()}
          </p>
          {commit.refs ? <p className="text-sm text-muted-foreground">{commit.refs}</p> : null}
        </div>
        <div className="flex items-center gap-3 text-sm">
          <Badge variant="outline" className="font-normal">
            {commit.files} file{commit.files === 1 ? '' : 's'}
          </Badge>
          <span className="text-diff-add-fg">+{commit.added}</span>
          <span className="text-diff-del-fg">-{commit.removed}</span>
        </div>
        <div className="overflow-hidden border bg-card">
          {commit.changes.map(f => (
            <button
              key={f.path}
              type="button"
              className={
                'flex w-full items-center gap-2 border-b py-2 pr-3 pl-3 text-left text-sm last:border-b-0 ' +
                (openPath === f.path ? 'bg-row-selected' : 'hover:bg-muted/80')
              }
              onClick={() => onOpenPath(f.path)}
            >
              <span className="min-w-0 flex-1 truncate font-normal leading-relaxed">{f.path}</span>
              <span className="ml-auto shrink-0 text-xs text-diff-add-fg">+{f.added ?? '—'}</span>
              <span className="shrink-0 text-xs text-diff-del-fg">-{f.removed ?? '—'}</span>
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
