/**
 * @mentions in the Agent Mode composer. Existing names may contain spaces;
 * a new name is one token, so typing the task after it is not a new agent.
 */

/** Case-insensitive, collapsed whitespace — "Frontend  Developer" = "frontend developer". */
export function foldName(s: string): string {
  return s.toLowerCase().replace(/\s+/g, ' ').trim();
}

/** The one roster name `query` is typing toward, if it is unambiguous. */
export function uniqueByPrefix(query: string, names: string[]): string | undefined {
  const q = foldName(query);
  if (!q) return undefined;
  const hits = names.filter(n => {
    const nf = foldName(n);
    return nf === q || nf.startsWith(`${q} `);
  });
  return hits.length === 1 ? hits[0] : undefined;
}

/** How many characters of `rest` are the known `name` (flexible spaces). */
function consumeKnown(rest: string, name: string): number | null {
  let i = 0;
  let j = 0;
  const n = name.trim();
  while (j < n.length) {
    if (i >= rest.length) return null;
    const nc = n[j]!;
    const rc = rest[i]!;
    if (/\s/.test(nc)) {
      if (!/\s/.test(rc)) return null;
      while (j < n.length && /\s/.test(n[j]!)) j++;
      while (i < rest.length && /\s/.test(rest[i]!)) i++;
      continue;
    }
    if (rc.toLowerCase() !== nc.toLowerCase()) return null;
    i++;
    j++;
  }
  const next = rest[i];
  if (next !== undefined && /[A-Za-z0-9]/.test(next)) return null;
  return i;
}

function isIncompleteKnown(rest: string, names: string[]): boolean {
  const rf = foldName(rest);
  if (!rf) return false;
  return names.some(n => {
    const nf = foldName(n);
    return nf.includes(' ') && nf.startsWith(rf) && nf !== rf;
  });
}

/** `@name` at the caret, or null once that mention is finished. */
export function mentionAt(
  value: string,
  caret: number,
  names: string[] = []
): { start: number; query: string } | null {
  const head = value.slice(0, caret);
  const at = head.lastIndexOf('@');
  if (at < 0) return null;
  const before = at === 0 ? '' : head[at - 1];
  if (before && /[A-Za-z0-9]/.test(before)) return null; // an email, not a mention
  const query = head.slice(at + 1);
  if (query.includes('\n') || query.includes('@')) return null;

  const q = foldName(query);
  const namesFold = names.map(foldName);
  // Still typing a longer existing name (`@Frontend d` → "Frontend Developer").
  if (namesFold.some(n => n.startsWith(q) && n !== q)) {
    return { start: at, query };
  }
  if (namesFold.includes(q)) return { start: at, query };
  // Known agent, then the task: `@Frontend Developer please…`
  if (namesFold.some(n => q.startsWith(`${n} `))) {
    return null;
  }
  // New names stop at the first space so the rest of the chat is not the name.
  if (q.includes(' ')) return null;
  return { start: at, query };
}

/** All `@Name` tokens in order: known team names (spaces allowed), then new one-word names. */
export function draftMentions(text: string, names: string[]): string[] {
  const sorted = [...names].sort((a, b) => b.length - a.length);
  const out: string[] = [];
  const seen = new Set<string>();
  const push = (name: string) => {
    const key = foldName(name);
    if (!key || seen.has(key)) return;
    seen.add(key);
    out.push(name);
  };
  for (let i = 0; i < text.length; i++) {
    if (text[i] !== '@') continue;
    if (i > 0 && /[A-Za-z0-9]/.test(text[i - 1]!)) continue;
    const rest = text.slice(i + 1);
    const known = sorted.find(n => consumeKnown(rest, n) !== null);
    if (known) {
      push(known);
      i += consumeKnown(rest, known) ?? known.length;
      continue;
    }
    const m = rest.match(/^[A-Za-z0-9][A-Za-z0-9._-]*/);
    if (!m) continue;
    const word = m[0];
    const unique = uniqueByPrefix(word, names);
    if (unique) {
      push(unique);
      i += word.length;
      continue;
    }
    // `@Frontend` while the roster has "Frontend Developer" — still typing, not a new agent.
    if (isIncompleteKnown(word, names) || isIncompleteKnown(rest, names)) {
      i += word.length;
      continue;
    }
    push(word);
    i += word.length;
  }
  return out;
}

/** Unmatched `@Name` tokens in the draft - shown as chips in the Agents list. */
export function unknownMentions(text: string, names: string[]): string[] {
  const known = new Set(names.map(foldName));
  return draftMentions(text, names).filter(n => !known.has(foldName(n)));
}

/** Put back any `@Name` tokens Enhance dropped from the rewrite. */
export function withMentions(original: string, rewritten: string, names: string[]): string {
  const wanted = draftMentions(original, names);
  if (wanted.length === 0) return rewritten;
  const kept = new Set(draftMentions(rewritten, names).map(foldName));
  const missing = wanted.filter(n => !kept.has(foldName(n)));
  if (missing.length === 0) return rewritten;
  const prefix = missing.map(n => `@${n}`).join(' ');
  const body = rewritten.trim();
  return body ? `${prefix}\n\n${body}` : prefix;
}
