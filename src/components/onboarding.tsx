import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';

import { AgentSetup } from '@/components/agent-setup';
import { Button } from '@/components/ui/button';
import { useGithubConnect } from '@/lib/use-github';
import { AGENT_LIMITATIONS, LEGAL_UPDATED, permissionKey } from '@/lib/legal';
import {
  onboardingSteps,
  SETUP_SECTIONS,
  stepsCompleted,
  type SetupStep,
} from '@/lib/setup-sections';
import {
  anyAgentReady,
  grantPermission,
  legalAccepted,
  openUrl,
  PRIVACY_URL,
  TERMS_URL,
} from '@/store';
import { type AgentStatus, type Store } from '../store';

const IDES: { key: string; label: string; logo: string; invertDark?: boolean }[] = [
  { key: 'claude', label: 'Claude', logo: '/sources/claude.svg' },
  { key: 'cursor', label: 'Cursor', logo: '/sources/cursor.svg', invertDark: true },
  { key: 'antigravity', label: 'Antigravity', logo: '/sources/antigravity.svg' },
  { key: 'codex', label: 'Codex', logo: '/sources/codex.svg', invertDark: true },
  { key: 'vscode', label: 'VS Code', logo: '/sources/vscode.svg' },
];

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

/**
 * Where the agent step stands, from the status the list reports:
 * `ready` - someone connected can answer a prompt; `signin` - connected, but
 * every one of them still needs its sign-in; `none` - nothing connected.
 */
type AgentProgress = 'none' | 'signin' | 'ready';

const agentProgress = (status: AgentStatus): AgentProgress =>
  anyAgentReady(status) ? 'ready' : status.agents.some(a => a.connected) ? 'signin' : 'none';

function AgentStep({
  progress,
  onProgress,
  onContinue,
}: {
  progress: AgentProgress;
  onProgress: (progress: AgentProgress) => void;
  onContinue: () => void;
}) {
  return (
    <div className="flex flex-col gap-4 sm:gap-6">
      <div className="space-y-1.5 text-center">
        <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
          Connect your coding agents to OpenPrompt
        </h1>
        <p className="text-sm text-muted-foreground text-balance">
          Optional. Connect the coding CLIs you already use to run them in the OpenPrompt chat, or
          install one here.
        </p>
      </div>
      <div className="min-w-0 text-left">
        {/* Same AgentSetup as Settings, so a connect here is the one used later. */}
        <AgentSetup
          compact
          // Every status, the first one included: someone who arrives with
          // agents already connected is not asked to skip what they have done.
          onStatus={s => onProgress(agentProgress(s))}
        />
      </div>
      <div className="flex flex-col items-center gap-3">
        {/* Skip is only offered while there is something to skip. */}
        <Button
          variant={progress === 'none' ? 'outline' : 'default'}
          className="w-full max-w-xs sm:w-auto sm:min-w-40"
          onClick={onContinue}
        >
          {progress === 'none' ? 'Skip for now' : 'Continue'}
        </Button>
        <p className="text-center text-xs text-muted-foreground text-balance">
          {progress === 'ready'
            ? 'Change this anytime in Settings → Agents.'
            : progress === 'signin'
              ? 'Connected. Press Sign in above to finish, or do it later in Settings → Agents.'
              : 'Skip if you prefer - connect one anytime in Settings → Agents.'}
        </p>
      </div>
    </div>
  );
}

/** Post-signup setup: IDEs, agents, GitHub, then hand back to the app. */
export function Onboarding({ store, onDone }: { store: Store; onDone: (store: Store) => void }) {
  // Always the first screen: a resumed setup replays the flow, it does not
  // drop the user into whatever they skipped last time.
  const [step, setStep] = useState<Step>('ides');
  /** Ticked on the acceptance step. Nothing completes without it. */
  const [acceptedLegal, setAcceptedLegal] = useState(false);
  /** Null until the check lands; the agreement is shown until proven accepted. */
  const [legalDone, setLegalDone] = useState<boolean | null>(null);
  const gh = useGithubConnect();
  const [detected, setDetected] = useState<Record<string, boolean> | null>(null);
  const [chosen, setChosen] = useState<Record<string, boolean>>({});
  const [agents, setAgents] = useState<AgentProgress>('none');
  const finished = useRef(false);
  /**
   * Sources already captured from. A resumed setup starts from these and falls
   * back to them on skip, so replaying the flow never disconnects an IDE.
   */
  const savedRef = useRef(
    Object.fromEntries(
      Object.entries(store.settings?.sources ?? {}).filter(([, v]) => v === true)
    ) as Record<string, boolean>
  );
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

  useEffect(() => {
    legalAccepted(LEGAL_UPDATED)
      .then(r => setLegalDone(r.accepted))
      .catch(() => setLegalDone(false)); // unreadable: ask again rather than assume
  }, []);

  const steps = onboardingSteps(legalDone === true);
  const needsLegal = steps.includes('legal');
  // Both checks gate the first Continue, so the bar never changes length mid-flow.
  const booting = detected === null || legalDone === null;

  const finish = async () => {
    if (finished.current) return;
    // The agreement is the one screen with no way past it. The backend refuses
    // too, but stopping here keeps the user on the step instead of on an error.
    if (needsLegal && !acceptedLegal) {
      setStep('legal');
      return;
    }
    finished.current = true;
    setStep('done');
    try {
      const sources = Object.fromEntries(IDES.map(i => [i.key, chosen[i.key] === true]));
      // What the user left unset here - the home page nags about exactly these.
      const left: Record<string, boolean> = {
        ides: !Object.values(chosen).some(Boolean),
        // Connected counts, signed in or not: the home page's reminder is for
        // a step that was skipped, and the row itself asks for the sign-in.
        agent: agents === 'none',
        github: gh.status?.connected !== true,
      };
      const skipped = SETUP_SECTIONS.map(s => s.key).filter(k => left[k]);
      // Backend requires a version; decline or quit leaves onboarded false.
      const store = await invoke<Store>('complete_onboarding', {
        sources,
        legalVersion: LEGAL_UPDATED,
        skipped,
      });
      setTimeout(() => onDone(store), 1600); // let the checkmark land
    } catch (e) {
      toast.error(String(e));
      finished.current = false;
      setStep(needsLegal ? 'legal' : 'github');
    }
  };

  // Skip the GitHub step once connected; pause so the confirmation can register.
  const connected = gh.status?.connected === true;
  const afterGithub = () => {
    if (needsLegal) setStep('legal');
    else void finish();
  };
  useEffect(() => {
    if (step !== 'github' || !connected) return;
    const t = setTimeout(afterGithub, 1200);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step, connected, needsLegal]);

  const anyInstalled = detected !== null && Object.values(detected).some(Boolean);
  // Show installed IDEs; if none were detected, show all dimmed.
  const shown = IDES.filter(i => !detected || !anyInstalled || detected[i.key]);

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

      {/* Wider on the agent step: install commands are long, and wrapping them
          into three lines of monospace is what made this screen look broken. */}
      <div
        className={`relative mx-auto flex min-h-full w-full flex-col px-4 py-8 sm:px-6 sm:py-10 ${
          step === 'agent' ? 'max-w-2xl' : 'max-w-md'
        }`}
      >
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
                      ? 'We found these IDEs on your machine. Pick the ones OpenPrompt should capture from.'
                      : 'No supported IDE detected yet - pick the ones you plan to use.'}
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
                    OpenPrompt reads the local session files these tools write, to capture your
                    prompts. They stay on this machine. Capture is best effort - a prompt can be
                    missed or attributed to the wrong project. You can turn it off in Settings.
                  </p>
                  <Button
                    className="w-full max-w-xs sm:w-auto sm:min-w-40"
                    disabled={booting}
                    onClick={() => {
                      // Recording the grant here makes it visible and revocable in Settings.
                      if (Object.values(chosen).some(Boolean)) {
                        void grantPermission(permissionKey('ide')).catch(() => {});
                      }
                      setStep('agent');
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
                      setStep('agent');
                    }}
                  >
                    Skip for now
                  </Button>
                  <p className="text-center text-xs text-muted-foreground text-balance">
                    You can change this anytime in Settings → Capture sources.
                  </p>
                </div>
              </div>
            )}

            {step === 'agent' && (
              <AgentStep
                progress={agents}
                onProgress={setAgents}
                onContinue={() => setStep('github')}
              />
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
                        Connect your account so OpenPrompt can fetch and push for you.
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
                        You can connect anytime in Settings → GitHub.
                      </p>
                    </div>
                  </>
                )}
              </div>
            )}

            {step === 'legal' && (
              <div className="flex flex-col gap-4 sm:gap-5">
                <div className="space-y-1.5 text-center">
                  <h1 className="text-lg font-semibold tracking-tight sm:text-xl">
                    Before you start
                  </h1>
                  <p className="text-sm text-muted-foreground text-balance">
                    OpenPrompt keeps your work on this machine and never sells your data. There are
                    limits worth knowing before you rely on it.
                  </p>
                </div>

                <ul className="max-h-56 space-y-2 overflow-y-auto rounded-xl border bg-muted/30 p-3 text-left">
                  {AGENT_LIMITATIONS.map(item => (
                    <li key={item} className="text-xs leading-relaxed text-muted-foreground">
                      {item}
                    </li>
                  ))}
                </ul>

                <label className="flex cursor-pointer items-start gap-2.5 rounded-xl border p-3 text-left">
                  <input
                    type="checkbox"
                    className="mt-0.5 size-4 shrink-0"
                    checked={acceptedLegal}
                    onChange={e => setAcceptedLegal(e.target.checked)}
                  />
                  <span className="text-sm leading-relaxed">
                    I have read and accept the{' '}
                    <button
                      type="button"
                      className="underline underline-offset-4"
                      onClick={e => {
                        e.preventDefault();
                        void openUrl(PRIVACY_URL).catch(() => {});
                      }}
                    >
                      Privacy Policy
                    </button>{' '}
                    and{' '}
                    <button
                      type="button"
                      className="underline underline-offset-4"
                      onClick={e => {
                        e.preventDefault();
                        void openUrl(TERMS_URL).catch(() => {});
                      }}
                    >
                      Terms of Service
                    </button>
                    .
                  </span>
                </label>

                <div className="flex flex-col items-center gap-3">
                  <Button
                    className="w-full max-w-xs sm:w-auto sm:min-w-40"
                    disabled={!acceptedLegal}
                    onClick={() => void finish()}
                  >
                    Accept and continue
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => {
                      // Decline discards setup and restarts onboarding.
                      setAcceptedLegal(false);
                      setChosen(saved);
                      setStep('ides');
                      toast('OpenPrompt needs your acceptance before it can run.');
                    }}
                  >
                    Decline
                  </Button>
                  <p className="text-center text-xs text-muted-foreground text-balance">
                    Both documents are in Settings › Privacy &amp; Terms whenever you want them.
                  </p>
                </div>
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
