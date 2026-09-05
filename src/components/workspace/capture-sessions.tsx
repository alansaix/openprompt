import type { Prompt } from '@/store';

export type CaptureSession<T> = { id: string; at: number; label: string; items: T[] };

/**
 * The IDE capture chat: one standing thread, never split by time. Every prompt
 * captured from an IDE joins it and it keeps going until the user deletes it -
 * the next capture after that starts a fresh one.
 *
 * Agent Mode prompts are stored in the same table but are not captures: they
 * have a chat of their own, and letting one in would retitle this thread.
 *
 * Returned as a list because the sidebar renders chat rows; it holds one
 * session, or none before the first capture.
 */
export function groupCaptures<T extends Prompt>(prompts: T[]): CaptureSession<T>[] {
  const items = prompts
    .filter(p => p.source.trim().toLowerCase() !== 'agent')
    .sort((a, b) => a.at - b.at);
  const first = items[0];
  const last = items[items.length - 1];
  if (!first || !last) return [];
  // id from the first capture so it survives new ones; time from the last, the
  // way a chat list shows when it was last active.
  return [{ id: String(first.at), at: last.at, label: first.text.trim(), items }];
}
