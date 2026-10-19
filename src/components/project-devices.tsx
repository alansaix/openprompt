import { useCallback, useEffect, useState, type ReactNode } from 'react';
import {
  CheckIcon,
  CopyIcon,
  FolderIcon,
  GitBranchIcon,
  Link2Icon,
  RefreshCwIcon,
  Unlink2Icon,
} from 'lucide-react';
import { toast } from 'sonner';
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
import { Button } from '@/components/ui/button';
import { Spinner } from '@/components/ui/spinner';
import { cn } from '@/lib/utils';
import {
  linkProject,
  projectIdentity,
  projectMatches,
  unlinkProject,
  type AccountDevice,
  type Project,
  type ProjectIdentity,
  type ProjectMatch,
  type Store,
} from '@/store';
import { SettingsSection } from '@/components/workspace/shared';

/**
 * A project across the user's devices (src-tauri/src/identity.rs): which of
 * them hold it, which repositories each has, what elsewhere may be it, and
 * the controls to link or separate it. openprompt.tech counts a project's
 * usage as one wherever it carries the same ID - never by name alone.
 */

const OS_NAMES: Record<string, string> = { windows: 'Windows', macos: 'Mac', linux: 'Linux' };

/** A device by its OS and the start of its install id - no hostname leaves a machine. */
export function deviceLabel(id: string, devices: AccountDevice[] | undefined) {
  const os = devices?.find(d => d.deviceId === id)?.os ?? '';
  return `${OS_NAMES[os] ?? 'Device'} · ${id.slice(0, 4)}`;
}

/** `frontend`, `frontend and server`, `frontend, server and 2 more`. */
function listNames(names: string[]) {
  if (names.length <= 1) return names[0] ?? '';
  if (names.length === 2) return `${names[0]} and ${names[1]}`;
  if (names.length === 3) return `${names[0]}, ${names[1]} and ${names[2]}`;
  return `${names[0]}, ${names[1]} and ${names.length - 2} more`;
}

/** Why a project on another device may be this one, in a line. */
export function matchReason(m: ProjectMatch) {
  const shared = m.shared.length ? `shares ${listNames(m.shared)}` : '';
  if (m.plain) return `Same name, ${shared}`;
  if (m.shared.length) return `Named “${m.name}” there, ${shared}`;
  return 'Same name, but no repository in common';
}

/** The Create dialog's ask: is this the same project as one on another device? */
export function useProjectMatches(name: string, folders: string[]) {
  const [found, setFound] = useState<{
    suggestions: ProjectMatch[];
    devices: AccountDevice[];
  } | null>(null);
  const key = folders.join('\n');
  useEffect(() => {
    // a repository alone can match, so folders are enough to ask
    if (!folders.length) {
      setFound(null);
      return;
    }
    let live = true;
    const t = setTimeout(() => {
      projectMatches(name.trim(), folders)
        .then(r => live && setFound(r.error || !r.suggestions.length ? null : r))
        .catch(() => live && setFound(null));
    }, 400);
    return () => {
      live = false;
      clearTimeout(t);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `key` stands for folders
  }, [name, key]);
  return found;
}

/** The choice a match should start on: the best one with a repository in common, else separate. */
export const defaultChoice = (matches: ProjectMatch[]) =>
  matches.find(m => m.shared.length > 0)?.uid ?? '';

function ChoiceRow({
  on,
  title,
  detail,
  onClick,
}: {
  on: boolean;
  title: ReactNode;
  detail: ReactNode;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={on}
      onClick={onClick}
      className={cn(
        'flex w-full items-start gap-2.5 rounded-md border px-3 py-2 text-left transition-colors',
        on ? 'border-primary bg-background' : 'border-transparent hover:bg-background/60'
      )}
    >
      <span
        className={cn(
          'mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full border',
          on ? 'border-primary' : 'border-muted-foreground/40'
        )}
      >
        {on && <span className="size-2 rounded-full bg-primary" />}
      </span>
      <span className="min-w-0">
        <span className="block text-sm">{title}</span>
        <span className="block text-xs text-muted-foreground">{detail}</span>
      </span>
    </button>
  );
}

/**
 * In the Create dialog: projects on the user's other devices this one may
 * be. `choice` is the uid to join, or `''` for a separate project.
 */
export function ProjectMatchChoice({
  matches,
  devices,
  choice,
  onChoice,
}: {
  matches: ProjectMatch[];
  devices: AccountDevice[];
  choice: string;
  onChoice: (uid: string) => void;
}) {
  const on = (m: ProjectMatch) => m.devices.map(d => deviceLabel(d, devices)).join(', ');
  return (
    <div className="space-y-2 rounded-lg border bg-muted/40 p-3">
      <div>
        <p className="text-sm font-medium">Already on another of your devices?</p>
        <p className="text-xs text-muted-foreground">
          openprompt.tech counts usage as one project only when it is the same project - never
          because two names match.
        </p>
      </div>
      <div role="radiogroup" aria-label="Same project as" className="flex flex-col gap-1">
        {matches.slice(0, 3).map(m => (
          <ChoiceRow
            key={m.uid}
            on={choice === m.uid}
            onClick={() => onChoice(m.uid)}
            title={
              <>
                Same project as <span className="font-medium">{m.name}</span>
              </>
            }
            detail={`On ${on(m)} · ${matchReason(m)}`}
          />
        ))}
        <ChoiceRow
          on={choice === ''}
          onClick={() => onChoice('')}
          title="A separate project"
          detail="Counted on its own, even under the same name."
        />
      </div>
    </div>
  );
}

/** One row of the repositories table: which devices have it. */
type RepoRow = { id: string; name: string; git: boolean; on: Set<string> };

function repoRows(view: ProjectIdentity): RepoRow[] {
  const me = view.device.id;
  const theirs = new Map((view.linked?.repos ?? []).map(r => [r.id, r]));
  const rows: RepoRow[] = view.repos.map(r => ({
    id: r.id,
    name: r.name,
    git: r.git,
    on: new Set([me, ...(theirs.get(r.id)?.devices ?? [])]),
  }));
  for (const r of view.linked?.repos ?? []) {
    if (!rows.some(x => x.id === r.id)) {
      rows.push({ id: r.id, name: r.name, git: r.git, on: new Set(r.devices) });
    }
  }
  return rows;
}

/** The project's Devices settings. */
export function ProjectDevices({
  project,
  onStore,
}: {
  project: Project;
  onStore: (s: Store) => void;
}) {
  const [view, setView] = useState<ProjectIdentity | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [manual, setManual] = useState('');
  const [confirmUnlink, setConfirmUnlink] = useState(false);

  const load = useCallback(
    async (refresh = false) => {
      setLoading(true);
      try {
        setView(await projectIdentity(project.id, refresh));
      } catch (e) {
        toast.error(String(e));
      } finally {
        setLoading(false);
      }
    },
    [project.id]
  );

  // A link, an unlink, or a join on the last sync changes the uid.
  useEffect(() => {
    void load();
  }, [load, project.uid]);

  const link = async (uid: string) => {
    setBusy(true);
    try {
      onStore(await linkProject(project.id, uid));
      setManual('');
      toast('Linked', {
        description: 'Its usage on openprompt.tech counts as one project with that device’s.',
      });
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const unlink = async () => {
    setBusy(true);
    try {
      onStore(await unlinkProject(project.id));
      toast('Separated', {
        description: 'This project now has an ID of its own on openprompt.tech.',
      });
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (!view) {
    return (
      <div className="flex items-center gap-2 text-sm text-muted-foreground">
        <Spinner /> Reading your devices…
      </div>
    );
  }

  const me = view.device.id;
  const devices = view.devices;
  const linked = view.linked ?? null;
  const label = (id: string) => (id === me ? 'This device' : deviceLabel(id, devices));
  const columns = [me, ...(linked?.devices ?? [])];
  const rows = repoRows(view);
  const partial = rows.some(r => r.on.size < columns.length);
  const suggestions = view.suggestions ?? [];
  const others = view.others ?? [];

  const status = linked
    ? {
        title: `One project on ${columns.length} devices`,
        detail: view.autoLink
          ? 'Joined automatically: the same name and a repository in common.'
          : 'Linked by you.',
      }
    : {
        title: 'Only on this device',
        detail: view.syncOn
          ? 'None of your other devices has synced a project with this ID.'
          : 'Usage sync is off here, so your other devices can’t see this project. Turn it on in Settings → App → Usage on openprompt.tech.',
      };

  return (
    <>
      <SettingsSection
        title="Across your devices"
        description="openprompt.tech counts this project’s usage as one on every device that holds its ID. Projects are never merged by name alone."
        action={
          <Button
            size="icon-sm"
            variant="ghost"
            title="Read your other devices again"
            disabled={loading}
            onClick={() => void load(true)}
          >
            {loading ? <Spinner /> : <RefreshCwIcon />}
            <span className="sr-only">Refresh</span>
          </Button>
        }
      >
        <div className="flex flex-col gap-3 rounded-lg border p-4">
          <div className="flex items-start gap-3">
            <span
              aria-hidden
              className={cn(
                'mt-1.5 size-2 shrink-0 rounded-full',
                linked ? 'bg-emerald-500' : 'bg-muted-foreground/40'
              )}
            />
            <div className="min-w-0">
              <p className="text-sm font-medium">{status.title}</p>
              <p className="text-sm text-muted-foreground">{status.detail}</p>
              {view.error && (
                <p className="mt-1 text-sm text-destructive">
                  Couldn’t read your other devices: {view.error}
                </p>
              )}
            </div>
          </div>
          <div className="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
            <span className="shrink-0">Project ID</span>
            <code className="truncate rounded bg-muted px-1.5 py-0.5 font-mono text-foreground">
              {view.uid}
            </code>
            <Button
              size="icon-xs"
              variant="ghost"
              title="Copy"
              onClick={() =>
                void navigator.clipboard
                  .writeText(view.uid)
                  .then(() => toast('Project ID copied'))
                  .catch(() => {})
              }
            >
              <CopyIcon />
              <span className="sr-only">Copy project ID</span>
            </Button>
          </div>
        </div>
      </SettingsSection>

      <SettingsSection
        title="Repositories"
        description="A repository is known by its git history, so a clone matches under any folder name, and two folders that only share a name stay two. A folder outside git matches by name once projects are linked."
      >
        <div className="overflow-x-auto rounded-lg border">
          <table className="w-full text-sm">
            <thead>
              <tr className="border-b bg-muted/40 text-xs text-muted-foreground">
                <th className="px-3 py-2 text-left font-normal">Repository</th>
                {columns.map(c => (
                  <th key={c} className="px-3 py-2 text-center font-normal whitespace-nowrap">
                    {label(c)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map(r => (
                <tr key={r.id} className="border-b last:border-0">
                  <td className="px-3 py-2">
                    <div className="flex min-w-0 items-center gap-2">
                      {r.git ? (
                        <GitBranchIcon className="size-4 shrink-0 text-muted-foreground" />
                      ) : (
                        <FolderIcon className="size-4 shrink-0 text-muted-foreground" />
                      )}
                      <span className="truncate">{r.name}</span>
                      <span
                        className="shrink-0 font-mono text-xs text-muted-foreground"
                        title={r.git ? `Repository ID ${r.id}` : 'A folder outside git'}
                      >
                        {r.git ? r.id.slice(1, 8) : 'folder'}
                      </span>
                    </div>
                  </td>
                  {columns.map(c => (
                    <td key={c} className="px-3 py-2 text-center">
                      {r.on.has(c) ? (
                        <CheckIcon
                          className="mx-auto size-4 text-emerald-600"
                          aria-label="Has it"
                        />
                      ) : (
                        <span className="text-muted-foreground" aria-label="Doesn't have it">
                          —
                        </span>
                      )}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {partial && (
          <p className="text-xs text-muted-foreground">
            Not every device has every repository. That’s fine: each counts the work done in the
            ones it has, under this one project.
          </p>
        )}
      </SettingsSection>

      {suggestions.length > 0 && (
        <SettingsSection
          title="Possibly the same project"
          description="On your other devices, with this project’s name or one of its repositories."
        >
          <div className="flex flex-col gap-2">
            {suggestions.map(m => (
              <div key={m.uid} className="flex items-center gap-3 rounded-lg border p-3">
                <div className="min-w-0 flex-1">
                  <p className="truncate text-sm">
                    <span className="font-medium">{m.name}</span>{' '}
                    <span className="text-muted-foreground">
                      on {m.devices.map(d => deviceLabel(d, devices)).join(', ')}
                    </span>
                  </p>
                  <p className="text-xs text-muted-foreground">{matchReason(m)}</p>
                </div>
                <Button
                  size="sm"
                  variant={m.shared.length ? 'default' : 'outline'}
                  disabled={busy}
                  onClick={() => void link(m.uid)}
                >
                  <Link2Icon />
                  Link
                </Button>
              </div>
            ))}
          </div>
        </SettingsSection>
      )}

      {others.length > 0 && (
        <SettingsSection
          title="Link by hand"
          description="For a project renamed on another device, or one whose folders aren’t git repositories, where there is nothing to match on."
        >
          <div className="flex gap-2">
            <select
              aria-label="Project on another device"
              className="h-9 min-w-0 flex-1 rounded-md border bg-background px-2 text-sm"
              value={manual}
              disabled={busy}
              onChange={e => setManual(e.target.value)}
            >
              <option value="">Choose a project on another device</option>
              {others.map(o => (
                <option key={o.uid} value={o.uid}>
                  {o.name} — {o.devices.map(d => deviceLabel(d, devices)).join(', ')}
                </option>
              ))}
            </select>
            <Button variant="outline" disabled={!manual || busy} onClick={() => void link(manual)}>
              <Link2Icon />
              Link
            </Button>
          </div>
        </SettingsSection>
      )}

      {linked && (
        <SettingsSection
          title="Separate from your other devices"
          description="Gives this project an ID of its own. Its usage then shows as a project by itself, past days too; the other devices keep theirs."
        >
          <Button
            variant="outline"
            className="w-48 shrink-0"
            disabled={busy}
            onClick={() => setConfirmUnlink(true)}
          >
            <Unlink2Icon />
            Use a separate ID
          </Button>
        </SettingsSection>
      )}

      <AlertDialog open={confirmUnlink} onOpenChange={setConfirmUnlink}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Separate “{project.name}”?</AlertDialogTitle>
            <AlertDialogDescription>
              On openprompt.tech its usage will show as its own project, past days included. The
              project on {linked?.devices.map(d => deviceLabel(d, devices)).join(', ')} keeps its
              ID, and you can link them again any time.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => void unlink()}>Separate</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
