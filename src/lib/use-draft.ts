import * as React from 'react';

/**
 * Text that survives leaving the pane. Switching tabs unmounts the editor, and
 * losing what you typed is not an acceptable way to lose it.
 *
 * Each key is its own draft: switching project or folder loads that one's text
 * rather than carrying the last one over.
 */
// ponytail: localStorage, so drafts are per machine and never sync. That is
// what a half-typed message deserves.
export function useDraft(key: string): [string, (value: string) => void] {
  const storageKey = `openprompt:draft:${key}`;
  const [value, setValue] = React.useState(() => read(storageKey));

  React.useEffect(() => {
    setValue(read(storageKey));
    const onWrite = (e: Event) => {
      const { detail } = e as CustomEvent<{ key: string; value: string }>;
      if (detail.key === key) setValue(detail.value);
    };
    window.addEventListener(DRAFT_EVENT, onWrite);
    return () => window.removeEventListener(DRAFT_EVENT, onWrite);
  }, [key, storageKey]);

  const set = React.useCallback(
    (next: string) => {
      setValue(next);
      store(storageKey, next);
    },
    [storageKey]
  );

  return [value, set];
}

const DRAFT_EVENT = 'openprompt:draft';

/**
 * Set a draft from outside its editor: a rewrite that finishes after its pane
 * was left lands in storage, and in the editor if one is open again.
 */
export function writeDraft(key: string, value: string) {
  store(`openprompt:draft:${key}`, value);
  window.dispatchEvent(new CustomEvent(DRAFT_EVENT, { detail: { key, value } }));
}

function store(storageKey: string, value: string) {
  try {
    if (value) localStorage.setItem(storageKey, value);
    else localStorage.removeItem(storageKey);
  } catch {
    // Storage can be off or full; a draft is not worth failing the keystroke.
  }
}

/**
 * Drop every draft of a deleted project. Keys are `<kind>:<projectId>` or
 * `<kind>:<projectId>:<folder>`.
 */
export function forgetDrafts(projectId: string) {
  try {
    const prefix = 'openprompt:draft:';
    const gone: string[] = [];
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (!key?.startsWith(prefix)) continue;
      // the folder may hold a `:` of its own (`C:\...`); the id never does
      const id = key.slice(prefix.length).split(':')[1];
      if (id === projectId) gone.push(key);
    }
    for (const key of gone) localStorage.removeItem(key);
  } catch {
    // Storage can be off; then there were no drafts to keep either.
  }
}

function read(storageKey: string) {
  try {
    return localStorage.getItem(storageKey) ?? '';
  } catch {
    return '';
  }
}
