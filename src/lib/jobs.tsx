// Push, pull and the other long git and pit commands run here, outside any
// pane. Leaving the tab unmounts the pane, not the command: it finishes, its
// toast still shows, and a pane opened again sees it still running.
import * as React from 'react';
import { toast } from 'sonner';

/** What runs for each key ('pit:<project>', 'git:<folder>'), one at a time. */
const running = new Map<string, string>();
const listeners = new Set<() => void>();

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

const set = (key: string, what: string) => {
  if (what) running.set(key, what);
  else running.delete(key);
  listeners.forEach(l => l());
};

/** Run `work` under `key` unless something already runs there. Its error is a toast. */
export async function runJob(key: string, what: string, work: () => Promise<unknown>) {
  if (running.has(key)) return;
  set(key, what);
  try {
    await work();
  } catch (e) {
    toast.error(String(e));
  } finally {
    set(key, '');
  }
}

/** What runs under `key` now, or ''. */
export const useJob = (key: string) =>
  React.useSyncExternalStore(subscribe, () => running.get(key) ?? '');

/** Under a busy button: a bar that runs along its bottom edge. */
export function BusyBar({ on }: { on: boolean }) {
  if (!on) return null;
  return (
    <span
      aria-hidden
      className="pointer-events-none absolute inset-x-0 bottom-0 h-0.5 overflow-hidden"
    >
      <span className="busy-bar block h-full w-2/5 rounded-full bg-primary" />
    </span>
  );
}
