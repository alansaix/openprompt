/**
 * An agent CLI's error in a few plain words. CLIs answer with stack traces,
 * file paths and flag names; a person needs what happened, not how. Keep the
 * raw text for a tooltip or the console.
 */
export function friendlyAgentError(raw: string): string {
  const e = raw.toLowerCase();
  if (
    /not (logged|signed) in|authentication required|unauthori[sz]ed|login required|(log|sign) in (first|again)|invalid api key|\b401\b|auth(entication)? (failed|error)|may not be signed in/.test(
      e
    )
  )
    return 'Not signed in.';
  if (/usage limit|rate limit|quota|too many requests|\b429\b|credit balance/.test(e))
    return 'Usage limit reached.';
  if (/unknown (flag|option)|unexpected argument|unrecognized|needs an update/.test(e))
    return 'Needs an update.';
  if (/timed out|timeout|took too long/.test(e)) return 'Took too long to answer.';
  if (e.includes('<!doctype') || e.includes('<html') || e.includes('non-json body'))
    return 'The model service turned the request away.';
  if (
    /couldn't reach|enotfound|econnrefused|econnreset|getaddrinfo|fetch failed|network|connection/.test(
      e
    )
  )
    return "Couldn't reach the model.";
  if (/http 5\d\d/.test(e)) return 'The model service had a hiccup.';
  if (/exited|couldn't start|didn't start|enoent|spawn/.test(e)) return "Couldn't start.";
  // Anything else: its first sentence, with paths cut out.
  const one = (
    raw
      .trim()
      .split('\n\n')[0]
      .split(/(?<=[.!?])\s/)[0] ?? raw
  ).replace(/(?<![\w.:])(?:[A-Za-z]:)?[\\/][^\s'"`,)]+/g, '…');
  return one.length > 90 ? `${one.slice(0, 87)}…` : one;
}

/** What signs this agent's CLI in, typed in a terminal. */
export function signInCommand(agentId: string, cli: string): string {
  return { codex: 'codex login', cursor: 'cursor-agent login' }[agentId] ?? cli;
}
