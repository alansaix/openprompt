/** A Claude reading older than this is last-known, not the ring. */
export const QUOTA_STALE_MS = 15 * 60 * 1000;

/**
 * Claude's ring is the live session, or the spend limit when a seat has no
 * session. A stale fetch or a window whose reset has already passed stays on
 * the card as last-known and does not draw the ring.
 */
export function claudeQuotaCurrent(
  status: string,
  fetchedAt: number,
  resetsAt: number | null | undefined,
  now: number
): boolean {
  if (status !== 'ok' || fetchedAt <= 0) return false;
  if (now - fetchedAt > QUOTA_STALE_MS) return false;
  if (resetsAt != null && resetsAt <= now) return false;
  return true;
}
