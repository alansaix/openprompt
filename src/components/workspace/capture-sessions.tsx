import type { Prompt } from '@/store';

/** A gap this long between captures means you moved on to something else. */
const SESSION_GAP_MS = 30 * 60 * 1000;

export type CaptureSession<T> = { id: string; at: number; label: string; items: T[] };

/**
 * Group captured prompts into sessions by idle gap. A capture with no open
 * session starts one; later captures join it until the gap closes it.
 */
export function groupCaptures<T extends Prompt>(
  prompts: T[],
  breaks: number[] = []
): CaptureSession<T>[] {
  const asc = [...prompts].sort((a, b) => a.at - b.at);
  const out: CaptureSession<T>[] = [];
  for (const p of asc) {
    const open = out[out.length - 1];
    const last = open?.items[open.items.length - 1];
    const split = last != null && breaks.some(b => b > last.at && b <= p.at);
    if (!open || !last || split || p.at - last.at > SESSION_GAP_MS) {
      out.push({ id: String(p.at), at: p.at, label: p.text.trim(), items: [p] });
    } else {
      open.items.push(p);
    }
  }
  return out.reverse(); // newest session first, the way the chat list reads
}

const BREAKS_KEY = (projectId: string) => `openprompt.captureBreaks.${projectId}`;

/** Explicit "start a new one" marks. Local to this machine, like the captures. */
export function readCaptureBreaks(projectId: string): number[] {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(BREAKS_KEY(projectId)) ?? '[]');
    return Array.isArray(raw) ? raw.filter((n): n is number => typeof n === 'number') : [];
  } catch {
    return [];
  }
}

export function writeCaptureBreaks(projectId: string, breaks: number[]) {
  try {
    localStorage.setItem(BREAKS_KEY(projectId), JSON.stringify(breaks.slice(-200)));
  } catch {
    /* private mode, quota - the gap heuristic still groups captures */
  }
}
