/**
 * Agent CLI terminals: one xterm per tab, kept outside React.
 *
 * A tab's program keeps running while its pane is hidden, another project is
 * open, or Settings has replaced the workspace. The view only lends the
 * terminal a place on screen: it mounts the terminal's element when shown and
 * takes it back when it goes, so nothing is lost in between.
 */
import { Channel, invoke } from '@tauri-apps/api/core';
import { Terminal, type ITheme } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import { Unicode11Addon } from '@xterm/addon-unicode11';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { WebglAddon } from '@xterm/addon-webgl';
import '@xterm/xterm/css/xterm.css';

import { openUrl } from '@/store';

/** The OpenPrompt chat's tab. It opens on demand, like a terminal, and closes like one. */
export const CHAT_TAB = 'chat';

export type TerminalState = 'starting' | 'running' | 'exited' | 'failed';

export type TerminalTab = {
  id: string;
  projectId: string;
  agentId: string;
  /** "Claude", then "Claude 2" for a second one in the same project. */
  label: string;
  /** What the program named its window (Claude Code names the task), if anything. */
  title: string | null;
  state: TerminalState;
};

type Snapshot = {
  tabs: readonly TerminalTab[];
  /** Active tab per project. Unset, or a tab that is gone: whatever is still open. */
  active: ReadonlyMap<string, string>;
  /** Projects whose chat tab is open. None is, until it is asked for. */
  chats: ReadonlySet<string>;
};

let snap: Snapshot = { tabs: [], active: new Map(), chats: new Set() };
const listeners = new Set<() => void>();
const terminals = new Map<string, AgentTerminal>();

function commit(next: Partial<Snapshot>) {
  snap = { ...snap, ...next };
  for (const l of listeners) l();
}

export function subscribeTerminals(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export const terminalSnapshot = () => snap;

function updateTab(id: string, patch: Partial<TerminalTab>) {
  // A sign-in terminal has no tab; the workspace need not hear about it.
  if (!snap.tabs.some(t => t.id === id)) return;
  commit({ tabs: snap.tabs.map(t => (t.id === id ? { ...t, ...patch } : t)) });
}

export function setActiveTab(projectId: string, id: string) {
  if (snap.active.get(projectId) === id) return;
  commit({ active: new Map(snap.active).set(projectId, id) });
}

/** Open the project's chat tab, or bring it forward if it is open. */
export function openChat(projectId: string) {
  commit({
    chats: new Set(snap.chats).add(projectId),
    active: new Map(snap.active).set(projectId, CHAT_TAB),
  });
}

/** Close the project's chat tab. A conversation in it is saved; nothing is lost. */
export function closeChat(projectId: string) {
  if (!snap.chats.has(projectId)) return;
  const chats = new Set(snap.chats);
  chats.delete(projectId);
  const active = new Map(snap.active);
  if (active.get(projectId) === CHAT_TAB) active.delete(projectId);
  commit({ chats, active });
}

/** Start `agentId`'s CLI in `cwd` in a new tab of `projectId`, and show it. */
export function openTerminal(opts: {
  projectId: string;
  agentId: string;
  label: string;
  cwd: string;
}) {
  const same = snap.tabs.filter(t => t.projectId === opts.projectId && t.agentId === opts.agentId);
  const n = same.length ? Math.max(...same.map(t => ordinal(t.label))) + 1 : 1;
  const tab: TerminalTab = {
    id: crypto.randomUUID(),
    projectId: opts.projectId,
    agentId: opts.agentId,
    label: n > 1 ? `${opts.label} ${n}` : opts.label,
    title: null,
    state: 'starting',
  };
  terminals.set(tab.id, new AgentTerminal(tab.id, opts.agentId, opts.label, opts.cwd));
  commit({
    tabs: [...snap.tabs, tab],
    active: new Map(snap.active).set(opts.projectId, tab.id),
  });
  return tab.id;
}

const ordinal = (label: string) => Number(/ (\d+)$/.exec(label)?.[1] ?? 1);

/** Stop the tab's program and close it. */
export function closeTerminal(id: string) {
  closeTerminals([id]);
}

/**
 * Close tabs and stop their programs. When the tab on show goes, the nearest
 * one left standing to its right takes over, else to its left, else the chat
 * if it is open (the view decides, from what is open).
 */
export function closeTerminals(ids: readonly string[]) {
  const gone = new Set(ids);
  if (!snap.tabs.some(t => gone.has(t.id))) return;
  for (const id of gone) {
    terminals.get(id)?.dispose();
    terminals.delete(id);
  }
  const active = new Map(snap.active);
  for (const [projectId, id] of snap.active) {
    if (!gone.has(id)) continue;
    const row = snap.tabs.filter(t => t.projectId === projectId);
    const at = row.findIndex(t => t.id === id);
    const next =
      row.slice(at + 1).find(t => !gone.has(t.id)) ??
      row
        .slice(0, at)
        .reverse()
        .find(t => !gone.has(t.id));
    active.set(projectId, next?.id ?? CHAT_TAB);
  }
  commit({ tabs: snap.tabs.filter(t => !gone.has(t.id)), active });
}

/** A deleted project's terminals go with it, programs and all. */
export function closeProjectTerminals(projectId: string) {
  closeTerminals(snap.tabs.filter(t => t.projectId === projectId).map(t => t.id));
}

/** Put the terminal on screen inside `container`; returns the undo. */
export function mountTerminal(id: string, container: HTMLElement) {
  const t = terminals.get(id);
  if (!t) return () => {};
  t.mount(container);
  return () => t.unmount(container);
}

/**
 * The CLI's own sign-in, in `container` and outside the tab row. `onExit` runs
 * when it finishes (or gives up); the returned function stops it.
 */
export function signInTerminal(
  agentId: string,
  label: string,
  container: HTMLElement,
  onExit: () => void
) {
  const t = new AgentTerminal(crypto.randomUUID(), agentId, label, '', true, onExit);
  t.mount(container);
  t.setVisible(true);
  return () => t.dispose();
}

/** The tab came into view (drawn with WebGL, given the keyboard) or left it. */
export function showTerminal(id: string, visible: boolean) {
  terminals.get(id)?.setVisible(visible);
}

/** VS Code's terminal colours: the xterm defaults vanish on a white background. */
const DARK_ANSI: ITheme = {
  black: '#000000',
  red: '#cd3131',
  green: '#0dbc79',
  yellow: '#e5e510',
  blue: '#2472c8',
  magenta: '#bc3fbc',
  cyan: '#11a8cd',
  white: '#e5e5e5',
  brightBlack: '#666666',
  brightRed: '#f14c4c',
  brightGreen: '#23d18b',
  brightYellow: '#f5f543',
  brightBlue: '#3b8eea',
  brightMagenta: '#d670d6',
  brightCyan: '#29b8db',
  brightWhite: '#e5e5e5',
};

const LIGHT_ANSI: ITheme = {
  black: '#000000',
  red: '#cd3131',
  green: '#107c10',
  yellow: '#949800',
  blue: '#0451a5',
  magenta: '#bc05bc',
  cyan: '#0598bc',
  white: '#555555',
  brightBlack: '#666666',
  brightRed: '#cd3131',
  brightGreen: '#14ce14',
  brightYellow: '#b5ba00',
  brightBlue: '#0451a5',
  brightMagenta: '#bc05bc',
  brightCyan: '#0598bc',
  brightWhite: '#a5a5a5',
};

/** The app's own background and text, so a tab reads as part of the window. */
function theme(): ITheme {
  const root = document.documentElement;
  const dark = root.classList.contains('dark');
  const css = getComputedStyle(root);
  const token = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  const background = token('--background', dark ? '#24292e' : '#ffffff');
  const foreground = token('--foreground', dark ? '#e2e2e2' : '#1f2328');
  return {
    ...(dark ? DARK_ANSI : LIGHT_ANSI),
    background,
    foreground,
    cursor: foreground,
    cursorAccent: background,
    selectionBackground: dark ? '#58a6ff4d' : '#0969da33',
  };
}

/** Follow the light / dark switch in every open terminal. */
let watchingTheme = false;
function watchTheme() {
  if (watchingTheme) return;
  watchingTheme = true;
  new MutationObserver(() => {
    const next = theme();
    for (const t of terminals.values()) t.setTheme(next);
  }).observe(document.documentElement, { attributes: true, attributeFilter: ['class'] });
}

/** How long a hidden tab keeps its WebGL context, so flicking between tabs costs nothing. */
const GL_IDLE_MS = 30_000;

const FONT =
  "'Cascadia Mono', 'Cascadia Code', Consolas, 'SF Mono', Menlo, Monaco, 'DejaVu Sans Mono', 'Liberation Mono', monospace";

/**
 * A program the pseudo console named its window after - the executable's path
 * on Windows - says nothing a tab label does not already.
 */
const pathTitle = (title: string) =>
  /\.exe$/i.test(title) || /^[a-z]:\\/i.test(title) || title.startsWith('/');

type Opened = { id: number; windowsBuild: number | null };
type Message = ArrayBuffer | { exit: number | null };

class AgentTerminal {
  private readonly host = document.createElement('div');
  private readonly term: Terminal;
  private readonly fit = new FitAddon();
  private readonly resizes: ResizeObserver;
  private opened = false;
  private disposed = false;
  private state: TerminalState = 'starting';
  private title: string | null = null;
  /** Pseudo terminal id while the program runs. */
  private pty: number | null = null;
  /** Bumped on every start, so a stale start or exit cannot touch the next run. */
  private run = 0;
  /** Input waiting for the program: typed while it starts, or behind a write in flight. */
  private pending = '';
  private writing = false;
  private size = { cols: 0, rows: 0 };
  private fitTimer = 0;
  private gl: WebglAddon | null = null;
  private glTimer = 0;

  constructor(
    private readonly id: string,
    private readonly agentId: string,
    private readonly name: string,
    private readonly cwd: string,
    /** Run the CLI's sign-in instead of its prompt. */
    private readonly login = false,
    private readonly onExit?: () => void
  ) {
    this.host.className = 'agent-terminal';
    watchTheme();
    this.term = new Terminal({
      allowProposedApi: true,
      customGlyphs: true,
      cursorBlink: true,
      fontFamily: FONT,
      fontSize: 13,
      lineHeight: 1,
      scrollback: 5000,
      theme: theme(),
      linkHandler: { activate: (_e, uri) => void openUrl(uri).catch(() => {}) },
    });
    this.term.loadAddon(this.fit);
    // Box drawing and the emoji the agents print are two cells wide under Unicode 11.
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = '11';
    this.term.loadAddon(new WebLinksAddon((_e, uri) => void openUrl(uri).catch(() => {})));
    this.term.onData(data => this.input(data));
    this.term.onTitleChange(raw => {
      // Claude Code leads its title with a `✳` (and spinner frames while it
      // works) - next to the tab's own logo that read as two Claude logos.
      const clean = raw.replace(/^(?:[^\x00-\x7F\p{L}\p{N}]|\s)+/u, '').trim();
      const title = clean && !pathTitle(clean) ? clean : null;
      if (title === this.title) return;
      this.title = title;
      updateTab(this.id, { title });
    });
    this.term.attachCustomKeyEventHandler(e => this.key(e));
    this.resizes = new ResizeObserver(() => {
      window.clearTimeout(this.fitTimer);
      this.fitTimer = window.setTimeout(() => this.fitToHost(), 30);
    });
    this.resizes.observe(this.host);
  }

  mount(container: HTMLElement) {
    container.appendChild(this.host);
    if (!this.opened) {
      this.opened = true;
      this.term.open(this.host);
      this.fitToHost();
      void this.start();
    } else {
      this.fitToHost();
      this.term.refresh(0, this.term.rows - 1);
    }
  }

  unmount(container: HTMLElement) {
    if (this.host.parentElement === container) this.host.remove();
  }

  /**
   * On screen: draw with WebGL and take the keyboard. A page gets about sixteen
   * WebGL contexts in all, so a tab out of sight gives its context back once it
   * has stayed hidden a while - its program runs on, and it draws when shown.
   */
  setVisible(visible: boolean) {
    window.clearTimeout(this.glTimer);
    if (!this.opened || this.disposed) return;
    if (!visible) {
      if (this.gl) this.glTimer = window.setTimeout(() => this.dropGl(), GL_IDLE_MS);
      return;
    }
    if (!this.gl) {
      try {
        const gl = new WebglAddon();
        // Dropped anyway (the GPU reset, too many contexts): the DOM renderer takes over.
        gl.onContextLoss(() => this.dropGl());
        this.term.loadAddon(gl);
        this.gl = gl;
      } catch {
        // No WebGL here: xterm's DOM renderer draws instead.
      }
    }
    this.term.focus();
  }

  setTheme(next: ITheme) {
    this.term.options.theme = next;
  }

  dispose() {
    this.disposed = true;
    window.clearTimeout(this.glTimer);
    window.clearTimeout(this.fitTimer);
    this.resizes.disconnect();
    this.stop();
    try {
      this.term.dispose();
    } catch {
      // xterm can throw tearing down a renderer that never drew; the tab is gone either way.
    }
    this.host.remove();
  }

  private dropGl() {
    const gl = this.gl;
    this.gl = null;
    try {
      gl?.dispose();
    } catch {
      // Already torn down with its lost context.
    }
  }

  private setState(state: TerminalState) {
    this.state = state;
    updateTab(this.id, { state });
  }

  private stop() {
    if (this.pty != null) void invoke('terminal_close', { id: this.pty }).catch(() => {});
    this.pty = null;
  }

  private async start() {
    const run = ++this.run;
    this.pending = '';
    this.setState('starting');
    const output = new Channel<Message>();
    output.onmessage = msg => {
      if (this.disposed || run !== this.run) return;
      if (msg instanceof ArrayBuffer) this.term.write(new Uint8Array(msg));
      else this.exited(msg.exit);
    };
    const { cols, rows } = this.term;
    try {
      const opened = await invoke<Opened>('terminal_open', {
        agent: this.agentId,
        cwd: this.cwd,
        cols,
        rows,
        login: this.login,
        output,
      });
      if (this.disposed || run !== this.run) {
        void invoke('terminal_close', { id: opened.id }).catch(() => {});
        return;
      }
      // An instant exit can beat the reply; it already said so.
      if (this.state !== 'starting') return;
      this.pty = opened.id;
      this.size = { cols, rows };
      if (opened.windowsBuild) {
        this.term.options.windowsPty = { backend: 'conpty', buildNumber: opened.windowsBuild };
      }
      this.setState('running');
      this.fitToHost();
      void this.flush();
    } catch (e) {
      if (this.disposed || run !== this.run) return;
      this.term.write(`\x1b[31m${String(e).replace(/\r?\n/g, '\r\n')}\x1b[0m\r\n`);
      this.ended('failed');
    }
  }

  private exited(code: number | null) {
    this.pty = null;
    const how = code ? ` with code ${code}` : '';
    this.term.write(`\r\n\x1b[2m[${this.name} exited${how}]\x1b[0m\r\n`);
    this.ended('exited');
    this.onExit?.();
  }

  private ended(state: 'exited' | 'failed') {
    this.term.write('\x1b[2mPress Enter to start it again, or close this tab.\x1b[0m\r\n');
    this.setState(state);
  }

  private input(data: string) {
    if (this.state === 'exited' || this.state === 'failed') {
      if (data === '\r') {
        this.term.reset();
        this.title = null;
        updateTab(this.id, { title: null });
        void this.start();
      }
      return;
    }
    this.pending += data;
    void this.flush();
  }

  /**
   * One write in flight at a time. Commands run on a thread pool, so two
   * keystrokes sent back to back could otherwise reach the program swapped.
   */
  private async flush() {
    if (this.writing) return;
    this.writing = true;
    try {
      while (this.pending && this.pty != null) {
        const data = this.pending;
        this.pending = '';
        await invoke('terminal_write', { id: this.pty, data }).catch(() => {});
      }
    } finally {
      this.writing = false;
    }
  }

  private fitToHost() {
    if (!this.opened || this.disposed || !this.host.isConnected) return;
    const { width, height } = this.host.getBoundingClientRect();
    // Hidden (another tab is showing): keep the size it had.
    if (width < 1 || height < 1) return;
    try {
      this.fit.fit();
    } catch {
      return;
    }
    const { cols, rows } = this.term;
    if (this.pty == null || (cols === this.size.cols && rows === this.size.rows)) return;
    this.size = { cols, rows };
    void invoke('terminal_resize', { id: this.pty, cols, rows }).catch(() => {});
  }

  private key(e: KeyboardEvent): boolean {
    const mod = (e.ctrlKey || e.metaKey) && !e.altKey;
    const key = e.key.toLowerCase();
    // Shift+Enter is a new line in the prompt, not "send" - what Claude Code's
    // /terminal-setup binds, and Codex reads the same.
    if (e.key === 'Enter' && e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
      if (e.type === 'keydown') {
        e.preventDefault();
        this.input('\x1b\r');
      }
      return false;
    }
    // Ctrl+Tab belongs to the tab row, not the program.
    if (e.key === 'Tab' && e.ctrlKey) return false;
    if (e.type !== 'keydown') return true;
    // Copy when something is selected; otherwise Ctrl+C is the interrupt it always was.
    if (mod && key === 'c' && this.term.hasSelection()) {
      e.preventDefault();
      void navigator.clipboard.writeText(this.term.getSelection()).catch(() => {});
      this.term.clearSelection();
      return false;
    }
    // Leave paste to the browser: xterm turns the paste event into (bracketed) input.
    if (mod && key === 'v') return false;
    return true;
  }
}
