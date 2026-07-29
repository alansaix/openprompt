import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { getModels, downloadModel, type ModelDownloadEvent, type Store } from '../store';

const IDES: { key: string; label: string; logo: string; invertDark?: boolean }[] = [
  { key: 'claude', label: 'Claude', logo: '/sources/claude.svg' },
  { key: 'cursor', label: 'Cursor', logo: '/sources/cursor.svg', invertDark: true },
  { key: 'antigravity', label: 'Antigravity', logo: '/sources/antigravity.svg' },
];

type Step = 'ides' | 'model' | 'done';

/** Post-signup setup: pick the detected IDEs to capture from, fetch the index
 * model if it's missing, celebrate, hand back to the app. Everything here can
 * be changed later in Settings. */
export function Onboarding({ onDone }: { onDone: (store: Store) => void }) {
  const [step, setStep] = useState<Step>('ides');
  const [detected, setDetected] = useState<Record<string, boolean> | null>(null);
  const [chosen, setChosen] = useState<Record<string, boolean>>({});
  const [modelState, setModelState] = useState<'checking' | 'downloading' | 'error' | 'ready'>(
    'checking'
  );
  const [progress, setProgress] = useState<{ done: number; total: number } | null>(null);
  const finished = useRef(false);

  useEffect(() => {
    invoke<Record<string, boolean>>('detect_ides')
      .then(d => {
        setDetected(d);
        // everything installed starts selected — one click through is the norm
        setChosen(
          Object.fromEntries(
            Object.entries(d)
              .filter(([, v]) => v)
              .map(([k]) => [k, true])
          )
        );
      })
      .catch(() => setDetected({}));
  }, []);

  // model step: skip if present, otherwise download right here
  useEffect(() => {
    if (step !== 'model') return;
    let un: (() => void) | undefined;
    listen<ModelDownloadEvent>('model-download', e => {
      const { phase, done, total } = e.payload;
      if (typeof done === 'number' && typeof total === 'number' && total > 0) {
        setProgress({ done, total });
      }
      if (phase === 'done') setModelState('ready');
      if (phase === 'error') {
        setModelState('error');
        toast.error(e.payload.error ?? 'Download failed');
      }
    }).then(f => {
      un = f;
    });
    getModels()
      .then(ms => {
        if (ms[0]?.downloaded) setModelState('ready');
        else {
          setModelState('downloading');
          setProgress({ done: 0, total: (ms[0]?.downloadMb ?? 45) * 1024 * 1024 });
          downloadModel('index').catch(() => setModelState('error'));
        }
      })
      .catch(() => setModelState('error'));
    return () => un?.();
  }, [step]);

  // once the model resolves (ready or skipped), persist choices and celebrate
  const finish = async () => {
    if (finished.current) return;
    finished.current = true;
    setStep('done');
    try {
      const sources = Object.fromEntries(IDES.map(i => [i.key, chosen[i.key] === true]));
      const store = await invoke<Store>('complete_onboarding', { sources });
      setTimeout(() => onDone(store), 1600); // let the checkmark land
    } catch (e) {
      toast.error(String(e));
      finished.current = false;
      setStep('model');
    }
  };
  useEffect(() => {
    if (step === 'model' && modelState === 'ready') void finish();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step, modelState]);

  const anyInstalled = detected !== null && Object.values(detected).some(Boolean);
  // installed IDEs shown at full brightness; uninstalled hidden — unless
  // nothing was detected, then show all dimmed so the step isn't empty
  const shown = IDES.filter(i => !detected || !anyInstalled || detected[i.key]);
  const pct =
    progress && progress.total > 0
      ? Math.min(100, Math.round((progress.done / progress.total) * 100))
      : null;

  return (
    <div className="relative flex h-full w-full items-center justify-center overflow-hidden bg-background px-6">
      <div
        aria-hidden
        className="pointer-events-none absolute inset-0 bg-[radial-gradient(ellipse_at_50%_0%,oklch(0.7_0.02_250_/_0.18),transparent_55%),radial-gradient(ellipse_at_80%_100%,oklch(0.65_0.03_80_/_0.12),transparent_45%)] dark:bg-[radial-gradient(ellipse_at_50%_0%,oklch(0.45_0.04_250_/_0.35),transparent_55%),radial-gradient(ellipse_at_20%_100%,oklch(0.35_0.03_80_/_0.25),transparent_45%)]"
      />
      <div
        aria-hidden
        className="pointer-events-none absolute inset-0 opacity-[0.35] dark:opacity-[0.2] [background-image:linear-gradient(to_right,oklch(0.5_0_0_/_0.06)_1px,transparent_1px),linear-gradient(to_bottom,oklch(0.5_0_0_/_0.06)_1px,transparent_1px)] [background-size:48px_48px] [mask-image:radial-gradient(ellipse_at_center,black_20%,transparent_70%)]"
      />

      <div className="relative w-full max-w-md animate-in fade-in-0 zoom-in-95 duration-500">
        {step === 'ides' && (
          <div className="flex flex-col gap-6">
            <div className="space-y-1.5 text-center">
              <h1 className="text-xl font-semibold tracking-tight">Where do you prompt?</h1>
              <p className="text-sm text-muted-foreground">
                {anyInstalled
                  ? 'We found these IDEs on your machine. Pick the ones OpenPrompt should capture from.'
                  : 'No supported IDE detected yet — pick the ones you plan to use.'}
              </p>
            </div>
            <div className="grid grid-cols-3 gap-3">
              {shown.map(ide => {
                const on = chosen[ide.key] === true;
                return (
                  <button
                    key={ide.key}
                    type="button"
                    onClick={() => setChosen(c => ({ ...c, [ide.key]: !on }))}
                    className={`flex flex-col items-center gap-2 rounded-xl border p-4 transition-all ${
                      on
                        ? 'border-primary bg-primary/5 shadow-sm'
                        : 'border-border/60 hover:border-border'
                    } ${anyInstalled ? '' : 'opacity-50'}`}
                  >
                    <img
                      src={ide.logo}
                      alt=""
                      className={ide.invertDark ? 'size-8 dark:invert' : 'size-8'}
                    />
                    <span className="text-xs font-medium">{ide.label}</span>
                  </button>
                );
              })}
            </div>
            <div className="flex flex-col items-center gap-3">
              <Button
                className="min-w-40"
                disabled={detected === null}
                onClick={() => setStep('model')}
              >
                Continue
              </Button>
              <p className="text-center text-xs text-muted-foreground">
                You can change this anytime in Settings → Capture sources.
              </p>
            </div>
          </div>
        )}

        {step === 'model' && (
          <div className="flex flex-col items-center gap-5 py-4 text-center">
            <h1 className="text-xl font-semibold tracking-tight">
              Setting up the OpenPrompt index model
            </h1>
            {modelState !== 'error' ? (
              <>
                <div className="space-y-1.5">
                  <div className="h-1.5 w-56 overflow-hidden rounded-full bg-muted">
                    <div
                      className={`h-full rounded-full bg-primary transition-all ${
                        pct === null || modelState === 'checking' ? 'w-1/3 animate-pulse' : ''
                      }`}
                      style={
                        pct === null || modelState === 'checking' ? undefined : { width: `${pct}%` }
                      }
                    />
                  </div>
                  <p className="text-xs tabular-nums text-muted-foreground">
                    {modelState === 'checking'
                      ? 'Checking…'
                      : pct !== null
                        ? `${pct}%`
                        : 'Starting download…'}
                  </p>
                </div>
                <p className="text-sm text-muted-foreground">
                  {modelState === 'checking'
                    ? 'Looking for an existing OpenPrompt index model…'
                    : 'Downloading the OpenPrompt index model (~45 MB). It embeds your code on-device so retrieval understands meaning, not just keywords.'}
                </p>
              </>
            ) : (
              <>
                <p className="text-sm text-muted-foreground">
                  The download didn&apos;t finish. You can retry now, or skip — search falls back to
                  keywords and the model downloads later in Settings.
                </p>
                <div className="flex gap-2">
                  <Button
                    onClick={() => {
                      setModelState('downloading');
                      setProgress({ done: 0, total: 45 * 1024 * 1024 });
                      downloadModel('index').catch(() => setModelState('error'));
                    }}
                  >
                    Retry
                  </Button>
                  <Button variant="outline" onClick={() => void finish()}>
                    Skip for now
                  </Button>
                </div>
              </>
            )}
          </div>
        )}

        {step === 'done' && (
          <div className="flex flex-col items-center gap-4 py-6 text-center">
            <style>{`@keyframes op-draw { to { stroke-dashoffset: 0; } }`}</style>
            <div className="grid size-16 place-items-center rounded-full bg-green-500/10 text-green-600 animate-in zoom-in-50 duration-300 dark:text-green-400">
              <svg width="34" height="34" viewBox="0 0 24 24" fill="none">
                <path
                  d="M20 6L9 17l-5-5"
                  stroke="currentColor"
                  strokeWidth="2.4"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  strokeDasharray="24"
                  strokeDashoffset="24"
                  style={{ animation: 'op-draw 0.5s ease-out 0.25s forwards' }}
                />
              </svg>
            </div>
            <div className="space-y-1">
              <h1 className="text-xl font-semibold tracking-tight">You&apos;re all set</h1>
              <p className="text-sm text-muted-foreground">
                OpenPrompt is capturing in the background.
              </p>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
