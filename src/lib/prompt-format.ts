/**
 * Captured prompts keep the line breaks, pasted code and file paths the IDE
 * recorded. HTML collapses that into one line. Split it into blocks the
 * capture thread can show as prose, code and paths.
 */

export type PromptBlock =
  | { kind: 'text'; text: string }
  | { kind: 'code'; text: string; label?: string }
  | { kind: 'path'; text: string }
  | { kind: 'note'; text: string };

type Hit = { start: number; end: number; block: PromptBlock };

/** True when the bubble should use the column width so code can scroll. */
export function capturePromptIsWide(text: string): boolean {
  return segmentPrompt(text).some(b => b.kind !== 'text' || b.text.includes('\n'));
}

export function segmentPrompt(text: string): PromptBlock[] {
  const src = text.replace(/\r\n/g, '\n');
  const hits = collect(src);
  const out: PromptBlock[] = [];
  let cursor = 0;
  for (const hit of hits) {
    out.push(...textBlocks(src.slice(cursor, hit.start)));
    out.push(hit.block);
    cursor = hit.end;
  }
  out.push(...textBlocks(src.slice(cursor)));
  return out.length > 0 ? out : [{ kind: 'text', text: src }];
}

function collect(src: string): Hit[] {
  const hits: Hit[] = [];
  const add = (re: RegExp, toBlock: (m: RegExpExecArray) => PromptBlock | null) => {
    for (const m of src.matchAll(re)) {
      if (m.index == null) continue;
      const block = toBlock(m);
      if (!block) continue;
      hits.push({ start: m.index, end: m.index + m[0].length, block });
    }
  };

  // IDE paste wrappers. The close tag sometimes repeats the id attribute.
  add(/<pasted_content\b[^>]*>([\s\S]*?)<\/pasted_content\b[^>]*>/gi, m => {
    const body = trimEdges(m[1]);
    return body.trim() ? { kind: 'code', text: body } : null;
  });
  add(/<code_selection\b([^>]*)>([\s\S]*?)<\/code_selection>/gi, m => {
    const body = trimEdges(m[2]);
    if (!body.trim()) return null;
    return { kind: 'code', text: body, label: attr(m[1], 'path') };
  });
  add(/<system-reminder\b[^>]*>([\s\S]*?)<\/system-reminder>/gi, m => {
    const body = trimEdges(m[1]);
    return body.trim() ? { kind: 'note', text: body } : null;
  });
  // Fenced code, including ```12:40:src/App.tsx citations.
  add(/```([^\n`]*)\n([\s\S]*?)```/g, m => {
    const body = m[2].replace(/\n$/, '');
    if (!body.trim()) return null;
    return { kind: 'code', text: body, label: fenceLabel(m[1]) };
  });

  hits.sort((a, b) => a.start - b.start || b.end - a.end);
  const kept: Hit[] = [];
  let cursor = 0;
  for (const hit of hits) {
    if (hit.start < cursor) continue;
    kept.push(hit);
    cursor = hit.end;
  }
  return kept;
}

function textBlocks(raw: string): PromptBlock[] {
  const trimmed = trimEdges(raw);
  if (!trimmed.trim()) return [];
  const out: PromptBlock[] = [];
  let buf: string[] = [];
  const flush = () => {
    const joined = trimEdges(buf.join('\n'));
    buf = [];
    if (joined.trim()) out.push({ kind: 'text', text: joined });
  };
  for (const line of trimmed.split('\n')) {
    const paths = pathsOnLine(line);
    if (paths) {
      flush();
      for (const path of paths) out.push({ kind: 'path', text: path });
    } else buf.push(line);
  }
  flush();
  return out;
}

/** One line of only file mentions, or null when the line is a sentence. */
function pathsOnLine(line: string): string[] | null {
  const quoted = mentioned(line, /@"([^"]+)"/g, /@"[^"]+"/g);
  if (quoted) return quoted;
  const at = mentioned(line, /@([^\s@]+)/g, /@[^\s@]+/g);
  if (at) return at;
  const one = pathText(line);
  return one ? [one] : null;
}

function mentioned(line: string, pick: RegExp, drop: RegExp): string[] | null {
  const found = [...line.matchAll(pick)].map(m => m[1].trim()).filter(p => pathText(p));
  if (found.length === 0 || line.replace(drop, '').trim()) return null;
  return found;
}

/** A line that is a file or folder path, not a sentence that mentions one. */
function pathText(line: string): string | null {
  let t = line.trim();
  if (t.startsWith('`') && t.endsWith('`') && t.length > 2) t = t.slice(1, -1).trim();
  if (t.startsWith('@')) t = t.slice(1).trim();
  if (
    (t.startsWith('"') && t.endsWith('"') && t.length > 2) ||
    (t.startsWith("'") && t.endsWith("'") && t.length > 2)
  ) {
    t = t.slice(1, -1).trim();
  }
  if (!t || t.length > 500 || t.includes('://') || t.includes('<') || t.includes('>')) return null;
  if (
    /^[A-Za-z]:[\\/]/.test(t) &&
    !/\s(?:is|the|a|an|to|for|and|or|in|of|on|with|this|that)\s/i.test(t)
  )
    return t;
  if (/\s/.test(t) || t.startsWith('//')) return null;
  if ((t.startsWith('./') || t.startsWith('../')) && t.length > 3) return t;
  if (t.startsWith('/') && t.slice(1).includes('/')) return t;
  const seps = t.match(/[\\/]/g)?.length ?? 0;
  if (seps >= 1 && /[\\/][^\\/]+\.[A-Za-z0-9]+$/.test(t)) return t;
  if (seps >= 2 && t.endsWith('/')) return t;
  return null;
}

function fenceLabel(info: string): string | undefined {
  const t = info.trim();
  if (!t) return undefined;
  return t.match(/^\d+:\d+:(.+)$/)?.[1] ?? t;
}

function attr(tag: string, name: string): string | undefined {
  const m = tag.match(new RegExp(`${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`, 'i'));
  const value = (m?.[1] ?? m?.[2])?.trim();
  return value || undefined;
}

function trimEdges(s: string): string {
  return s.replace(/^(?:[ \t]*\n)+/, '').replace(/(?:\n[ \t]*)+$/, '');
}
