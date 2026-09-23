import type { Prompt } from '@/store';

export type CaptureSession<T> = { id: string; at: number; label: string; items: T[] };

/**
 * The capture thread: one standing log, never split by time. Every prompt
 * captured from an IDE joins it, and so does every Agent Mode Build prompt,
 * marked with its own source - one place to see what was asked and what it
 * changed. It keeps going until the user deletes it; the next
 * capture after that starts a fresh one.
 *
 * Returned as a list because the sidebar renders it as a top-level item next
 * to Notes. It holds one session, or none before the first capture.
 */
export const CAPTURES_PANE_NAME = 'Captures';

export function groupCaptures<T extends Prompt>(prompts: T[]): CaptureSession<T>[] {
  const items = [...prompts].sort((a, b) => a.at - b.at);
  const first = items[0];
  const last = items[items.length - 1];
  if (!first || !last) return [];
  // id from the first capture so it survives new ones; time from the last, the
  // way a chat list shows when it was last active.
  return [{ id: String(first.at), at: last.at, label: CAPTURES_PANE_NAME, items }];
}
