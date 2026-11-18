import { useEffect, useState } from 'react';

import { incompleteSections, SETUP_SECTIONS } from '@/lib/setup-sections';
import { githubStatus, pithubStatus, type Store } from '@/store';

/**
 * Compact ring in the top-right showing how many skipped setup steps are left.
 * Renders nothing once everything is done. Click to reopen onboarding.
 */
export function SetupProgressRing({ store, onResume }: { store: Store; onResume: () => void }) {
  const [github, setGithub] = useState(false);
  const [pithub, setPithub] = useState(false);
  useEffect(() => {
    githubStatus()
      .then(s => setGithub(s.connected === true))
      .catch(() => {});
    pithubStatus()
      .then(s => setPithub(s.connected === true))
      .catch(() => {});
  }, []);

  const left = incompleteSections(store, { github, pithub });
  if (left.length === 0) return null;

  const total = SETUP_SECTIONS.length;
  const radius = 10;
  const circumference = 2 * Math.PI * radius;
  const doneFraction = (total - left.length) / total;

  return (
    <button
      type="button"
      onClick={onResume}
      title={`Finish setup — ${left.map(s => s.label).join(', ')}`}
      aria-label={`${left.length} setup step${left.length === 1 ? '' : 's'} left. Resume setup.`}
      className="relative grid size-7 shrink-0 place-items-center rounded-full outline-none transition-opacity hover:opacity-80 focus-visible:ring-2 focus-visible:ring-ring/50"
    >
      <svg viewBox="0 0 24 24" className="size-7 -rotate-90" aria-hidden>
        <circle
          cx="12"
          cy="12"
          r={radius}
          fill="none"
          strokeWidth="2.5"
          className="stroke-primary/20"
        />
        <circle
          cx="12"
          cy="12"
          r={radius}
          fill="none"
          strokeWidth="2.5"
          strokeLinecap="round"
          strokeDasharray={circumference}
          strokeDashoffset={circumference * (1 - doneFraction)}
          className="stroke-primary transition-[stroke-dashoffset] duration-500"
        />
      </svg>
      <span className="absolute text-[10px] leading-none font-semibold tabular-nums">
        {left.length}
      </span>
    </button>
  );
}
