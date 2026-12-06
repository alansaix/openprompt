import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';

import { Button } from '@/components/ui/button';
import { CAPTURE_SOURCES, sourceMeta } from '@/components/workspace/shared';
import { useGithubConnect } from '@/lib/use-github';
import { usePithubConnect } from '@/lib/use-pithub';
import { PithubMark } from '@/components/pithub-card';
import { permissionKey, WEB_NAME } from '@/lib/legal';
import {
  ONBOARDING_STEPS,
  SETUP_SECTIONS,
  stepsCompleted,
  type SetupStep,
} from '@/lib/setup-sections';
import { grantPermission, type Store } from '@/store';

/** The tools capture can read, as the first screen offers them, by their installed names. */
const tools = () => CAPTURE_SOURCES.map(key => ({ key, ...sourceMeta(key) }));

type Step = SetupStep | 'done';

function OnboardingProgress({ steps, step }: { steps: SetupStep[]; step: Step }) {
  const completed = stepsCompleted(steps, step);
  return (
    <div
      className="flex justify-center gap-1.5"
      role="progressbar"
      aria-label="Setup progress"
      aria-valuemin={0}
      aria-valuemax={steps.length}
      aria-valuenow={completed}
      aria-valuetext={`${completed} of ${steps.length} steps done`}
    >
      {steps.map((id, i) => (
        <div
          key={id}
          className={`h-1 w-8 rounded-full transition-colors duration-300 ${
            i < completed ? 'bg-primary' : i === completed ? 'bg-primary/50' : 'bg-primary/25'
          }`}
        />
      ))}
    </div>
  );
}

function GithubMark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" fill="currentColor" aria-hidden className={className}>
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82a7.6 7.6 0 0 1 2-.27c.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8Z" />
    </svg>
  );
}

/** First-run setup: the tools to capture from, Pithub, GitHub, then hand back to the app. */
export function Onboarding({ store, onDone }: { store: Store; onDone: (store: Store) => void }) {
  // Always the first screen: a resumed setup replays the flow, it does not
  // drop the user into whatever they skipped last time.
  const [step, setStep] = useState<Step>('ides');
  const gh = useGithubConnect();
  const ph = usePithubConnect();
  const [detected, setDetected] = useState<Record<string, boolean> | null>(null);
  const [chosen, setChosen] = useState<Record<string, boolean>>({});
  const finished = useRef(false);
  /**
   * Sources already captured from. A resumed setup starts from these and falls
   * back to them on skip, so replaying the flow never disconnects a tool. One
   * the app learned since the last setup has no switch stored yet, and counts
   * as on - which is how capture itself reads a missing switch.
   */
  const savedRef = useRef<Record<string, boolean>>(null);
  if (savedRef.current === null) {
    const stored = store.settings?.sources ?? {};
    savedRef.current = Object.values(stored).some(v => v === true)
      ? Object.fromEntries(CAPTURE_SOURCES.filter(k => stored[k] !== false).map(k => [k, true]))
      : {};
  }
  const saved = savedRef.current;

  useEffect(() => {
    invoke<Record<string, boolean>>('detect_ides')
      .then(d => {
        setDetected(d);
        // everything installed starts selected - one click through is the norm
        setChosen(
          Object.keys(saved).length > 0
            ? saved
            : Object.fromEntries(
                Object.entries(d)
                  .filter(([, v]) => v)
                  .map(([k]) => [k, true])
              )
        );
      })
      .catch(() => setDetected({}));
  }, [saved]);

  const steps = ONBOARDING_STEPS;
  // The tool check gates the first Continue.
  const booting = detected === null;

  const finish = async () => {
    if (finished.current) return;
    finished.current = true;
    setStep('done');
    try {
      const sources = Object.fromEntries(tools().map(t => [t.key, chosen[t.key] === true]));
      // What the user left unset here - the home page nags about exactly these.
      const left: Record<string, boolean> = {
        ides: !Object.values(chosen).some(Boolean),
        pithub: !ph.connected,
        github: gh.status?.connected !== true,
      };
      const skipped = SETUP_SECTIONS.map(s => s.key).filter(k => left[k]);
      const store = await invoke<Store>('complete_onboarding', { sources, skipped });
      setTimeout(() => onDone(store), 1600); // let the checkmark land
    } catch (e) {
      toast.error(String(e));
      finished.current = false;
      setStep('github');
    }
  };

  // Skip the Pithub and GitHub steps once connected; pause so the confirmation can register.
  useEffect(() => {
    if (step !== 'pithub' || !ph.connected) return;
    const t = setTimeout(() => setStep('github'), 1200);
    return () => clearTimeout(t);
  }, [step, ph.connected]);
  const connected = gh.status?.connected === true;
  const afterGithub = () => void finish();
  useEffect(() => {
    if (step !== 'github' || !connected) return;
    const t = setTimeout(afterGithub, 1200);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step, connected]);

  const anyInstalled = detected !== null && Object.values(detected).some(Boolean);
  // Show installed tools; if none were detected, show all dimmed.
  const shown = tools().filter(t => !detected || !anyInstalled || detected[t.key]);

  return (
    <div className="relative h-full w-full overflow-x-hidden overflow-y-auto bg-background">
      <div
        aria-hidden
        className="pointer-events-none fixed inset-0 bg-[radial-gradient(ellipse_at_50%_0%,oklch(0.7_0.02_250_/_0.18),transparent_55%),radial-gradient(ellipse_at_80%_100%,oklch(0.65_0.03_80_/_0.12),transparent_45%)] dark:bg-[radial-gradient(ellipse_at_50%_0%,oklch(0.45_0.04_250_/_0.35),transparent_55%),radial-gradient(ellipse_at_20%_100%,oklch(0.35_0.03_80_/_0.25),transparent_45%)]"
      />
      <div
        aria-hidden
        className="pointer-events-none fixed inset-0 opacity-[0.35] dark:opacity-[0.2] [background-image:linear-gradient(to_right,oklch(0.5_0_0_/_0.06)_1px,transparent_1px),linear-gradient(to_bottom,oklch(0.5_0_0_/_0.06)_1px,transparent_1px)] [background-size:48px_48px] [mask-image:radial-gradient(ellipse_at_center,black_20%,transparent_70%)]"
      />

      <div className="relative mx-auto flex min-h-full w-full max-w-md flex-col px-4 py-8 sm:px-6 sm:py-10">
        <OnboardingProgress steps={steps} step={step} />
        <div className="flex min-h-0 flex-1 flex-col justify-center pt-8">
          <div className="w-full animate-in fade-in-0 zoom-in-95 duration-500">
            {step === 'ides' && (
              <div className="flex flex-col gap-4 sm:gap-6">
                <div className="space-y-1.5 text-center">
                  <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                    Where do you prompt?
                  </h1>
                  <p className="text-sm text-muted-foreground text-balance">
                    {anyInstalled
                      ? 'Pick the tools to capture from.'
                      : 'No AI tool found yet. Pick the ones you use.'}
                  </p>
                </div>
                <div className="grid grid-cols-2 gap-2.5 sm:flex sm:flex-wrap sm:justify-center sm:gap-3">
                  {shown.map(ide => {
                    const on = chosen[ide.key] === true;
                    return (
                      <button
                        key={ide.key}
                        type="button"
                        onClick={() => setChosen(c => ({ ...c, [ide.key]: !on }))}
                        className={`flex w-full flex-col items-center gap-2 rounded-xl border p-3 transition-all sm:w-28 sm:p-4 ${
                          on
                            ? 'border-primary bg-primary/5 shadow-sm'
                            : 'border-border/60 hover:border-border'
                        } ${anyInstalled ? '' : 'opacity-50'}`}
                      >
                        <img
                          src={ide.logo}
                          alt=""
                          className={
                            ide.invertDark ? 'size-7 sm:size-8 dark:invert' : 'size-7 sm:size-8'
                          }
                        />
                        <span className="text-xs font-medium">{ide.label}</span>
                      </button>
                    );
                  })}
                </div>
                <div className="flex flex-col items-center gap-3">
                  <p className="max-w-md text-center text-xs leading-relaxed text-muted-foreground">
                    Prompts stay here unless you push with Pit or use Enhance.
                  </p>
                  <Button
                    className="w-full max-w-xs sm:w-auto sm:min-w-40"
                    disabled={booting}
                    onClick={() => {
                      // Recording the grant here makes it visible and revocable in Settings.
                      if (Object.values(chosen).some(Boolean)) {
                        void grantPermission(permissionKey('ide')).catch(() => {});
                      }
                      setStep('pithub');
                    }}
                  >
                    Continue
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={booting}
                    onClick={() => {
                      // Skip means "leave it as it is", not "turn off what I connected".
                      setChosen(saved);
                      setStep('pithub');
                    }}
                  >
                    Skip for now
                  </Button>
                  <p className="text-center text-xs text-muted-foreground text-balance">
                    You can change this anytime in Settings → Capture.
                  </p>
                </div>
              </div>
            )}

            {step === 'pithub' && (
              <div className="flex flex-col items-center gap-4 text-center sm:gap-6">
                {ph.connected ? (
                  <>
                    <div className="grid size-12 place-items-center rounded-full bg-green-500/10 animate-in zoom-in-50 duration-300 sm:size-14">
                      <PithubMark className="size-7 sm:size-8" />
                    </div>
                    <div className="space-y-1.5">
                      <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                        {WEB_NAME} connected
                      </h1>
                      <p className="text-sm text-muted-foreground text-balance">
                        Signed in as {ph.status?.email ?? 'your account'}.
                      </p>
                    </div>
                  </>
                ) : ph.connecting ? (
                  <>
                    <div className="space-y-1.5">
                      <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                        Sign in in your browser
                      </h1>
                      <p className="text-sm text-muted-foreground text-balance">
                        Waiting for you to sign in to {WEB_NAME}.
                      </p>
                    </div>
                    <Button variant="ghost" size="sm" onClick={ph.cancel}>
                      Cancel
                    </Button>
                  </>
                ) : (
                  <>
                    <div className="grid size-12 place-items-center rounded-full bg-muted sm:size-14">
                      <PithubMark className="size-7 sm:size-8" />
                    </div>
                    <div className="space-y-1.5">
                      <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                        Connect {WEB_NAME}
                      </h1>
                      <p className="text-sm text-muted-foreground text-balance">
                        So Pit can push and fetch your prompts, and for Enhance.
                      </p>
                    </div>
                    <div className="flex w-full flex-col items-center gap-3">
                      {ph.connecting ? (
                        <Button
                          variant="outline"
                          className="w-full max-w-xs sm:w-auto sm:min-w-40"
                          onClick={ph.cancel}
                        >
                          Cancel
                        </Button>
                      ) : (
                        <Button
                          className="w-full max-w-xs sm:w-auto sm:min-w-40"
                          onClick={() => void ph.connect()}
                        >
                          Connect
                        </Button>
                      )}
                      {ph.connecting && (
                        <p className="text-sm text-muted-foreground">
                          Waiting for you to sign in in the browser…
                        </p>
                      )}
                      <Button variant="ghost" size="sm" onClick={() => setStep('github')}>
                        Skip for now
                      </Button>
                      <p className="text-center text-xs text-muted-foreground text-balance">
                        You can connect anytime in Settings → Connections.
                      </p>
                    </div>
                  </>
                )}
              </div>
            )}

            {step === 'github' && (
              <div className="flex flex-col items-center gap-4 text-center sm:gap-6">
                {connected ? (
                  <>
                    <div className="grid size-12 place-items-center rounded-full bg-green-500/10 text-green-600 animate-in zoom-in-50 duration-300 sm:size-14 dark:text-green-400">
                      <GithubMark className="size-6 sm:size-7" />
                    </div>
                    <div className="space-y-1.5">
                      <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                        GitHub connected
                      </h1>
                      <p className="text-sm text-muted-foreground text-balance">
                        Signed in as {gh.status?.login ? `@${gh.status.login}` : 'your account'}.
                        Push and fetch will just work.
                      </p>
                    </div>
                  </>
                ) : gh.device ? (
                  <>
                    <div className="space-y-1.5">
                      <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                        Enter this code in your browser
                      </h1>
                      <p className="text-sm text-muted-foreground text-balance">
                        Waiting for you to approve OpenPrompt - this screen moves on by itself once
                        you do.
                      </p>
                    </div>
                    <code className="max-w-full rounded-lg border bg-muted px-3 py-2 font-mono text-base tracking-wider break-all sm:px-4 sm:py-2.5 sm:text-xl sm:tracking-[0.3em] sm:break-normal">
                      {gh.device.userCode}
                    </code>
                    <div className="flex flex-wrap items-center justify-center gap-2">
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() =>
                          navigator.clipboard
                            .writeText(gh.device!.userCode)
                            .then(() => toast('Code copied'))
                            .catch(() => {})
                        }
                      >
                        Copy code
                      </Button>
                      <Button variant="ghost" size="sm" onClick={gh.cancelOauth}>
                        Cancel
                      </Button>
                    </div>
                  </>
                ) : (
                  <>
                    <div className="grid size-12 place-items-center rounded-full bg-muted sm:size-14">
                      <GithubMark className="size-6 sm:size-7" />
                    </div>
                    <div className="space-y-1.5">
                      <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                        Connect GitHub
                      </h1>
                      <p className="text-sm text-muted-foreground text-balance">
                        For your code. Separate from Pit.
                      </p>
                    </div>
                    <div className="flex w-full flex-col items-center gap-3">
                      <Button
                        className="w-full max-w-xs sm:w-auto sm:min-w-40"
                        disabled={gh.busy}
                        onClick={() => void gh.startOauth()}
                      >
                        {gh.busy ? 'Opening browser…' : 'Connect with GitHub'}
                      </Button>
                      <Button variant="ghost" size="sm" onClick={afterGithub}>
                        Skip for now
                      </Button>
                      <p className="text-center text-xs text-muted-foreground text-balance">
                        You can connect anytime in Settings → Connections.
                      </p>
                    </div>
                  </>
                )}
              </div>
            )}

            {step === 'done' && (
              <div className="flex flex-col items-center gap-4 py-4 text-center sm:py-6">
                <style>{`@keyframes op-draw { to { stroke-dashoffset: 0; } }`}</style>
                <div className="grid size-14 place-items-center rounded-full bg-green-500/10 text-green-600 animate-in zoom-in-50 duration-300 sm:size-16 dark:text-green-400">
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
                  <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                    You&apos;re all set
                  </h1>
                  <p className="text-sm text-muted-foreground text-balance">
                    OpenPrompt is capturing in the background.
                  </p>
                </div>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
