import * as React from 'react';
import { toast } from 'sonner';
import { ChevronDownIcon, PlusIcon, XIcon } from 'lucide-react';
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
  type TeamAgent,
} from '@/store';

/**
 * The project's named agents, above the chat history. Same form and same model
 * options as Settings - one agent, one place it is defined.
 */
export function TeamAgentsPane({ projectId, folder }: { projectId: string; folder: string }) {
  const [team, setTeam] = React.useState<TeamAgent[]>([]);
  const [open, setOpen] = React.useState(true);
  const [draft, setDraft] = React.useState<TeamDraft | null>(null);
  const [busy, setBusy] = React.useState(false);
  const [confirmDelete, setConfirmDelete] = React.useState<TeamAgent | null>(null);
  const { agents, includeOpenPrompt, hostedModels } = useAgentModelOptions();
  /** Plan ceiling from Cognito; null is unlimited (Pro and Team). */
  const [limit, setLimit] = React.useState<number | null>(null);

  React.useEffect(() => {
    accountState(false)
      .then(a => setLimit(a.tier === 'free' ? (a.teamAgents?.limit ?? 3) : null))
      .catch(() => setLimit(null));
  }, []);

  const atLimit = limit !== null && team.length >= limit;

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
    <div className="shrink-0 border-b bg-card">
      <div className="flex h-9 items-center gap-2 pr-1.5 pl-3">
        <button
          type="button"
          aria-expanded={open}
          className="flex min-w-0 items-center gap-1.5 text-xs font-medium text-muted-foreground hover:text-foreground"
          onClick={() => setOpen(v => !v)}
        >
          <ChevronDownIcon
            className={'size-3.5 shrink-0 transition-transform' + (open ? '' : ' -rotate-90')}
          />
          Agents
          {limit !== null ? ` (${team.length}/${limit})` : team.length ? ` (${team.length})` : ''}
        </button>
        <Button
          variant={atLimit ? 'outline' : 'default'}
          size="sm"
          disabled={atLimit}
          className="ml-auto h-7 shrink-0 gap-1.5 rounded-sm px-2 text-sm font-normal"
          title={
            atLimit
              ? `Your plan keeps up to ${limit} agents per project`
              : 'Create an agent for this project'
          }
          onClick={() => setDraft({ name: '', description: '', url: '', model: '' })}
        >
          <PlusIcon className="size-3.5" />
          New agent
        </Button>
      </div>

      {open && atLimit && (
        <p className="px-3 pb-2 text-xs text-muted-foreground">
          {limit} of {limit} used. Upgrade to Pro for unlimited agents.
        </p>
      )}
      {open && (
        <div className="max-h-48 overflow-y-auto pb-1">
          {team.length === 0 ? (
            <p className="px-3 pb-2 text-xs text-muted-foreground">
              No agents yet. Create one to @mention it in a task.
            </p>
          ) : (
            team.map(a => (
              <div key={a.id} className="group flex items-center gap-1 px-1.5">
                <button
                  type="button"
                  className="min-w-0 flex-1 truncate rounded-md px-1.5 py-1 text-left text-sm hover:bg-secondary/50"
                  title={a.description || a.name}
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
                  @{a.name}
                </button>
                <button
                  type="button"
                  aria-label={`Delete ${a.name}`}
                  className="shrink-0 rounded-md p-1 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-destructive focus-visible:opacity-100"
                  onClick={() => setConfirmDelete(a)}
                >
                  <XIcon className="size-3.5" />
                </button>
              </div>
            ))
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
              includeOpenPrompt={includeOpenPrompt}
              hostedModels={hostedModels}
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
