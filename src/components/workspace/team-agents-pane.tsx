import * as React from 'react';
import { toast } from 'sonner';
import { ChevronDownIcon, PlusIcon, XIcon } from 'lucide-react';
import { cn } from '@/lib/utils';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import { sidebarNestedItemClass, sidebarSectionLabelClass } from '@/components/workspace/shared';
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
  TeamAgentForm,
  useAgentModelOptions,
  type TeamDraft,
} from '@/components/agent-settings-view';
import {
  accountState,
  deleteTeamAgent,
  listTeamAgents,
  saveTeamAgent,
  TEAM_AGENTS_CHANGED,
  PENDING_TEAM_AGENTS,
  type PendingTeamAgentsDetail,
  type TeamAgent,
} from '@/store';

/**
 * The project's named agents, above the chat history. Same form and same model
 * options as Settings - one agent, one place it is defined.
 */
export function TeamAgentsPane({
  projectId,
  folder,
  headerless = false,
  bindCreate,
  onMeta,
}: {
  projectId: string;
  folder: string;
  /** The Agent CLIs rail draws the section title. This pane is only the list. */
  headerless?: boolean;
  /** The rail's + calls this to open the new-agent form. */
  bindCreate?: React.MutableRefObject<(() => void) | null>;
  onMeta?: (meta: {
    count: number;
    limit: number | null;
    atLimit: boolean;
    locked: boolean;
  }) => void;
}) {
  const [team, setTeam] = React.useState<TeamAgent[]>([]);
  const [pending, setPending] = React.useState<string[]>([]);
  const [open, setOpen] = React.useState(true);
  const [draft, setDraft] = React.useState<TeamDraft | null>(null);
  const [busy, setBusy] = React.useState(false);
  const [confirmDelete, setConfirmDelete] = React.useState<TeamAgent | null>(null);
  const { agents } = useAgentModelOptions();
  /** Plan ceiling from Cognito; null is unlimited (Pro and Team). */
  const [limit, setLimit] = React.useState<number | null>(null);

  React.useEffect(() => {
    accountState(false)
      .then(a => setLimit(a.tier === 'free' ? (a.teamAgents?.limit ?? 3) : null))
      .catch(() => setLimit(null));
  }, []);

  const atLimit = limit !== null && team.length >= limit;
  // Locked by the team: the roster shows, nothing in it changes.
  const locked = !useTeamRules().can('manageTeamAgents');
  const shown = headerless || open;

  React.useEffect(() => {
    onMeta?.({ count: team.length, limit, atLimit, locked });
  }, [team.length, limit, atLimit, locked, onMeta]);

  React.useEffect(() => {
    if (!bindCreate) return;
    bindCreate.current = () => {
      if (atLimit || locked) return;
      setDraft({ name: '', description: '', url: '', model: '' });
    };
    return () => {
      bindCreate.current = null;
    };
  }, [bindCreate, atLimit, locked]);

  const reload = React.useCallback(() => {
    listTeamAgents(projectId)
      .then(setTeam)
      .catch(() => setTeam([]));
  }, [projectId]);

  React.useEffect(() => reload(), [reload]);

  // A save from Settings (or anywhere else) lands in this list too.
  React.useEffect(() => {
    const on = () => reload();
    window.addEventListener(TEAM_AGENTS_CHANGED, on);
    return () => window.removeEventListener(TEAM_AGENTS_CHANGED, on);
  }, [reload]);

  React.useEffect(() => {
    const on = (e: Event) => {
      const d = (e as CustomEvent<PendingTeamAgentsDetail>).detail;
      if (!d || d.projectId !== projectId) return;
      setPending(d.names ?? []);
    };
    window.addEventListener(PENDING_TEAM_AGENTS, on);
    return () => {
      window.removeEventListener(PENDING_TEAM_AGENTS, on);
      setPending([]);
    };
  }, [projectId]);

  const save = async () => {
    const name = draft?.name.trim();
    if (!draft || !name || busy) return;
    setBusy(true);
    try {
      // url and model ride along so editing a name never drops a remote agent's address
      await saveTeamAgent(projectId, name, draft.description, draft.url, draft.id, draft.model);
      reload();
      setDraft(null);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (agent: TeamAgent) => {
    try {
      await deleteTeamAgent(agent.id);
      reload();
      toast(`Removed ${agent.name}`);
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className={headerless ? 'flex min-h-0 flex-1 flex-col' : 'shrink-0 pt-2'}>
      {!headerless && (
        <div className="flex h-7 items-center gap-1 px-2">
          <button
            type="button"
            aria-expanded={open}
            className={sidebarSectionLabelClass}
            onClick={() => setOpen(v => !v)}
          >
            <ChevronDownIcon
              className={'size-3.5 shrink-0 transition-transform' + (open ? '' : ' -rotate-90')}
            />
            Agents
          </button>
          <span className="ml-auto shrink-0 text-[11px] text-muted-foreground">
            {limit !== null
              ? `${team.length}/${limit}`
              : team.length
                ? `${team.length} active`
                : ''}
          </span>
          <button
            type="button"
            disabled={atLimit || locked}
            title={
              locked
                ? LOCKED_BY_TEAM
                : atLimit
                  ? `Your plan keeps up to ${limit} agents per project`
                  : 'Create an agent for this project'
            }
            className="flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-sidebar-accent hover:text-foreground disabled:opacity-40"
            onClick={() => setDraft({ name: '', description: '', url: '', model: '' })}
          >
            <PlusIcon className="size-3.5" />
          </button>
        </div>
      )}

      {shown && atLimit && (
        <p className="pb-1 pr-2 pl-5 text-[11px] text-muted-foreground">
          {limit} of {limit} used. Upgrade to Pro for unlimited agents.
        </p>
      )}
      {shown && (
        <div className={headerless ? 'min-h-0 flex-1 overflow-y-auto' : 'max-h-40 overflow-y-auto'}>
          {team.length === 0 && pending.length === 0 ? (
            <p className="py-1.5 pr-2 pl-5 text-xs text-muted-foreground">No agents yet</p>
          ) : (
            <ul>
              {team.map(a => (
                <li key={a.id}>
                  <div className={cn(sidebarNestedItemClass, 'group relative')}>
                    <button
                      type="button"
                      className="flex min-w-0 flex-1 items-center gap-2"
                      title={a.description || a.name}
                      disabled={locked}
                      onClick={() =>
                        setDraft({
                          id: a.id,
                          name: a.name,
                          description: a.description,
                          url: a.url,
                          model: a.model,
                        })
                      }
                    >
                      <span className="min-w-0 truncate">@{a.name}</span>
                    </button>
                    {!locked && (
                      <button
                        type="button"
                        aria-label={`Delete ${a.name}`}
                        className="absolute top-1/2 right-1.5 flex size-6 -translate-y-1/2 items-center justify-center rounded-md text-muted-foreground opacity-0 hover:text-destructive group-focus-within:opacity-100 group-hover:opacity-100 focus-visible:opacity-100"
                        onClick={() => setConfirmDelete(a)}
                      >
                        <XIcon className="size-3.5" />
                      </button>
                    )}
                  </div>
                </li>
              ))}
              {pending.map(name => (
                <li key={`pending-${name}`}>
                  <button
                    type="button"
                    disabled={atLimit || locked}
                    title={
                      locked
                        ? LOCKED_BY_TEAM
                        : atLimit
                          ? `Your plan keeps up to ${limit} agents per project`
                          : `Create @${name}`
                    }
                    className={cn(
                      sidebarNestedItemClass,
                      'text-muted-foreground disabled:opacity-50'
                    )}
                    onClick={() => setDraft({ name, description: '', url: '', model: '' })}
                  >
                    <span className="min-w-0 truncate">@{name}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      <AlertDialog open={draft !== null} onOpenChange={o => !o && !busy && setDraft(null)}>
        <AlertDialogContent className="data-[size=default]:sm:max-w-lg">
          <AlertDialogHeader>
            <AlertDialogTitle>{draft?.id ? 'Edit agent' : 'New agent'}</AlertDialogTitle>
            <AlertDialogDescription>
              A named role you can @mention in a task. The pipeline gives it the description as its
              system prompt.
            </AlertDialogDescription>
          </AlertDialogHeader>
          {draft && (
            <TeamAgentForm
              draft={draft}
              projectId={projectId}
              folder={folder}
              agents={agents}
              busy={busy}
              onChange={setDraft}
              onSave={() => void save()}
              onCancel={() => setDraft(null)}
            />
          )}
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog open={confirmDelete !== null} onOpenChange={o => !o && setConfirmDelete(null)}>
        <AlertDialogContent className="data-[size=default]:sm:max-w-md">
          <AlertDialogHeader>
            <AlertDialogTitle>Delete {confirmDelete?.name}?</AlertDialogTitle>
            <AlertDialogDescription>
              Tasks can no longer @mention this agent. Saved chats keep what it already did.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel className="h-9">Cancel</AlertDialogCancel>
            <AlertDialogAction
              className="h-9 bg-destructive text-white hover:bg-destructive/90"
              onClick={e => {
                e.preventDefault();
                const target = confirmDelete;
                setConfirmDelete(null);
                if (target) void remove(target);
              }}
            >
              Delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
