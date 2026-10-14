// Right-hand detail: prompt diff, commit contents, or the agent pipeline.

import * as React from 'react';
import { CopyIcon, FolderGit2Icon, GitBranchIcon, Undo2Icon } from 'lucide-react';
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
import { AgentModeView } from '@/components/agent-mode-view';
import { FileDiff } from '@/components/diff-sheet';
import { CapturePromptText } from '@/components/workspace/capture-prompt-text';
import { folderBasename, groupFileChanges, PaneEmpty } from '@/components/workspace/shared';
import { type FileChange, type GitCommit, type Prompt } from '@/store';

/** Agent Mode fills the right pane; the left sidebar lists saved chats. */
export function AgentModePane({
  projectId,
  projectName,
  folder,
  selectedChatId,
  onSelectChat,
  onContextChanged,
  liveClearKey,
  forgetChatId,
  showUsage,
  showSettings,
  toolbarRefreshKey,
  idePrompts,
  captureOnly,
  onOpenAgentSettings,
}: {
  projectId: string;
  projectName?: string;
  folder: string;
  selectedChatId: string | null;
  onSelectChat: (id: string | null) => void;
  onContextChanged?: () => void;
  liveClearKey?: number;
  forgetChatId?: string | null;
  showUsage?: boolean;
  showSettings?: boolean;
  toolbarRefreshKey?: number;
  idePrompts?: React.ReactNode;
  captureOnly?: boolean;
  onOpenAgentSettings?: () => void;
}) {
  return (
    <AgentModeView
      projectId={projectId}
      projectName={projectName}
      folder={folder}
      selectedChatId={selectedChatId}
      onSelectChat={onSelectChat}
      onContextChanged={onContextChanged}
      liveClearKey={liveClearKey}
      forgetChatId={forgetChatId}
      showUsage={showUsage}
      showSettings={showSettings}
      toolbarRefreshKey={toolbarRefreshKey}
      idePrompts={idePrompts}
      captureOnly={captureOnly}
      onOpenAgentSettings={onOpenAgentSettings}
    />
  );
}

function lineDelta(change: FileChange) {
  const before = change.before == null ? [] : change.before.replace(/\r\n/g, '\n').split('\n');
  const after = change.after == null ? [] : change.after.replace(/\r\n/g, '\n').split('\n');
  if (change.before == null) return { added: after.length, removed: 0 };
  if (change.after == null) return { added: 0, removed: before.length };
  const count = (lines: string[]) => {
    const m = new Map<string, number>();
    for (const line of lines) m.set(line, (m.get(line) ?? 0) + 1);
    return m;
  };
  const from = count(before);
  const to = count(after);
  let added = 0;
  let removed = 0;
  for (const key of new Set([...from.keys(), ...to.keys()])) {
    const d = (to.get(key) ?? 0) - (from.get(key) ?? 0);
    if (d > 0) added += d;
    else removed += -d;
  }
  return { added, removed };
}

export function PromptDiffPane({
  prompt,
  changes,
  busy,
  onCopy,
  onRevert,
  onDiscardFile,
}: {
  prompt: Prompt | null;
  changes: FileChange[];
  busy: boolean;
  onCopy: () => void;
  onRevert: () => void;
  onDiscardFile: (change: FileChange) => void;
}) {
  const [revertOpen, setRevertOpen] = React.useState(false);
  const [discardTarget, setDiscardTarget] = React.useState<FileChange | null>(null);
  const [openId, setOpenId] = React.useState<string | null>(null);
  React.useEffect(() => {
    setOpenId(null);
  }, [prompt?.id]);
  const open = changes.find(c => c.id === openId) ?? null;
  // Counting walks both versions of every file; do it once per change list,
  // not on every click that re-renders the pane.
  const deltas = React.useMemo(() => new Map(changes.map(c => [c.id, lineDelta(c)])), [changes]);
  // Under the repository they are in, even when there is only one. A change
  // recorded before changes kept their folder is in the prompt's own, as
  // revert reads it too.
  const groups = React.useMemo(
    () =>
      groupFileChanges(
        changes.map(c => (c.folder ? c : { ...c, folder: prompt?.folder ?? null })),
        { always: true }
      ),
    [changes, prompt?.folder]
  );

  if (!prompt) {
    return (
      // Offset matches the sidebar filter bar (py-2 + h-9) so the titles share a row.
      <div className="mt-[3.25rem]">
        <PaneEmpty
          title="No prompt selected"
          description="Select a prompt to see its file changes."
        />
      </div>
    );
  }
  const revertable = changes.some(c => !c.reverted);
  const pendingCount = changes.filter(c => !c.reverted).length;
  return (
    <div className="flex min-h-0 flex-1 flex-col">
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
                setRevertOpen(false);
                onRevert();
              }}
            >
              {busy ? 'Reverting…' : 'Revert'}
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
                if (!discardTarget) return;
                const target = discardTarget;
                setDiscardTarget(null);
                onDiscardFile(target);
              }}
            >
              Revert file
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {open ? (
        <div className="flex min-h-0 flex-1 flex-col bg-diff-canvas">
          <div className="flex shrink-0 items-center gap-2 border-b bg-diff-panel px-3 py-2.5">
            <Button
              variant="ghost"
              size="sm"
              className="h-8 shrink-0 px-2 text-sm font-normal"
              onClick={() => setOpenId(null)}
            >
              ← Prompt
            </Button>
            <span
              className="min-w-0 truncate text-sm font-normal leading-relaxed text-muted-foreground"
              title={open.folder ?? prompt.folder ?? undefined}
            >
              {(open.folder ?? prompt.folder) ? (
                <span className="text-foreground">
                  {folderBasename((open.folder ?? prompt.folder)!)} /{' '}
                </span>
              ) : null}
              {open.path}
            </span>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto">
            <FileDiff
              key={open.id}
              change={open}
              onDiscard={() => setDiscardTarget(open)}
              discardBusy={busy}
            />
          </div>
        </div>
      ) : (
        <>
          <div className="shrink-0 space-y-2 border-b bg-diff-panel px-4 py-3">
            <div className="max-h-72 overflow-y-auto text-sm font-normal leading-relaxed text-foreground">
              <CapturePromptText text={prompt.text} />
            </div>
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
                  onClick={() => setRevertOpen(true)}
                >
                  <Undo2Icon />
                  {busy ? 'Reverting…' : revertable ? 'Revert all' : 'Reverted'}
                </Button>
              )}
            </div>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto p-6">
            {changes.length === 0 ? (
              <p className="text-sm text-muted-foreground">
                No file changes recorded for this prompt.
              </p>
            ) : (
              <div className="space-y-5">
                {groups.map(group => (
                  <div key={group.folder ?? 'files'} className="overflow-hidden border bg-card">
                    {group.label ? (
                      <p
                        className="flex min-w-0 items-center gap-1.5 border-b bg-muted/40 px-3 py-1.5 text-xs text-muted-foreground"
                        title={group.folder ?? undefined}
                      >
                        <FolderGit2Icon className="size-3.5 shrink-0" aria-hidden />
                        <span className="truncate font-medium text-foreground">{group.label}</span>
                        <span className="ml-auto shrink-0 tabular-nums">
                          {group.items.length} file{group.items.length === 1 ? '' : 's'}
                        </span>
                      </p>
                    ) : null}
                    {group.items.map(c => {
                      const { added, removed } = deltas.get(c.id) ?? lineDelta(c);
                      return (
                        <button
                          key={c.id}
                          type="button"
                          className={
                            'flex w-full items-center gap-2 border-b py-2 pr-3 pl-3 text-left text-sm last:border-b-0 hover:bg-muted/80'
                          }
                          onClick={() => setOpenId(c.id)}
                        >
                          <span className="min-w-0 flex-1 truncate font-normal leading-relaxed">
                            {c.path}
                            {c.reverted ? (
                              <span className="ml-2 text-xs text-muted-foreground">reverted</span>
                            ) : null}
                          </span>
                          <span className="ml-auto shrink-0 text-xs text-diff-add-fg">
                            +{added}
                          </span>
                          <span className="shrink-0 text-xs text-diff-del-fg">-{removed}</span>
                        </button>
                      );
                    })}
                  </div>
                ))}
                <p className="text-sm text-muted-foreground">
                  Select a file to see line changes from this prompt.
                </p>
              </div>
            )}
          </div>
        </>
      )}
    </div>
  );
}

export function CommitDetailPane({
  commit,
  openPath,
  onOpenPath,
  onHoverPath,
  hasCommits = false,
}: {
  commit: GitCommit | null;
  openPath: string;
  onOpenPath: (path: string) => void;
  /** Pointer arrived on a file row - fetch its diff ahead of the click. */
  onHoverPath?: (path: string) => void;
  hasCommits?: boolean;
}) {
  if (!commit) {
    return (
      // mt-11 matches the Changes/History tab bar so the titles share a row.
      <div className="mt-11">
        <PaneEmpty
          title={hasCommits ? 'No commit selected' : 'No commits yet'}
          description={
            hasCommits
              ? 'Select a commit to see the files it changed.'
              : 'Commit history for this repository will show up here.'
          }
        />
      </div>
    );
  }
  return (
    <div className="min-h-0 flex-1 overflow-y-auto p-6">
      <div className="space-y-5">
        <div className="space-y-2">
          <h2 className="text-sm font-normal leading-relaxed break-words">{commit.subject}</h2>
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
              onPointerEnter={() => onHoverPath?.(f.path)}
              onFocus={() => onHoverPath?.(f.path)}
            >
              <span className="min-w-0 flex-1 truncate font-normal leading-relaxed">{f.path}</span>
              <span className="ml-auto shrink-0 text-xs text-diff-add-fg">+{f.added ?? '-'}</span>
              <span className="shrink-0 text-xs text-diff-del-fg">-{f.removed ?? '-'}</span>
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
