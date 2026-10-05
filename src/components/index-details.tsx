import { useCallback, useEffect, useState, type ReactNode } from 'react';
import {
  AlertTriangleIcon,
  ChevronRightIcon,
  FolderIcon,
  GitBranchIcon,
  SearchIcon,
} from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Spinner } from '@/components/ui/spinner';
import { AgentLogo, SettingsSection } from '@/components/workspace/shared';
import { fmtAgo, fmtCompact, fmtInt } from '@/lib/usage';
import { cn } from '@/lib/utils';
import {
  indexPreview,
  type GitInfo,
  type IndexDetails,
  type IndexPreview,
  type IndexRepo,
} from '@/store';

/** What a block of text costs an agent to read, roughly: four chars a token. */
const tokens = (chars: number) => `~${fmtCompact(Math.round(chars / 4))} tokens`;

const files = (n: number) => `${fmtInt(n)} file${n === 1 ? '' : 's'}`;

/** Prompt sources by the logo they show under. */
const SOURCE_LOGO: Record<string, string> = { vscode: 'copilot', agent: 'openprompt' };

const SOURCE_LABEL: Record<string, string> = {
  claude: 'Claude',
  cursor: 'Cursor',
  codex: 'Codex',
  antigravity: 'Antigravity',
  vscode: 'VS Code',
  agent: 'Agent Mode',
};

function Warning({ children }: { children: ReactNode }) {
  return (
    <div className="flex items-start gap-2 rounded-md border border-amber-500/40 bg-amber-500/5 px-3 py-2 text-xs leading-relaxed text-amber-700 dark:text-amber-400">
      <AlertTriangleIcon className="mt-0.5 size-3.5 shrink-0" />
      <span>{children}</span>
    </div>
  );
}

/** A label / value row of a repository card. */
function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0">{children}</dd>
    </>
  );
}

/** `name 12 · other 3`, the counts muted. */
function Counts({ items }: { items: { name: string; files: number }[] }) {
  return (
    <span className="flex flex-wrap gap-x-3 gap-y-1">
      {items.map(i => (
        <span key={i.name} className="whitespace-nowrap">
          {i.name} <span className="tabular-nums text-muted-foreground">{fmtInt(i.files)}</span>
        </span>
      ))}
    </span>
  );
}

function RepoCard({
  repo: r,
  cap,
  maxFileKb,
  branch,
  now,
}: {
  repo: IndexRepo;
  cap: number;
  maxFileKb: number;
  branch?: string | null;
  now: number;
}) {
  const s = r.survey;
  // Prompt-changed files are indexed on top of the walk, so the indexed count
  // can pass what the walk found; coverage is of the walk.
  const covered = s ? Math.min(r.files, s.source) : 0;
  const pct = s && s.source > 0 ? Math.round((covered / s.source) * 100) : 0;
  const capped = s ? s.source > cap : false;
  const leftOut = [
    s?.secret ? `${fmtInt(s.secret)} secret` : null,
    s?.generated ? `${fmtInt(s.generated)} generated` : null,
    s?.binary ? `${fmtInt(s.binary)} binary` : null,
    s?.large ? `${fmtInt(s.large)} over ${maxFileKb} KB` : null,
  ].filter((x): x is string => x !== null);

  return (
    <article className="rounded-lg border p-4">
      <header className="flex items-start gap-2">
        <FolderIcon
          className={cn(
            'mt-0.5 size-4 shrink-0',
            r.missing ? 'text-destructive' : 'text-muted-foreground'
          )}
        />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-sm font-medium">{r.name}</h3>
            {branch && (
              <Badge variant="outline" className="h-5 gap-1 font-normal">
                <GitBranchIcon className="size-3" />
                {branch}
              </Badge>
            )}
            {r.missing && (
              <Badge variant="outline" className="h-5 border-destructive/40 text-destructive">
                Missing
              </Badge>
            )}
          </div>
          <p className="truncate text-xs text-muted-foreground" title={r.folder}>
            {r.folder}
          </p>
        </div>
        <div className="shrink-0 text-right">
          <div className="text-sm tabular-nums">{files(r.files)}</div>
          <div className="text-xs tabular-nums text-muted-foreground">{tokens(r.chars)}</div>
        </div>
      </header>

      {r.missing ? (
        <p className="mt-3 text-sm text-muted-foreground">
          The folder is gone from disk (deleted, moved, or on a drive that isn&apos;t mounted). Its
          files stay out of the index until it is back.
        </p>
      ) : r.files === 0 ? (
        <p className="mt-3 text-sm text-muted-foreground">Not indexed yet. Sync builds it.</p>
      ) : null}

      {s && !r.missing && s.source === 0 && (
        <p className="mt-3 text-xs text-muted-foreground">
          No text files to index here
          {r.files > 0 ? ': what it holds are files prompts changed' : ''}.
        </p>
      )}
      {s && !r.missing && s.source > 0 && (
        <div className="mt-3 space-y-1.5">
          <div
            className="h-1.5 overflow-hidden rounded-full bg-muted"
            role="meter"
            aria-label={`${r.name} index coverage`}
            aria-valuenow={pct}
            aria-valuemin={0}
            aria-valuemax={100}
          >
            <div
              className={cn('h-full rounded-full', capped ? 'bg-amber-500' : 'bg-primary')}
              style={{ width: `${pct}%` }}
            />
          </div>
          <p className="text-xs tabular-nums text-muted-foreground">
            {fmtInt(covered)} of {fmtInt(s.source)}
            {s.truncated ? '+' : ''} text files indexed
            {r.lastIndexedAt > 0 ? ` · updated ${fmtAgo(r.lastIndexedAt, now)}` : ''}
          </p>
        </div>
      )}
      {capped && s && (
        <div className="mt-2">
          <Warning>
            The index takes at most {fmtInt(cap)} files from one folder, so about{' '}
            {fmtInt(s.source - cap)} here can&apos;t be searched. Add the subfolders that matter
            with Add → Folder: each gets {fmtInt(cap)} of its own.
          </Warning>
        </div>
      )}

      {(r.files > 0 || r.prompts > 0) && (
        <dl className="mt-4 grid grid-cols-[8rem_minmax(0,1fr)] gap-x-4 gap-y-2.5 text-sm">
          {r.languages.length > 0 && (
            <Row label="Languages">
              <Counts items={r.languages} />
            </Row>
          )}
          {r.frameworks.length > 0 && <Row label="Stack">{r.frameworks.join(' · ')}</Row>}
          {r.dirs.length > 0 && (
            <Row label="Folders">
              <Counts items={r.dirs} />
            </Row>
          )}
          <Row label="Prompts">
            {r.prompts === 0 ? (
              <span className="text-muted-foreground">None captured here yet</span>
            ) : (
              <span className="flex flex-wrap items-center gap-x-3 gap-y-1">
                <span className="tabular-nums">
                  {fmtInt(r.prompts)}
                  <span className="text-muted-foreground">
                    {' '}
                    · last {fmtAgo(r.lastPromptAt, now)}
                  </span>
                </span>
                {r.sources.map(src => (
                  <span
                    key={src.source}
                    className="flex items-center gap-1 whitespace-nowrap"
                    title={SOURCE_LABEL[src.source] ?? src.source}
                  >
                    <AgentLogo id={SOURCE_LOGO[src.source] ?? src.source} className="size-3.5" />
                    <span className="tabular-nums text-muted-foreground">
                      {fmtInt(src.prompts)}
                    </span>
                  </span>
                ))}
              </span>
            )}
          </Row>
          {r.changedFiles > 0 && (
            <Row label="Changed by prompts">
              <span className="tabular-nums">{files(r.changedFiles)}</span>
              <ul className="mt-1 space-y-0.5">
                {r.hotspots.slice(0, 5).map(h => (
                  <li key={h.path} className="flex items-baseline gap-2 text-xs">
                    <span className="truncate font-mono" title={h.path}>
                      {h.path}
                    </span>
                    <span className="shrink-0 tabular-nums text-muted-foreground">
                      {fmtInt(h.changes)}×
                    </span>
                  </li>
                ))}
              </ul>
            </Row>
          )}
          {s && (leftOut.length > 0 || s.skippedDirs.length > 0) && (
            <Row label="Left out">
              <span className="text-muted-foreground">
                {leftOut.length > 0 && <span className="block">{leftOut.join(' · ')} files</span>}
                <span className="block">
                  Never walked: {[...s.skippedDirs, 'hidden folders'].join(', ')}
                </span>
              </span>
            </Row>
          )}
        </dl>
      )}
    </article>
  );
}

/** The index of one project, folder by folder, then what else it holds. */
export function IndexRepos({ details: d, git }: { details: IndexDetails | null; git: GitInfo[] }) {
  if (!d) {
    return (
      <div className="flex items-center gap-2 text-sm text-muted-foreground">
        <Spinner /> Reading the index…
      </div>
    );
  }
  const now = Date.now();
  const saved = [
    { label: 'Prompts', size: d.saved.prompts },
    { label: 'Notes', size: d.saved.notes },
    { label: 'Agent Mode chats', size: d.saved.chats },
    { label: 'Agent transcripts', size: d.saved.agentTasks },
  ].filter(x => x.size.files > 0);

  return (
    <>
      <SettingsSection
        title="By repository"
        description={`What the index holds of each project folder, and what it leaves out. It takes up to ${fmtInt(d.cap)} text files per folder, ${d.maxFileKb} KB each.`}
      >
        <div className="flex flex-col gap-3">
          {d.repos.map(r => (
            <RepoCard
              key={r.folder}
              repo={r}
              cap={d.cap}
              maxFileKb={d.maxFileKb}
              branch={git.find(g => g.folder === r.folder)?.branch}
              now={now}
            />
          ))}
        </div>
      </SettingsSection>

      <SettingsSection
        title="Also in the index"
        description="Saved work agents can search alongside the code."
      >
        <dl className="grid grid-cols-[minmax(0,1fr)_auto_auto] gap-x-4 gap-y-2 text-sm">
          {saved.map(x => (
            <div key={x.label} className="contents">
              <dt>{x.label}</dt>
              <dd className="text-right tabular-nums">{fmtInt(x.size.files)}</dd>
              <dd className="text-right tabular-nums text-muted-foreground">
                {tokens(x.size.chars)}
              </dd>
            </div>
          ))}
          {d.roots.map(root => (
            <div key={root.path} className="contents">
              <dt className="truncate" title={root.path}>
                Added {root.kind}: {root.path}
              </dt>
              <dd className="text-right tabular-nums">{fmtInt(root.files)}</dd>
              <dd className="text-right tabular-nums text-muted-foreground">
                {tokens(root.chars)}
              </dd>
            </div>
          ))}
          {d.outside.files > 0 && (
            <div className="contents">
              <dt title={d.outside.sample.join('\n')}>Changed files outside the folders</dt>
              <dd className="text-right tabular-nums">{fmtInt(d.outside.files)}</dd>
              <dd className="text-right tabular-nums text-muted-foreground">
                {tokens(d.outside.chars)}
              </dd>
            </div>
          )}
          <div className="col-span-3 border-t" aria-hidden />
          <div className="contents font-medium">
            <dt>Whole index</dt>
            <dd className="text-right tabular-nums">{fmtInt(d.total.files)}</dd>
            <dd className="text-right tabular-nums text-muted-foreground">
              {tokens(d.total.chars)}
            </dd>
          </div>
        </dl>
        {d.unplacedPrompts > 0 && (
          <p className="text-xs text-muted-foreground">
            {fmtInt(d.unplacedPrompts)} prompt{d.unplacedPrompts === 1 ? ' was' : 's were'} typed
            with no folder or outside the project folders, so no repository claims{' '}
            {d.unplacedPrompts === 1 ? 'it' : 'them'}.
          </p>
        )}
        <p className="text-xs text-muted-foreground">
          Agents never read the whole index: each question pulls the few files and lines that match
          it. Preview shows what that is.
        </p>
      </SettingsSection>
    </>
  );
}

/** One search hit: its repository, path, and the lines a search returns. */
function PreviewFile({
  file,
  open: initial,
}: {
  file: IndexPreview['files'][number];
  open: boolean;
}) {
  const [open, setOpen] = useState(initial);
  return (
    <li className="rounded-lg border">
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-sm outline-none hover:bg-muted/50 focus-visible:ring-2 focus-visible:ring-ring/50"
        aria-expanded={open}
        onClick={() => setOpen(o => !o)}
      >
        <ChevronRightIcon
          className={cn(
            'size-4 shrink-0 text-muted-foreground transition-transform',
            open && 'rotate-90'
          )}
        />
        {file.repo && (
          <Badge variant="outline" className="h-5 shrink-0 font-normal">
            {file.repo}
          </Badge>
        )}
        <span className="truncate font-mono text-xs" title={file.path}>
          {file.rel}
        </span>
        <span className="ml-auto shrink-0 text-xs tabular-nums text-muted-foreground">
          {file.windows.map(w => (w.from === w.to ? w.from : `${w.from}-${w.to}`)).join(', ')}
        </span>
      </button>
      {open && (
        <div className="overflow-x-auto border-t font-mono text-xs leading-relaxed">
          {file.windows.map((w, i) => (
            <div key={w.from} className={cn(i > 0 && 'border-t border-dashed')}>
              {w.text
                .replace(/\n$/, '')
                .split('\n')
                .map((line, j) => (
                  <div key={j} className="flex">
                    <span className="w-12 shrink-0 select-none pr-3 text-right tabular-nums text-muted-foreground">
                      {w.from + j}
                    </span>
                    <span className="whitespace-pre pr-3">{line}</span>
                  </div>
                ))}
            </div>
          ))}
        </div>
      )}
    </li>
  );
}

/** Ask the index the way an agent would, and see what it hands back. */
export function IndexPreviewPanel({ projectId }: { projectId: string }) {
  const [query, setQuery] = useState('');
  const [ran, setRan] = useState('');
  const [result, setResult] = useState<IndexPreview | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = useCallback(
    async (q: string) => {
      setLoading(true);
      setError(null);
      try {
        setResult(await indexPreview(projectId, q.trim()));
        setRan(q.trim());
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [projectId]
  );

  // the overview first: what an agent gets before it says what it is doing
  useEffect(() => {
    setQuery('');
    void run('');
  }, [run]);

  return (
    <>
      <SettingsSection
        title="What agents see"
        description="Ask the way you would ask an agent in your IDE. This is what OpenPrompt's MCP server hands it: the saved context trimmed to the task, then the files and lines a search finds."
      >
        <form
          className="flex gap-2"
          onSubmit={e => {
            e.preventDefault();
            void run(query);
          }}
        >
          <Input
            value={query}
            onChange={e => setQuery(e.target.value)}
            placeholder="e.g. fix the github login redirect"
            aria-label="Task to preview"
          />
          <Button type="submit" disabled={loading}>
            {loading ? <Spinner /> : <SearchIcon />}
            Preview
          </Button>
        </form>
        {error && <p className="text-sm text-destructive">{error}</p>}
        {result && !result.contextOn && (
          <Warning>
            Project context is off for this project (Instructions → Send with Enhance), so agents
            get nothing from the index. The preview shows what they would get with it on.
          </Warning>
        )}
        {result && result.terms.length > 0 && (
          <p className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
            <span>Matched as</span>
            {result.terms.map(t => (
              <code key={t} className="rounded bg-muted px-1.5 py-0.5 font-mono text-foreground">
                {t}
              </code>
            ))}
            <span>(* also finds longer words: delet* → delete, deleted, deleting)</span>
          </p>
        )}
      </SettingsSection>

      {result && (
        <SettingsSection
          title={
            <span className="flex items-baseline gap-2">
              <code className="font-mono">project_context</code>
              <span className="font-normal text-muted-foreground">
                {tokens(result.contextChars)}
              </span>
            </span>
          }
          description={
            ran
              ? 'The saved context trimmed to this task: goal, instructions, stack, and the notes and earlier work it names.'
              : 'No task given: the overview an agent gets.'
          }
        >
          <pre className="max-h-96 overflow-auto whitespace-pre-wrap rounded-lg border bg-muted/30 p-3 font-mono text-xs leading-relaxed">
            {result.context}
          </pre>
        </SettingsSection>
      )}

      {result && ran && (
        <SettingsSection
          title={
            <span className="flex items-baseline gap-2">
              <code className="font-mono">search_project</code>
              <span className="font-normal text-muted-foreground">
                {tokens(result.searchChars)}
              </span>
            </span>
          }
          description={
            !result.indexOn
              ? 'The file index is off for this project, so a search finds nothing.'
              : result.files.length === 0
                ? 'Nothing in the index matches. Try identifiers, file names, or other words of four letters or more.'
                : `${result.files.length} file${result.files.length === 1 ? '' : 's'}, best first. Asked for paths only, the answer is ${tokens(result.pathsChars)}.`
          }
        >
          {result.files.length > 0 && (
            <ul className="flex flex-col gap-2">
              {result.files.map((f, i) => (
                <PreviewFile key={f.path} file={f} open={i < 2} />
              ))}
            </ul>
          )}
        </SettingsSection>
      )}
    </>
  );
}
