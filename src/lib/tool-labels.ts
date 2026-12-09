import { useEffect, useSyncExternalStore } from 'react';

import { toolLabels } from '@/store';

/**
 * Tool names that depend on what is installed, by source id. Cursor is called
 * Grok Build now: prompts keep the `cursor` source id, and show under the name
 * of whichever of the two this machine has, as the backend finds it
 * (`tool_labels`). The last answer is kept, so the next start shows it at once.
 */
const KEY = 'openprompt.toolLabels';

let labels: Record<string, string> = read();
const listeners = new Set<() => void>();

function read(): Record<string, string> {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(KEY) ?? '{}');
    return stored && typeof stored === 'object' ? (stored as Record<string, string>) : {};
  } catch {
    return {};
  }
}

/** The installed name of a source id, when it has one. */
export function installedLabel(id: string): string | undefined {
  return labels[id];
}

/** Take the backend's names, from `tool_labels` or a Rescan. */
export function setToolLabels(next: Record<string, string> | null | undefined) {
  if (!next || typeof next !== 'object') return;
  const merged = { ...labels, ...next };
  if (JSON.stringify(merged) === JSON.stringify(labels)) return;
  labels = merged;
  try {
    localStorage.setItem(KEY, JSON.stringify(labels));
  } catch {
    // Not kept: the next start asks again.
  }
  listeners.forEach(listener => listener());
}

/** Ask the backend which names apply. A failure keeps the names already known. */
export const refreshToolLabels = () =>
  toolLabels()
    .then(setToolLabels)
    .catch(() => undefined);

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/**
 * Keep the names current for the window it is used in: asks at start and each
 * time the window gets focus (Grok Build installed meanwhile), and renders
 * again when a name changes.
 */
export function useToolLabels() {
  useEffect(() => {
    void refreshToolLabels();
    const onFocus = () => void refreshToolLabels();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, []);
  return useSyncExternalStore(subscribe, () => labels);
}
