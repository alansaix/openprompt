import * as React from 'react';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
} from '@/components/workspace/shared';
import { PermissionDialog } from '@/components/permission-dialog';
import { PERMISSION_COPY, permissionKey, type PermissionKind } from '@/lib/legal';
import { useAgentStatus } from '@/lib/use-agent-status';
import { LOCKED_BY_TEAM, useTeamRules } from '@/lib/use-team-rules';
import {
  getStore,
  permissionStatus,
  revokePermission,
  type PermissionState,
  type Project,
} from '@/store';

type Row = {
  key: string;
  kind: PermissionKind;
  /** Project or agent id; absent for `ide`, which is machine-wide. */
  id?: string;
  /** What this permission is *about*: a project name, a CLI label. */
  subject?: string;
  grantedAt?: number;
};

/** Grant / revoke list. Settings: CLI + IDE. Agent Settings: project folders. */
export function PermissionsCard({
  kinds,
  title = 'Permissions',
  description = 'What you have allowed OpenPrompt to do on this machine. Revoking takes effect immediately.',
}: {
  kinds: PermissionKind[];
  title?: string;
  description?: string;
}) {
  const captureLocked = !useTeamRules().can('changeCapture');
  const [state, setState] = React.useState<PermissionState | null>(null);
  const roster = useAgentStatus();
  /** Only the CLI rows need the agent roster. */
  const agents = kinds.includes('cli') ? roster : null;
  const [projects, setProjects] = React.useState<Project[]>([]);
  /** The row being revoked, held until the confirm is answered. */
  const [confirming, setConfirming] = React.useState<string>('');
  /** The row being granted, which opens the explaining prompt. */
  const [granting, setGranting] = React.useState<Row | null>(null);

  const load = React.useCallback(() => {
    permissionStatus()
      .then(setState)
      .catch(() => setState(null));
  }, []);

  React.useEffect(load, [load]);
  React.useEffect(() => {
    if (!kinds.includes('project')) return;
    getStore()
      .then(s => setProjects(s.projects))
      .catch(() => setProjects([]));
  }, [kinds]);

  const revoke = async (key: string) => {
    setConfirming('');
    try {
      setState(await revokePermission(key));
      toast('Permission revoked - OpenPrompt will ask again next time');
    } catch (e) {
      toast.error(String(e));
    }
  };

  const granted = state?.granted ?? {};
  const catalogue: Row[] = [
    ...(kinds.includes('ide') ? [{ key: permissionKey('ide'), kind: 'ide' as const }] : []),
    ...(kinds.includes('project')
      ? projects.map((p): Row => ({
          key: permissionKey('project', p.id),
          kind: 'project',
          id: p.id,
          subject: p.name,
        }))
      : []),
    ...(kinds.includes('cli')
      ? (agents?.agents ?? [])
          .filter(a => a.id !== 'openprompt')
          .map((a): Row => ({
            key: permissionKey('cli', a.id),
            kind: 'cli',
            id: a.id,
            subject: a.label,
          }))
      : []),
  ];
  const rows: Row[] = catalogue.map(row => ({ ...row, grantedAt: granted[row.key]?.grantedAt }));

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>{title}</CardTitle>
        <p className={settingsCardDescriptionClass}>{description}</p>
      </CardHeader>
      <CardContent className="pt-(--card-spacing)">
        {/* Cap height so a long project list scrolls inside the card. */}
        {rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            {kinds.includes('project')
              ? 'No projects yet. Add a project to grant folder access.'
              : 'No connected CLIs yet.'}
          </p>
        ) : (
          <ul className="max-h-80 divide-y overflow-y-auto overscroll-contain">
            {rows.map(row => {
              const copy = PERMISSION_COPY[row.kind];
              const on = (row.grantedAt ?? 0) > 0;
              return (
                <li
                  key={row.key}
                  className="flex flex-wrap items-center gap-3 py-3 pr-1 first:pt-0"
                >
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-sm font-normal">
                      {copy.title}
                      {row.subject ? (
                        <span className="text-muted-foreground"> · {row.subject}</span>
                      ) : null}
                    </p>
                    <p className="truncate text-sm text-muted-foreground">
                      {on
                        ? `Granted ${new Date(row.grantedAt!).toLocaleDateString()}`
                        : 'Not granted - OpenPrompt will ask when it needs this'}
                    </p>
                  </div>

                  {!on ? (
                    <Button size="sm" variant="outline" onClick={() => setGranting(row)}>
                      Grant
                    </Button>
                  ) : confirming === row.key ? (
                    <div className="flex items-center gap-2">
                      <span className="text-sm text-muted-foreground">Revoke?</span>
                      <Button size="sm" variant="destructive" onClick={() => void revoke(row.key)}>
                        Revoke
                      </Button>
                      <Button size="sm" variant="outline" onClick={() => setConfirming('')}>
                        Cancel
                      </Button>
                    </div>
                  ) : row.key === 'ide' && captureLocked ? (
                    <span className="text-sm text-muted-foreground" title={LOCKED_BY_TEAM}>
                      Kept on by your team
                    </span>
                  ) : (
                    <Button size="sm" variant="outline" onClick={() => setConfirming(row.key)}>
                      Revoke
                    </Button>
                  )}
                </li>
              );
            })}
          </ul>
        )}

        {granting && (
          <PermissionDialog
            open
            kind={granting.kind}
            id={granting.id}
            subject={granting.subject}
            onOpenChange={open => !open && setGranting(null)}
            onGranted={() => {
              setGranting(null);
              load();
            }}
          />
        )}
      </CardContent>
    </Card>
  );
}
