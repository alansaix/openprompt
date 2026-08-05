import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from '@/components/ui/card';
import { downloadModel, getModels, type ModelDownloadEvent, type ModelStatus } from '@/store';
import {
  settingsCardDescriptionClass,
  settingsCardTitleClass,
} from '@/components/workspace/shared';

/** The local embedding model used to index project files: size, state, and the
 *  download, which streams progress as `model-download` events. */
export function ModelsCard() {
  const [models, setModels] = useState<ModelStatus[]>([]);
  // per-model download state; a missing key means idle
  const [progress, setProgress] = useState<Record<string, ModelDownloadEvent>>({});
  const refresh = () =>
    getModels()
      .then(setModels)
      .catch(() => {});
  useEffect(() => {
    refresh();
    const un = listen<ModelDownloadEvent>('model-download', e => {
      setProgress(p => ({ ...p, [e.payload.which]: e.payload }));
      if (e.payload.phase === 'done') {
        toast('Model downloaded');
        refresh();
      }
      if (e.payload.phase === 'error') toast.error(e.payload.error ?? 'Download failed');
    });
    return () => {
      un.then(f => f());
    };
  }, []);
  const start = async (which: string) => {
    setProgress(p => ({ ...p, [which]: { which: which as 'index', phase: 'downloading' } }));
    try {
      await downloadModel(which);
    } catch (e) {
      toast.error(String(e));
    }
  };
  const model = models[0];
  const headerProgress = model ? progress[model.which] : undefined;
  const headerBusy = headerProgress?.phase === 'downloading';
  const headerIncomplete = model && !model.downloaded && (model.incomplete || model.sizeMb > 0);

  return (
    <Card>
      <CardHeader className="border-b">
        <CardTitle className={settingsCardTitleClass}>OpenPrompt index model</CardTitle>
        <CardDescription className={settingsCardDescriptionClass}>
          Downloaded once; after that, semantic indexing runs on your machine with no API calls.
        </CardDescription>
        {model ? (
          <CardAction>
            {model.downloaded ? (
              <Badge variant="secondary">Downloaded · {model.sizeMb} MB</Badge>
            ) : headerIncomplete ? (
              <Badge variant="outline">
                Incomplete · {model.sizeMb} / {model.downloadMb} MB
              </Badge>
            ) : headerBusy ? (
              <Badge variant="outline">Downloading…</Badge>
            ) : (
              <Badge variant="outline">Not downloaded · {model.downloadMb} MB</Badge>
            )}
          </CardAction>
        ) : null}
      </CardHeader>
      <CardContent className="space-y-5 pt-(--card-spacing)">
        {models.map(m => {
          const p = progress[m.which];
          const busy = p?.phase === 'downloading';
          const pct = busy && p.total ? Math.round(((p.done ?? 0) / p.total) * 100) : null;
          const incomplete = !m.downloaded && (m.incomplete || m.sizeMb > 0);
          return (
            <div key={m.which} className="flex items-start justify-between gap-4">
              <div className="space-y-1">
                <p className="text-sm text-muted-foreground">
                  {incomplete && !busy
                    ? 'The last download didn’t finish. Retry to clear the partial files and download again.'
                    : m.detail}
                </p>
                {busy && (
                  <div className="mt-2 space-y-1">
                    <div className="h-1.5 w-56 overflow-hidden rounded-full bg-muted">
                      <div
                        className={`h-full rounded-full bg-primary transition-all ${pct === null ? 'w-1/3 animate-pulse' : ''}`}
                        style={pct === null ? undefined : { width: `${pct}%` }}
                      />
                    </div>
                    <p className="text-xs text-muted-foreground">
                      {p.file ? `${p.file} — ` : ''}
                      {pct !== null ? `${pct}%` : 'downloading…'}
                    </p>
                  </div>
                )}
              </div>
              {!m.downloaded && (
                <Button size="sm" disabled={busy} onClick={() => start(m.which)}>
                  {busy ? 'Downloading…' : incomplete ? 'Retry' : 'Download'}
                </Button>
              )}
            </div>
          );
        })}
      </CardContent>
    </Card>
  );
}
