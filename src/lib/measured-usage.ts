import type { MeasuredUsage } from '@/store';

export function fmtTokens(n: number) {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1000) return `${(n / 1000).toFixed(1)}k`;
  return String(n);
}

/** Whether there is anything to show - a zero reading reads as none. */
export const hasMeasured = (m: MeasuredUsage | null | undefined): m is MeasuredUsage =>
  m != null && (m.tokens5h > 0 || m.requests5h > 0 || m.tokens7d > 0 || m.requests7d > 0);

/** The 5-hour and weekly lines the Agent Usage card and the notch both show. */
export const measuredLines = (m: MeasuredUsage) => [
  `5-hour · ${fmtTokens(m.tokens5h)} tokens · ${m.requests5h} requests`,
  `Weekly · ${fmtTokens(m.tokens7d)} tokens · ${m.requests7d} requests`,
];

/** Where the numbers came from: Claude's session logs, or our own relay turns. */
export const measuredSource = (m: MeasuredUsage) =>
  m.source === 'chats' ? 'From chats run through OpenPrompt' : 'From session logs';
