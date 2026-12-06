// The usage notch window: a black pill on the right screen edge with one ring
// per agent, and a hover card with its limit windows and live sessions. The
// Enhance cell on top rewrites the prompt typed in another app; the Batch cell
// under it shows the pit batch new prompts join, and switches it.
// A port of Codenotch's notch page; the state comes whole from the Rust side
// (src-tauri/src/notch), so this file only draws it and reports geometry.

import * as React from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowUpRightIcon,
  CheckIcon,
  ChevronDownIcon,
  FolderIcon,
  GitBranchIcon,
  Loader2Icon,
  MinusIcon,
  PenLineIcon,
  PencilIcon,
  SquareIcon,
} from 'lucide-react';

import {
  NOTCH_EVENT,
  enhanceStatus,
  enhanceCancel,
  enhanceTrigger,
  notchBatches,
  notchReady,
  notchState,
  pitCheckout,
  setNotchConfig,
  type EnhanceStatus,
  type LimitWindow,
  type NotchBatch,
  type NotchCell,
  type NotchSession,
  type NotchSnapshot,
  type NotchWorkState,
} from '@/store';

import { QUOTA_STALE_MS, claudeQuotaCurrent } from '@/lib/notch-quota';
import './notch.css';

const AMPLE = '#00FF88';
const WATCH = '#F2FF00';
const CRIT = '#FF3F00';
const TRACK = '#303030';
const INK = '#FFFFFF';
/** Designed page height - the window is this times the chosen size. */
const PAGE_H = 680;
/** The card is clipped, not scrolled; rows past this are counted instead. */
const SESSION_ROWS = 5;
/** The pointer has to be gone this long before the card closes. */
const HIDE_GRACE_MS = 250;

/** Keep in step with `Config::scale` in `src-tauri/src/notch/mod.rs`. */
const SCALE = { small: 0.7, medium: 0.78, large: 0.85 } as const;

/** Brand marks, drawn white by the stylesheet. */
const GLYPHS: Record<string, string> = {
  claude: '/sources/claude.svg',
  'claude-desktop': '/sources/claude.svg',
  codex: '/sources/codex.svg',
  cursor: '/sources/cursor.svg',
  antigravity: '/sources/antigravity.svg',
  copilot: '/sources/copilot.svg',
};

const DOT: Record<NotchWorkState, string> = {
  running: INK,
  attention: WATCH,
  done: AMPLE,
  idle: TRACK,
};

const tone = (f: number) => (f >= 0.8 ? CRIT : f >= 0.5 ? WATCH : AMPLE);

/** Whole percents, except where rounding would read as nothing used or nothing left. */
function smallPct(v: number) {
  if (v <= 0) return '0';
  const t = Math.round(v * 10) / 10;
  if (t < 0.1) return '<0.1';
  if (t > 99.9) return '>99.9';
  return t.toFixed(1);
}
const pctText = (v: number) => (v > 0 && v < 1 ? smallPct(v) : String(Math.round(v)));

function usedCopy(v: number) {
  if ((v > 0 && v < 1) || (v > 99 && v < 100)) {
    const left = 100 - v > 99.9 ? '>99.9' : smallPct(Math.max(0, 100 - v));
    return `${smallPct(v)}% used · ${left}% left`;
  }
  const u = Math.round(v);
  return `${u}% used · ${Math.max(0, 100 - u)}% left`;
}

/** Calendar days, so a clock change cannot move the answer. */
function daysApart(from: number, to: number) {
  const day = (ms: number) => {
    const d = new Date(ms);
    return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  };
  return Math.round((day(to) - day(from)) / 86_400_000);
}

function resetCopy(ms: number | null | undefined, now: number) {
  if (!ms) return '';
  const diff = ms - now;
  if (diff <= 0) return 'Resetting…';
  const min = Math.round(diff / 60_000);
  if (min < 60) return `Resets in ${Math.max(1, min)} min`;
  const d = new Date(ms);
  // A weekday only names a day in the coming week.
  if (daysApart(now, ms) >= 7) {
    return `Resets ${d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })}`;
  }
  const t = d.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  if (diff < 86_400_000) return `Resets at ${t}`;
  return `Resets ${d.toLocaleDateString(undefined, { weekday: 'short' })} ${t}`;
}

function ago(ms: number, now: number) {
  const m = Math.max(0, Math.round((now - ms) / 60_000));
  return m < 60 ? `${m}m ago` : `${Math.round(m / 60)}h ago`;
}

function arc(r: number, frac: number, color: string, width: number, opacity?: number) {
  const c = 2 * Math.PI * r;
  return (
    <circle
      cx="28"
      cy="28"
      r={r}
      fill="none"
      stroke={color}
      strokeWidth={width}
      strokeDasharray={`${(c * Math.min(Math.max(frac, 0), 1)).toFixed(2)} ${c.toFixed(2)}`}
      transform="rotate(-90 28 28)"
      opacity={opacity}
    />
  );
}

function Glyph({ id, small = false }: { id: string; small?: boolean }) {
  const src = GLYPHS[id];
  if (src) {
    return <img className={small ? 'notch-mark small' : 'notch-mark'} src={src} alt="" />;
  }
  return small ? null : <span>{id.slice(0, 2)}</span>;
}

/** Claude Code's sign-in or the Claude app's: both are read the same way. */
function isClaude(cell: NotchCell) {
  return cell.id === 'claude' || cell.id === 'claude-desktop';
}

function windowCurrent(cell: NotchCell, w: LimitWindow | undefined, now: number) {
  if (!w || !isClaude(cell)) return !!w;
  return claudeQuotaCurrent(cell.status, cell.fetchedAt, w.resetsAt, now);
}

function Ring({ cell, now }: { cell: NotchCell; now: number }) {
  const headRaw = cell.headline != null ? cell.windows[cell.headline] : undefined;
  const head = windowCurrent(cell, headRaw, now) ? headRaw : undefined;
  return (
    <svg viewBox="0 0 56 56">
      <circle cx="28" cy="28" r="22" fill="#111" />
      <circle cx="28" cy="28" r="25" fill="none" stroke={TRACK} strokeWidth="5" />
      {head && arc(25, head.usedPercent / 100, tone(head.usedPercent / 100), 5)}
      {cell.state === 'running' && <g className="notch-arc-spin">{arc(19, 0.28, INK, 2.5)}</g>}
      {cell.state === 'attention' && (
        <g className="notch-arc-pulse">
          <circle cx="28" cy="28" r="19" fill="none" stroke={WATCH} strokeWidth="2.5" />
        </g>
      )}
    </svg>
  );
}

function WindowBlock({ w, now, current }: { w: LimitWindow; now: number; current: boolean }) {
  const f = w.usedPercent / 100;
  const reset =
    current || !w.resetsAt
      ? resetCopy(w.resetsAt, now)
      : `Last reported reset: ${new Date(w.resetsAt).toLocaleString()}`;
  return (
    <div className="notch-win">
      <div className="notch-row">
        <span className="notch-label">{w.label}</span>
        <span className="notch-reset">{reset}</span>
      </div>
      <div className="notch-track">
        <div
          className="notch-fill"
          style={{
            width: `${(Math.min(Math.max(f, 0), 1) * 100).toFixed(0)}%`,
            background: tone(f),
          }}
        />
      </div>
      <div className="notch-used">{usedCopy(w.usedPercent)}</div>
    </div>
  );
}

function SessionRow({ s }: { s: NotchSession }) {
  const open = s.projectId
    ? () => void invoke('notch_open', { projectId: s.projectId }).catch(() => {})
    : undefined;
  return (
    <div className={`notch-srow${open ? ' link' : ''}`} title={s.prompt || s.title} onClick={open}>
      <span className="notch-dot" style={{ background: DOT[s.state] }} />
      <span className="notch-sname">{s.title}</span>
      {(s.detail || s.state === 'done') && (
        <span className="notch-sdetail">{s.detail || 'Done'}</span>
      )}
      <button
        type="button"
        className="notch-x"
        aria-label="Dismiss"
        onClick={e => {
          e.stopPropagation();
          void invoke('notch_dismiss', { id: s.id }).catch(() => {});
        }}
      >
        ✕
      </button>
    </div>
  );
}

function Card({ cell, snap, now }: { cell: NotchCell; snap: NotchSnapshot; now: number }) {
  const sessions = snap.sessions.filter(s => s.provider === cell.id);
  const stale =
    cell.status === 'stale' || (cell.fetchedAt > 0 && now - cell.fetchedAt > QUOTA_STALE_MS);
  const claudeKnown =
    isClaude(cell) &&
    cell.windows.length > 0 &&
    cell.windows.some(w => !claudeQuotaCurrent(cell.status, cell.fetchedAt, w.resetsAt, now));
  return (
    <>
      <div className="notch-head">
        <Glyph id={cell.id} small />
        <span className="notch-title">{cell.label} Usage</span>
      </div>
      {stale && cell.fetchedAt > 0 && (
        <div className="notch-sub">Updated {ago(cell.fetchedAt, now)}</div>
      )}
      {cell.windows.length === 0 ? (
        <div className="notch-note">
          {cell.note || 'Waiting for the first reading…'}
          {/* Its quota is read from the running app, so the fix is one click here. */}
          {cell.id === 'antigravity' && (
            <button
              type="button"
              className="notch-link"
              onClick={() => void invoke('open_editor', { editor: 'antigravity' }).catch(() => {})}
            >
              Open Antigravity
            </button>
          )}
        </div>
      ) : (
        <>
          {claudeKnown && <div className="notch-note">Last known usage — not current.</div>}
          {cell.windows.map((w, i) => (
            <WindowBlock
              key={`${w.label}-${i}`}
              w={w}
              now={now}
              current={
                !isClaude(cell) || claudeQuotaCurrent(cell.status, cell.fetchedAt, w.resetsAt, now)
              }
            />
          ))}
        </>
      )}
      {sessions.length > 0 && (
        <div className="notch-sessions">
          {sessions.slice(0, SESSION_ROWS).map(s => (
            <SessionRow key={s.id} s={s} />
          ))}
          {sessions.length > SESSION_ROWS && (
            <div className="notch-more">and {sessions.length - SESSION_ROWS} more</div>
          )}
        </div>
      )}
      {!snap.monitoring && (
        <div className="notch-note">Allow IDE monitoring in OpenPrompt to see sessions here.</div>
      )}
    </>
  );
}

// ---- Enhance ----

const ENHANCE_ID = 'enhance';

type EnhancePhase = 'busy' | 'done' | 'copied' | 'failed' | 'off' | 'ready' | 'idle';

/** Where Enhance is, from the notch status. */
function enhancePhase(status: EnhanceStatus): EnhancePhase {
  if (status.busy) return 'busy';
  if (status.outcome === 'done') return 'done';
  // The rewrite is on the clipboard: the IDE would not come forward to take it.
  if (status.outcome === 'copied') return 'copied';
  if (status.outcome === 'failed') return 'failed';
  if (status.outcome === 'off') return 'off';
  return status.available ? 'ready' : 'idle';
}

const PHASE_WORD: Record<EnhancePhase, string> = {
  busy: 'Working',
  done: 'Done',
  copied: 'Paste',
  failed: 'Failed',
  off: 'Off',
  ready: 'Enhance',
  idle: 'Enhance',
};

function EnhanceCell({ phase }: { phase: EnhancePhase }) {
  const full = phase === 'ready' || phase === 'done' || phase === 'copied' || phase === 'failed';
  return (
    <div
      className="notch-cell"
      data-cell={ENHANCE_ID}
      title={
        phase === 'ready'
          ? 'Click for Quick Enhance'
          : phase === 'busy'
            ? 'Click to stop'
            : undefined
      }
    >
      <div className={`notch-ringwrap${phase === 'idle' || phase === 'off' ? ' notch-dim' : ''}`}>
        <svg viewBox="0 0 56 56">
          <circle cx="28" cy="28" r="22" fill="#111" />
          <circle cx="28" cy="28" r="25" fill="none" stroke={TRACK} strokeWidth="5" />
          {full && arc(25, 1, phase === 'failed' ? CRIT : AMPLE, 5)}
          {phase === 'busy' && <g className="notch-arc-spin">{arc(19, 0.28, INK, 2.5)}</g>}
        </svg>
        <div className="notch-glyph">
          <PencilIcon className="notch-icon" strokeWidth={2.25} />
        </div>
      </div>
      <div className="notch-pct notch-word">{PHASE_WORD[phase]}</div>
    </div>
  );
}

/** The Enhance card: the draft, Quick Enhance first, then Smart Enhance. */
function EnhanceCard({ initial }: { initial: EnhanceStatus }) {
  const [status, setStatus] = React.useState(initial);
  // The draft changes as the user types; follow it while the card is open.
  React.useEffect(() => {
    let alive = true;
    const refresh = () =>
      enhanceStatus()
        .then(s => alive && setStatus(s))
        .catch(() => {});
    const t = window.setInterval(refresh, 350);
    return () => {
      alive = false;
      window.clearInterval(t);
    };
  }, []);
  const run = (mode: 'full' | 'wording') => {
    if (status.busy) return;
    setStatus(s => ({ ...s, busy: true }));
    void enhanceTrigger(mode).catch(() => {});
  };
  return (
    <>
      <div className="notch-head">
        <PencilIcon className="notch-icon small" strokeWidth={2.25} />
        <span className="notch-title">Enhance</span>
        {(status.available || status.busy) && status.source ? (
          <span className="notch-badge">{status.source}</span>
        ) : null}
      </div>
      {!status.available && !status.busy ? (
        <div className="notch-note">Type a prompt in your AI tool to enhance it.</div>
      ) : (
        <>
          <div className="notch-draft">{status.draft || '…'}</div>
          {status.busy ? (
            <div className="notch-btn notch-busy">
              <Loader2Icon className="notch-btn-icon notch-spin" />
              Enhancing…
              <button
                type="button"
                className="notch-stop"
                title="Stop enhancing - the draft stays as you typed it"
                onClick={() => void enhanceCancel().catch(() => {})}
              >
                <SquareIcon className="notch-stop-icon" />
                Stop
              </button>
            </div>
          ) : (
            <>
              <button
                type="button"
                className="notch-btn primary"
                title="Fix the wording of the draft alone - no project context"
                onClick={() => run('wording')}
              >
                <PenLineIcon className="notch-btn-icon" />
                Quick Enhance
              </button>
              <button
                type="button"
                className="notch-btn"
                title="Rewrite with project context"
                onClick={() => run('full')}
              >
                <PencilIcon className="notch-btn-icon" strokeWidth={2.25} />
                Smart Enhance
              </button>
            </>
          )}
        </>
      )}
    </>
  );
}

// ---- Batch ----

const BATCH_ID = 'batch';
/** A batch's key in the list: main has no id. */
const batchKey = (id: string | null) => id ?? 'main';
/** Mark the list's edges that have more past them, for the stylesheet to fade. */
const edges = (list: HTMLElement) => {
  list.toggleAttribute('data-above', list.scrollTop > 1);
  list.toggleAttribute('data-below', list.scrollTop + list.clientHeight < list.scrollHeight - 1);
};
const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** The current batch of the project being worked in, by name. */
function BatchCell({ batch }: { batch: NotchBatch }) {
  return (
    <div
      className="notch-cell"
      data-cell={BATCH_ID}
      title={`${batch.project}: new prompts join ${batch.current}`}
    >
      <div className="notch-ringwrap">
        <svg viewBox="0 0 56 56">
          <circle cx="28" cy="28" r="22" fill="#111" />
          <circle cx="28" cy="28" r="25" fill="none" stroke={TRACK} strokeWidth="5" />
        </svg>
        <div className="notch-glyph">
          <GitBranchIcon className="notch-icon" strokeWidth={2.25} />
        </div>
      </div>
      <div className="notch-pct notch-word notch-batch-name">{batch.current}</div>
    </div>
  );
}

/**
 * A project's batches, the current one checked: a click checks another out.
 * The project is on top: the one being worked in, or another picked from the
 * list its name opens. Long lists scroll inside the card; long names are cut
 * and read whole on hover.
 */
function BatchCard({ batch }: { batch: NotchBatch }) {
  const projects = batch.projects ?? [];
  const many = projects.length > 1;
  /** Another project picked from the list; null shows the one worked in. */
  const [picked, setPicked] = React.useState<string | null>(null);
  const [other, setOther] = React.useState<NotchBatch | null>(null);
  const [picking, setPicking] = React.useState(false);
  const [switching, setSwitching] = React.useState<string | null>(null);
  const [error, setError] = React.useState('');
  const listRef = React.useRef<HTMLDivElement>(null);

  const viewId = picked ?? batch.projectId;
  const shown = picked === null ? batch : other?.projectId === picked ? other : null;
  const name = shown?.project ?? projects.find(p => p.id === viewId)?.name ?? '';

  const load = async (id: string) => {
    try {
      const read = await notchBatches(id);
      if (read) setOther(read);
      else setError('That project is no longer on this device.');
    } catch (e) {
      setError(String(e));
    }
  };
  const pick = (id: string) => {
    setPicking(false);
    setError('');
    if (id === batch.projectId) {
      setPicked(null);
      return;
    }
    setPicked(id);
    void load(id);
  };
  const switchTo = async (id: string | null) => {
    if (!shown) return;
    setSwitching(batchKey(id));
    setError('');
    try {
      await pitCheckout(shown.projectId, id);
      // The worked-in project's new batch comes with the next snapshot; another's is read again.
      if (picked !== null) await load(shown.projectId);
    } catch (e) {
      setError(String(e));
    } finally {
      setSwitching(null);
    }
  };
  const open = () => void invoke('notch_open', { projectId: viewId }).catch(() => {});

  // What is checked stays in sight when the list is longer than the card.
  React.useLayoutEffect(() => {
    const list = listRef.current;
    if (!list) return;
    list.querySelector<HTMLElement>('.on')?.scrollIntoView({ block: 'nearest' });
    edges(list);
  }, [picking, shown?.projectId, shown?.batches.length]);

  return (
    <>
      <div className="notch-head">
        <GitBranchIcon className="notch-icon small" strokeWidth={2.25} />
        <span className="notch-title">{picking ? 'Projects' : 'Batch'}</span>
        {picking ? (
          <span className="notch-badge">{count(projects.length, 'project', 'projects')}</span>
        ) : shown && shown.batches.length > 1 ? (
          <span className="notch-badge">{count(shown.batches.length, 'batch', 'batches')}</span>
        ) : null}
      </div>
      <div className="notch-proj">
        <button
          type="button"
          className={`notch-pbtn${picking ? ' open' : ''}`}
          title={many ? `${name}\nPick another project` : `${name}\nOpen in OpenPrompt`}
          onClick={() => (many ? setPicking(v => !v) : open())}
        >
          <FolderIcon className="notch-btn-icon" />
          <span className="notch-pname">{name}</span>
          {many && <ChevronDownIcon className="notch-btn-icon notch-chev" />}
        </button>
        <button
          type="button"
          className="notch-iconbtn"
          title={`Open ${name} in OpenPrompt`}
          aria-label={`Open ${name} in OpenPrompt`}
          onClick={open}
        >
          <ArrowUpRightIcon className="notch-btn-icon" />
        </button>
      </div>
      {picking ? (
        <div ref={listRef} className="notch-list" onScroll={e => edges(e.currentTarget)}>
          {projects.map(p => (
            <button
              key={p.id}
              type="button"
              className={`notch-brow${p.id === viewId ? ' on' : ''}`}
              title={`${p.name}\nNew prompts join ${p.current}${p.id === batch.projectId ? '\nWorked in now' : ''}`}
              onClick={() => pick(p.id)}
            >
              <span className={`notch-btn-icon${p.id === batch.projectId ? ' notch-live' : ''}`} />
              <span className="notch-bname">{p.name}</span>
              <span className="notch-bmeta">{p.current}</span>
            </button>
          ))}
        </div>
      ) : (
        <>
          <div className="notch-sub">
            {picked === null
              ? 'New prompts join the checked-out batch.'
              : 'Not the project you are working in now.'}
          </div>
          <div ref={listRef} className="notch-list" onScroll={e => edges(e.currentTarget)}>
            {!shown ? (
              <div className="notch-more">
                <Loader2Icon className="notch-btn-icon notch-spin" />
              </div>
            ) : (
              shown.batches.map(b => (
                <button
                  key={batchKey(b.id)}
                  type="button"
                  className={`notch-brow${b.current ? ' on' : ''}`}
                  disabled={b.current || switching !== null}
                  title={b.current ? `${b.title}\nThe current batch` : `Switch to ${b.title}`}
                  onClick={() => void switchTo(b.id)}
                >
                  {switching === batchKey(b.id) ? (
                    <Loader2Icon className="notch-btn-icon notch-spin" />
                  ) : b.current ? (
                    <CheckIcon className="notch-btn-icon" />
                  ) : (
                    <span className="notch-btn-icon" />
                  )}
                  <span className="notch-bname wrap">{b.title}</span>
                </button>
              ))
            )}
          </div>
        </>
      )}
      {error && <div className="notch-note notch-error">{error}</div>}
    </>
  );
}

type Rect = { left: number; top: number; right: number; bottom: number };
const inRect = (x: number, y: number, r: Rect, pad: number) =>
  x >= r.left - pad && y >= r.top - pad && x < r.right + pad && y < r.bottom + pad;

export function NotchApp() {
  const [snap, setSnap] = React.useState<NotchSnapshot | null>(null);
  /** The hovered cell; the card is open while this is set. */
  const [hoverId, setHoverId] = React.useState<string | null>(null);
  const [now, setNow] = React.useState(() => Date.now());

  const pillRef = React.useRef<HTMLDivElement>(null);
  const cardRef = React.useRef<HTMLDivElement>(null);
  const tailRef = React.useRef<HTMLDivElement>(null);
  const hoverRef = React.useRef<string | null>(null);
  const hideTimer = React.useRef<number | undefined>(undefined);
  const press = React.useRef<{ x: number; y: number; id: string | null } | null>(null);
  const dragging = React.useRef(false);

  const snapRef = React.useRef(snap);
  hoverRef.current = hoverId;
  snapRef.current = snap;
  const scale: number = SCALE[snap?.config.size ?? 'medium'] ?? 1;
  const cells = snap?.cells ?? [];
  const hovered = cells.find(c => c.id === hoverId) ?? null;
  const enhanceOpen = hoverId === ENHANCE_ID;
  const batch = snap?.batch ?? null;
  const batchOpen = hoverId === BATCH_ID && !!batch;
  const phase = snap ? enhancePhase(snap.enhance) : 'idle';

  React.useEffect(() => {
    document.documentElement.classList.add('notch-root');
    const noMenu = (e: MouseEvent) => e.preventDefault();
    document.addEventListener('contextmenu', noMenu);
    const painted = requestAnimationFrame(() => {
      requestAnimationFrame(() => void notchReady().catch(() => {}));
    });
    return () => {
      cancelAnimationFrame(painted);
      document.documentElement.classList.remove('notch-root');
      document.removeEventListener('contextmenu', noMenu);
    };
  }, []);

  React.useEffect(() => {
    let alive = true;
    notchState()
      .then(s => alive && setSnap(s))
      .catch(() => {});
    const un = listen<NotchSnapshot>(NOTCH_EVENT, e => setSnap(e.payload));
    const unLeft = listen('notch-pointer-left', () => {
      window.clearTimeout(hideTimer.current);
      setHoverId(null);
    });
    const unDrag = listen('notch-drag-end', () => {
      dragging.current = false;
      press.current = null;
    });
    // Resets and ages move with time.
    const t = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => {
      alive = false;
      window.clearInterval(t);
      for (const u of [un, unLeft, unDrag]) void u.then(f => f());
    };
  }, []);

  // A card for an agent that is no longer listed closes, and so does the
  // batch card once no project is being worked in.
  const hasBatch = !!batch;
  React.useEffect(() => {
    if (!hoverId || hoverId === ENHANCE_ID || (hoverId === BATCH_ID && hasBatch)) return;
    if (!cells.some(c => c.id === hoverId)) setHoverId(null);
  }, [cells, hoverId, hasBatch]);

  // Place the card beside the hovered ring, then report what is clickable.
  // Rust makes everything else click-through, so this runs on every change.
  React.useLayoutEffect(() => {
    const pill = pillRef.current;
    if (!pill) return;
    const card = cardRef.current;
    const tail = tailRef.current;
    const place = () => {
      if (card && tail && hoverId) {
        const ring = pill.querySelector<HTMLElement>(`[data-cell="${hoverId}"] .notch-ringwrap`);
        const rr = (ring ?? pill).getBoundingClientRect();
        // Viewport coordinates are scaled; the card is placed in page coordinates.
        const cy = (rr.top + rr.height / 2) / scale;
        const ch = card.offsetHeight;
        const top = Math.max(8, Math.min(Math.round(cy - ch / 2), PAGE_H - ch - 8));
        card.style.top = `${top}px`;
        const th = tail.offsetHeight || 36;
        const ty = Math.max(top + 16 + th / 2, Math.min(top + ch - 16 - th / 2, cy));
        tail.style.top = `${Math.round(ty - th / 2)}px`;
      }
      const k = window.devicePixelRatio || 1;
      const rect = (el: HTMLElement) => {
        const r = el.getBoundingClientRect();
        return [r.left * k, r.top * k, r.width * k, r.height * k];
      };
      const rects = [pill, ...(hoverId && card && tail ? [tail, card] : [])].map(rect);
      void invoke('notch_set_hot', { rects, expanded: !!hoverId, provider: hoverId }).catch(
        () => {}
      );
    };
    place();
    // The Enhance card refills its own draft and grows with no new snapshot.
    // Unreported, its buttons sat outside the clickable area: the click went to
    // the app behind, and resting there closed the card.
    if (!card) return;
    const resized = new ResizeObserver(place);
    resized.observe(card);
    return () => resized.disconnect();
  }, [snap, hoverId, scale]);

  // Hover by geometry: pill, card, and the gap between them. Element events
  // are unreliable in a transparent click-through window. The points come from
  // the page's own mousemove where the window gets one, and from Rust's
  // pointer watcher where it does not: the macOS panel never has focus, and a
  // WKWebView without focus sees clicks but no mouse moves.
  React.useEffect(() => {
    const scheduleHide = () => {
      window.clearTimeout(hideTimer.current);
      hideTimer.current = window.setTimeout(() => setHoverId(null), HIDE_GRACE_MS);
    };
    const cellAt = (x: number, y: number) => {
      for (const el of pillRef.current?.querySelectorAll<HTMLElement>('[data-cell]') ?? []) {
        if (inRect(x, y, el.getBoundingClientRect(), 6)) return el.dataset.cell ?? null;
      }
      return null;
    };
    const hot = (x: number, y: number) => {
      const pill = pillRef.current?.getBoundingClientRect();
      if (!pill) return false;
      if (inRect(x, y, pill, 4)) return true;
      const card = hoverRef.current ? cardRef.current?.getBoundingClientRect() : undefined;
      if (!card) return false;
      if (inRect(x, y, card, 4)) return true;
      const box = {
        left: Math.min(pill.left, card.left),
        top: Math.min(pill.top, card.top),
        right: Math.max(pill.right, card.right),
        bottom: Math.max(pill.bottom, card.bottom),
      };
      return inRect(x, y, box, 0);
    };
    /** The cursor is at (x, y) in CSS px: open, keep or start closing the card. */
    const hoverAt = (x: number, y: number) => {
      if (dragging.current) return;
      if (hot(x, y)) {
        window.clearTimeout(hideTimer.current);
        const id = cellAt(x, y);
        if (id) setHoverId(id);
      } else if (hoverRef.current) {
        scheduleHide();
      }
    };
    const onMove = (e: MouseEvent) => {
      if (press.current && !dragging.current) {
        if (
          Math.abs(e.clientY - press.current.y) > 4 ||
          Math.abs(e.clientX - press.current.x) > 4
        ) {
          dragging.current = true;
          window.clearTimeout(hideTimer.current);
          setHoverId(null);
          void invoke('notch_drag_begin').catch(() => {
            dragging.current = false;
          });
        }
      }
      hoverAt(e.clientX, e.clientY);
    };
    const unPointer = listen<[number, number]>('notch-pointer', e =>
      hoverAt(e.payload[0], e.payload[1])
    );
    const onOut = (e: MouseEvent) => {
      if (!e.relatedTarget && hoverRef.current) scheduleHide();
    };
    const onUp = (e: MouseEvent) => {
      if (e.button !== 0) return;
      if (dragging.current) {
        void invoke('notch_drag_end').catch(() => {});
      } else if (snapRef.current?.config.minimized && press.current) {
        void setNotchConfig({ ...snapRef.current.config, minimized: false }).catch(() => {});
      } else if (press.current?.id === ENHANCE_ID) {
        // The cell's click is the popup's first button.
        const status = snapRef.current?.enhance;
        if (status?.busy) void enhanceCancel().catch(() => {});
        else if (status?.available) void enhanceTrigger('wording').catch(() => {});
      }
      press.current = null;
    };
    document.addEventListener('mousemove', onMove);
    document.addEventListener('mouseout', onOut);
    document.addEventListener('mouseup', onUp);
    return () => {
      document.removeEventListener('mousemove', onMove);
      document.removeEventListener('mouseout', onOut);
      document.removeEventListener('mouseup', onUp);
      void unPointer.then(f => f());
      window.clearTimeout(hideTimer.current);
    };
  }, []);

  if (!snap) return null;

  const minimized = !!snap.config.minimized;
  const setMinimized = (next: boolean) => {
    if (next) setHoverId(null);
    void setNotchConfig({ ...snap.config, minimized: next }).catch(() => {});
  };

  return (
    <div
      className="notch"
      data-edge={snap.config.edge === 'left' ? 'left' : 'right'}
      style={{ transform: minimized || scale === 1 ? undefined : `scale(${scale})` }}
    >
      {!minimized && (hovered || enhanceOpen || batchOpen) && (
        <>
          <div ref={cardRef} className="notch-card">
            {hovered ? (
              <Card cell={hovered} snap={snap} now={now} />
            ) : batchOpen && batch ? (
              <BatchCard batch={batch} />
            ) : (
              <EnhanceCard initial={snap.enhance} />
            )}
          </div>
          <div ref={tailRef} className="notch-tail" />
        </>
      )}
      <div
        ref={pillRef}
        className={`notch-pill${minimized ? ' min' : ''}`}
        onMouseDown={e => {
          if (e.button !== 0) return;
          const cell = (e.target as HTMLElement).closest<HTMLElement>('[data-cell]');
          press.current = {
            x: e.clientX,
            y: e.clientY,
            id: cell?.dataset.cell ?? hoverRef.current,
          };
        }}
        onContextMenu={e => {
          e.preventDefault();
          setHoverId(null);
          void invoke('notch_menu').catch(() => {});
        }}
      >
        {minimized ? (
          <img className="notch-mark brand" src="/logo-mark.png" alt="" title="Open notch" />
        ) : (
          <>
            <EnhanceCell phase={phase} />
            {batch && <BatchCell batch={batch} />}
            {cells.map(cell => {
              const head = cell.headline != null ? cell.windows[cell.headline] : undefined;
              const live = !!head && (!isClaude(cell) || windowCurrent(cell, head, now));
              const stale =
                cell.status === 'stale' ||
                (cell.fetchedAt > 0 && now - cell.fetchedAt > QUOTA_STALE_MS);
              return (
                <div key={cell.id} className="notch-cell" data-cell={cell.id}>
                  <div
                    className={`notch-ringwrap${stale || (isClaude(cell) && head && !live) ? ' notch-dim' : ''}`}
                  >
                    <Ring cell={cell} now={now} />
                    <div
                      className={`notch-glyph${live && head && head.usedPercent >= 100 ? ' notch-dim' : ''}`}
                    >
                      <Glyph id={cell.id} />
                    </div>
                  </div>
                  <div className="notch-pct">
                    {live && head ? `${pctText(head.usedPercent)}%` : '—'}
                  </div>
                </div>
              );
            })}
          </>
        )}
        {!minimized && (
          <div className="notch-winbtns" onMouseDown={e => e.stopPropagation()}>
            <button
              type="button"
              className="notch-winbtn"
              title="Minimize"
              onClick={() => setMinimized(true)}
            >
              <MinusIcon />
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
