// The chat and the project's agent CLIs as one row of tabs. Each is opened from
// the strip when wanted - the OpenPrompt chat too - and nothing is open at first.

import * as React from 'react';
import { toast } from 'sonner';
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  PlusIcon,
  Settings2Icon,
  WaypointsIcon,
  XIcon,
} from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Spinner } from '@/components/ui/spinner';
import { ActionMenu, sep, type MenuAt, type MenuEntry } from '@/components/workspace/git-actions';
import { AgentLogo } from '@/components/workspace/shared';
import { useAgentStatus } from '@/lib/use-agent-status';
import {
  CHAT_TAB,
  closeChat,
  closeTerminal,
  closeTerminals,
  showTerminal,
  mountTerminal,
  openChat,
  openTerminal,
  setActiveTab,
  subscribeTerminals,
  terminalSnapshot,
  type TerminalTab,
} from '@/lib/terminals';
import { cn } from '@/lib/utils';
import type { AgentRow } from '@/store';

/** The flex gap beside each overflow control (`gap-0.5`). */
const OVERFLOW_GAP_PX = 2;

/**
 * The tab row over the agent pane, and whichever tab is showing beneath it.
 * `chat` is the OpenPrompt chat; terminals keep running behind the other tabs.
 */
export function AgentTabs({
  projectId,
  cwd,
  chat,
  onOpenAgentSettings,
  terminals = true,
  showSettings = false,
  onToggleSettings,
}: {
  projectId: string;
  /** Where a new terminal starts: the project's folder. */
  cwd: string;
  chat: React.ReactNode;
  onOpenAgentSettings: () => void;
  /**
   * Captures uses this pane too. The CLI tabs and their windows belong to the
   * agent view; sessions stay mounted so they are still there on the way back.
   */
  terminals?: boolean;
  /** Agent settings panel, shown in the OpenPrompt chat on the Workbench. */
  showSettings?: boolean;
  onToggleSettings?: () => void;
}) {
  const snap = React.useSyncExternalStore(subscribeTerminals, terminalSnapshot);
  const tabs = React.useMemo(
    () => snap.tabs.filter(t => t.projectId === projectId),
    [snap.tabs, projectId]
  );
  const chatOpen = snap.chats.has(projectId);
  const wanted = snap.active.get(projectId);
  const isOpen = (id: string) => (id === CHAT_TAB ? chatOpen : tabs.some(t => t.id === id));
  // '' is nothing open: the pane offers what can be.
  const active = wanted && isOpen(wanted) ? wanted : chatOpen ? CHAT_TAB : (tabs[0]?.id ?? '');
  const showing = terminals ? active : CHAT_TAB;

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
      {terminals && (
        <TabStrip
          projectId={projectId}
          cwd={cwd}
          tabs={tabs}
          chatOpen={chatOpen}
          active={active}
          onOpenAgentSettings={onOpenAgentSettings}
          showSettings={showSettings}
          onToggleSettings={onToggleSettings}
        />
      )}
      {terminals && !active && (
        <AgentPicker projectId={projectId} cwd={cwd} onOpenAgentSettings={onOpenAgentSettings} />
      )}
      <div
        className={cn(
          'min-h-0 min-w-0 flex-1 flex-col overflow-hidden',
          showing === CHAT_TAB ? 'flex' : 'hidden'
        )}
      >
        {chat}
      </div>
      {tabs.map(t => (
        <TerminalPane key={t.id} id={t.id} visible={terminals && t.id === active} />
      ))}
    </div>
  );
}

/** Lends a terminal its place on screen; the terminal itself outlives this. */
const TerminalPane = React.memo(function TerminalPane({
  id,
  visible,
}: {
  id: string;
  visible: boolean;
}) {
  const ref = React.useRef<HTMLDivElement>(null);
  React.useLayoutEffect(() => {
    const el = ref.current;
    return el ? mountTerminal(id, el) : undefined;
  }, [id]);
  React.useEffect(() => {
    showTerminal(id, visible);
    // Leaving the screen altogether (Settings, another view) counts as hidden.
    return () => showTerminal(id, false);
  }, [id, visible]);
  return (
    <div
      ref={ref}
      role="tabpanel"
      className={cn('relative min-h-0 min-w-0 flex-1 bg-background', !visible && 'hidden')}
    />
  );
});

function TabStrip({
  projectId,
  cwd,
  tabs,
  chatOpen,
  active,
  onOpenAgentSettings,
  showSettings = false,
  onToggleSettings,
}: {
  projectId: string;
  cwd: string;
  tabs: TerminalTab[];
  chatOpen: boolean;
  /** The tab on show; '' when nothing is open. */
  active: string;
  onOpenAgentSettings: () => void;
  showSettings?: boolean;
  onToggleSettings?: () => void;
}) {
  const agents = (useAgentStatus()?.agents ?? []).filter(a => a.cli && !a.blocked);
  const installed = agents.filter(a => a.cliFound);
  const listRef = React.useRef<HTMLDivElement>(null);
  const [menu, setMenu] = React.useState<{ at: MenuAt; entries: MenuEntry[] } | null>(null);
  const count = tabs.length + (chatOpen ? 1 : 0);
  const edges = useOverflow(listRef, count, active);
  const overflowing = edges.overflowing;

  const launch = (a: AgentRow) => openTerminal({ projectId, agentId: a.id, label: a.label, cwd });
  const select = React.useCallback((id: string) => setActiveTab(projectId, id), [projectId]);
  const scroll = (dir: -1 | 1) => {
    const list = listRef.current;
    list?.scrollBy({ left: dir * list.clientWidth * 0.8, behavior: 'smooth' });
  };

  // Keep the tab on show in view when the row scrolls: after it opens or is
  // picked, and when the pane narrows around it.
  React.useEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const reveal = () =>
      list
        .querySelector<HTMLElement>('[aria-selected="true"]')
        ?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
    reveal();
    const resizes = new ResizeObserver(reveal);
    resizes.observe(list);
    return () => resizes.disconnect();
  }, [active, count]);

  // Ctrl+Tab / Ctrl+Shift+Tab walk the row, the chat included, as in Windows
  // Terminal - while this pane is the one on screen.
  React.useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Tab' || !e.ctrlKey || e.altKey || e.metaKey) return;
      if (!listRef.current?.offsetParent) return;
      e.preventDefault();
      const order = [...(chatOpen ? [CHAT_TAB] : []), ...tabs.map(t => t.id)];
      if (!order.length) return;
      const at = Math.max(0, order.indexOf(active));
      select(order[(at + (e.shiftKey ? -1 : 1) + order.length) % order.length]!);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [tabs, chatOpen, active, select]);

  /** Right-click on a terminal tab, or on the chat (`null`), which has no neighbours to close. */
  const openMenu = (e: React.MouseEvent, id: string | null) => {
    e.preventDefault();
    const ids = tabs.map(t => t.id);
    const at = id ? ids.indexOf(id) : -1;
    const closeAll: MenuEntry = {
      label: 'Close all terminals',
      destructive: true,
      disabled: !ids.length,
      onSelect: () => closeTerminals(ids),
    };
    const entries: MenuEntry[] = id
      ? [
          { label: 'Close', icon: XIcon, hint: 'Middle-click', onSelect: () => closeTerminal(id) },
          {
            label: 'Close other tabs',
            disabled: ids.length < 2,
            onSelect: () => {
              closeTerminals(ids.filter(x => x !== id));
              select(id);
            },
          },
          {
            label: 'Close tabs to the right',
            disabled: at === ids.length - 1,
            onSelect: () => closeTerminals(ids.slice(at + 1)),
          },
          sep,
          closeAll,
        ]
      : [
          {
            label: 'Close',
            icon: XIcon,
            hint: 'Middle-click',
            onSelect: () => closeChat(projectId),
          },
          sep,
          closeAll,
        ];
    setMenu({ at: { x: e.clientX, y: e.clientY }, entries });
  };

  return (
    <div
      data-tab-strip
      className="@container relative flex h-10 shrink-0 items-end gap-1 bg-muted/60 px-1.5"
    >
      {/* The rule under the row; the active tab paints over it to join its pane. */}
      <div aria-hidden className="pointer-events-none absolute inset-x-0 bottom-0 h-px bg-border" />
      <div
        role="tablist"
        aria-label="Agent tabs"
        className="relative flex min-w-0 flex-1 items-end gap-0.5"
      >
        {overflowing && (
          <RowButton
            data-overflow-control
            label="Scroll tabs left"
            disabled={!edges.left}
            onClick={() => scroll(-1)}
          >
            <ChevronLeftIcon className="size-4" />
          </RowButton>
        )}
        <div
          ref={listRef}
          // A plain wheel scrolls the row sideways; it has no other way to move.
          onWheel={e => {
            if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) e.currentTarget.scrollLeft += e.deltaY;
          }}
          className="flex min-w-0 flex-1 items-end gap-0.5 overflow-x-auto overscroll-x-contain [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
        >
          {/* Opened and closed like the terminals beside it, from the strip. */}
          {chatOpen && (
            <Tab
              selected={active === CHAT_TAB}
              icon={<AgentLogo id="openprompt" />}
              label="OpenPrompt"
              title="OpenPrompt chat - your connected agents, working together"
              onSelect={() => select(CHAT_TAB)}
              onClose={() => closeChat(projectId)}
              onContextMenu={e => openMenu(e, null)}
            />
          )}
          {tabs.map(t => (
            <Tab
              key={t.id}
              selected={active === t.id}
              icon={<TabIcon tab={t} />}
              label={t.title ?? t.label}
              title={tabTitle(t)}
              ended={t.state === 'exited' || t.state === 'failed'}
              onSelect={() => select(t.id)}
              onClose={() => closeTerminal(t.id)}
              onContextMenu={e => openMenu(e, t.id)}
            />
          ))}
        </div>
        {overflowing && (
          <RowButton
            data-overflow-control
            label="Scroll tabs right"
            disabled={!edges.right}
            onClick={() => scroll(1)}
          >
            <ChevronRightIcon className="size-4" />
          </RowButton>
        )}
      </div>

      <div className="relative flex shrink-0 items-center gap-0.5 self-center">
        {overflowing && (
          <DropdownMenu>
            <DropdownMenuTrigger render={<RowButton data-overflow-control label="All tabs" />}>
              <ChevronDownIcon className="size-4" />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-72">
              <DropdownMenuGroup>
                <DropdownMenuLabel>
                  {tabs.length === 1 ? '1 terminal' : `${tabs.length} terminals`}
                </DropdownMenuLabel>
                {chatOpen && (
                  <DropdownMenuItem onClick={() => select(CHAT_TAB)}>
                    <AgentLogo id="openprompt" />
                    <span className="min-w-0 flex-1 truncate">OpenPrompt</span>
                    {active === CHAT_TAB && <CheckIcon className="size-3.5" />}
                  </DropdownMenuItem>
                )}
                {tabs.map(t => (
                  <DropdownMenuItem key={t.id} title={tabTitle(t)} onClick={() => select(t.id)}>
                    <TabIcon tab={t} />
                    <span className="min-w-0 flex-1 truncate">{t.title ?? t.label}</span>
                    {t.id === active && <CheckIcon className="size-3.5" />}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuGroup>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                variant="destructive"
                onClick={() => closeTerminals(tabs.map(t => t.id))}
              >
                Close all terminals
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        {/* One click per installed agent, the OpenPrompt chat first - while nothing
            is open. Once a tab is, the row is its tabs, settings and +, which lists
            every one of these anyway. */}
        <div className={cn('items-center gap-0.5', count ? 'hidden' : 'flex')}>
          <button
            type="button"
            className="flex h-7 items-center gap-1.5 rounded-md px-1.5 text-sm text-muted-foreground outline-none transition-colors hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
            title="Open the OpenPrompt chat"
            aria-label="Open the OpenPrompt chat"
            onClick={() => openChat(projectId)}
          >
            <AgentLogo id="openprompt" />
            <span className="hidden @2xl:inline">OpenPrompt</span>
          </button>
          {installed.map(a => (
            <button
              key={a.id}
              type="button"
              className="flex h-7 items-center gap-1.5 rounded-md px-1.5 text-sm text-muted-foreground outline-none transition-colors hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
              title={`Open ${a.label} in a new terminal tab`}
              aria-label={`Open ${a.label} in a new terminal tab`}
              onClick={() => launch(a)}
            >
              <AgentLogo id={a.id} />
              {/* Names while the row is empty; once tabs need the room, the marks alone. */}
              <span className="hidden @2xl:inline">{a.label}</span>
            </button>
          ))}
        </div>
        {onToggleSettings && (
          <button
            type="button"
            data-agent-panel-toggle
            title={showSettings ? 'Hide agent settings' : 'Agent settings'}
            aria-pressed={showSettings}
            aria-expanded={showSettings}
            className={cn(
              'flex size-7 items-center justify-center rounded-md outline-none hover:bg-background focus-visible:ring-2 focus-visible:ring-ring/50',
              showSettings
                ? 'bg-background text-foreground'
                : 'text-muted-foreground hover:text-foreground'
            )}
            onClick={() => {
              // Settings live in the OpenPrompt chat, not on a CLI terminal.
              if (active !== CHAT_TAB) openChat(projectId);
              if (active !== CHAT_TAB && showSettings) return;
              onToggleSettings();
            }}
          >
            <Settings2Icon className="size-4" />
          </button>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger render={<RowButton label="Open the chat or an agent" />}>
            <PlusIcon className="size-4" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-64">
            <DropdownMenuGroup>
              <DropdownMenuLabel>Open</DropdownMenuLabel>
              <DropdownMenuItem onClick={() => openChat(projectId)}>
                <AgentLogo id="openprompt" />
                <span className="min-w-0 flex-1 truncate">OpenPrompt chat</span>
              </DropdownMenuItem>
            </DropdownMenuGroup>
            <DropdownMenuSeparator />
            <DropdownMenuGroup>
              <DropdownMenuLabel>New terminal</DropdownMenuLabel>
              {agents.length === 0 ? (
                <DropdownMenuItem disabled>Checking which agents are installed…</DropdownMenuItem>
              ) : (
                agents.map(a => (
                  <DropdownMenuItem
                    key={a.id}
                    title={a.cliFound ? undefined : a.install}
                    onClick={() => (a.cliFound ? launch(a) : copyInstall(a))}
                  >
                    <AgentLogo id={a.id} className={a.cliFound ? '' : 'opacity-50 grayscale'} />
                    <span className="min-w-0 flex-1 truncate">{a.label}</span>
                    {!a.cliFound && (
                      <span className="shrink-0 text-xs text-muted-foreground">Not installed</span>
                    )}
                  </DropdownMenuItem>
                ))
              )}
            </DropdownMenuGroup>
            <DropdownMenuSeparator />
            <DropdownMenuItem onClick={onOpenAgentSettings}>
              <WaypointsIcon className="size-3.5 shrink-0" />
              Connect to OpenPrompt
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>

      {menu && <ActionMenu at={menu.at} entries={menu.entries} onClose={() => setMenu(null)} />}
    </div>
  );
}

/**
 * Nothing open in the agent view: the same choices as the strip, with room to
 * say what each one is. The chat is one of them, not a tab that is always there.
 */
function AgentPicker({
  projectId,
  cwd,
  onOpenAgentSettings,
}: {
  projectId: string;
  cwd: string;
  onOpenAgentSettings: () => void;
}) {
  const status = useAgentStatus();
  const installed = (status?.agents ?? []).filter(a => a.cli && !a.blocked && a.cliFound);
  const rows: { id: string; label: string; hint: string; open: () => void }[] = [
    {
      id: 'openprompt',
      label: 'OpenPrompt chat',
      hint: 'Your connected agents, working together',
      open: () => openChat(projectId),
    },
    ...installed.map(a => ({
      id: a.id,
      label: a.label,
      hint: `${a.cli} in a terminal tab`,
      open: () => openTerminal({ projectId, agentId: a.id, label: a.label, cwd }),
    })),
  ];
  return (
    <div className="flex min-h-0 flex-1 items-center justify-center overflow-y-auto p-6">
      <div className="w-full max-w-sm">
        <p className="text-sm font-medium">Open an agent</p>
        <p className="pt-1 text-sm text-muted-foreground">
          Chat with your agents in OpenPrompt, or run one on its own in a terminal.
        </p>
        <div className="mt-4 divide-y overflow-hidden rounded-lg border">
          {rows.map(r => (
            <button
              key={r.id}
              type="button"
              className="flex w-full items-center gap-3 px-3 py-2.5 text-left outline-none transition-colors hover:bg-muted/60 focus-visible:bg-muted/60"
              onClick={r.open}
            >
              <AgentLogo id={r.id} />
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate text-sm">{r.label}</span>
                <span className="truncate text-xs text-muted-foreground">{r.hint}</span>
              </span>
            </button>
          ))}
        </div>
        {status && installed.length === 0 && (
          <button
            type="button"
            className="pt-3 text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
            onClick={onOpenAgentSettings}
          >
            No agent CLI installed yet - install one in Settings
          </button>
        )}
      </div>
    </div>
  );
}

/**
 * Whether the tabs overflow the row, and which ends have tabs past them. Judged
 * against the room the row would have without its overflow controls, so closing
 * tabs takes the controls away as soon as the rest would fit.
 */
function useOverflow(ref: React.RefObject<HTMLDivElement | null>, count: number, active: string) {
  const [edges, setEdges] = React.useState({ overflowing: false, left: false, right: false });
  React.useEffect(() => {
    const list = ref.current;
    if (!list) return;
    const measure = () => {
      let controls = 0;
      list
        .closest('[data-tab-strip]')
        ?.querySelectorAll<HTMLElement>('[data-overflow-control]')
        .forEach(c => (controls += c.offsetWidth + OVERFLOW_GAP_PX));
      const overflowing = list.scrollWidth - 1 > list.clientWidth + controls;
      const left = overflowing && list.scrollLeft > 1;
      const right = overflowing && list.scrollLeft + list.clientWidth < list.scrollWidth - 1;
      setEdges(e =>
        e.overflowing === overflowing && e.left === left && e.right === right
          ? e
          : { overflowing, left, right }
      );
    };
    measure();
    list.addEventListener('scroll', measure, { passive: true });
    // The row and each tab: a tab narrows or widens as the one on show changes.
    const resizes = new ResizeObserver(measure);
    resizes.observe(list);
    for (const tab of list.children) resizes.observe(tab);
    return () => {
      list.removeEventListener('scroll', measure);
      resizes.disconnect();
    };
  }, [ref, count, active]);
  return edges;
}

/** A small square control in the tab row that leaves focus where it was. */
function RowButton({
  label,
  className,
  ...props
}: React.ComponentProps<'button'> & { label: string }) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      className={cn(
        'flex size-7 shrink-0 items-center justify-center self-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-30',
        className
      )}
      onMouseDown={e => e.preventDefault()}
      {...props}
    />
  );
}

function TabIcon({ tab }: { tab: TerminalTab }) {
  if (tab.state === 'starting') return <Spinner className="size-4 shrink-0 opacity-60" />;
  return <AgentLogo id={tab.agentId} className={tab.state !== 'running' ? 'opacity-50' : ''} />;
}

function tabTitle(t: TerminalTab) {
  const ended =
    t.state === 'exited' ? ' (exited)' : t.state === 'failed' ? ' (failed to start)' : '';
  return (t.title && t.title !== t.label ? `${t.label} - ${t.title}` : t.label) + ended;
}

/** Not installed: hand over the one command that fixes it. */
function copyInstall(a: AgentRow) {
  void navigator.clipboard
    .writeText(a.install)
    .then(() =>
      toast(`${a.label} isn't installed - install command copied`, { description: a.install })
    )
    .catch(() => toast(`${a.label} isn't installed`, { description: a.install }));
}

function Tab({
  selected,
  icon,
  label,
  title,
  ended = false,
  onSelect,
  onClose,
  onContextMenu,
}: {
  selected: boolean;
  icon: React.ReactNode;
  label: string;
  title: string;
  ended?: boolean;
  onSelect: () => void;
  onClose?: () => void;
  onContextMenu: (e: React.MouseEvent) => void;
}) {
  return (
    <div
      role="tab"
      aria-selected={selected}
      tabIndex={selected ? 0 : -1}
      title={title}
      className={cn(
        'group relative flex h-8 cursor-default select-none items-center gap-2 rounded-t-md border border-b-0 text-sm outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/50',
        // Terminal tabs narrow as more open - the one on show stays readable,
        // the rest go down to their mark - and past that the row scrolls.
        onClose
          ? cn(
              '@container/tab flex-[0_1_11rem] justify-center overflow-hidden pr-1 pl-2.5 @min-[4rem]/tab:justify-start',
              selected ? 'min-w-28' : 'min-w-10'
            )
          : 'shrink-0 pr-3 pl-2.5',
        selected
          ? 'z-10 border-border bg-background text-foreground'
          : 'border-transparent text-muted-foreground hover:bg-background/60 hover:text-foreground'
      )}
      onPointerDown={e => {
        if (e.button === 0) onSelect();
      }}
      // A click leaves focus in the terminal it just brought forward, and a
      // middle click closes (as in a browser or Windows Terminal) instead of autoscrolling.
      onMouseDown={e => {
        if (e.button === 0 || e.button === 1) e.preventDefault();
      }}
      onAuxClick={e => {
        if (e.button === 1 && onClose) {
          e.preventDefault();
          onClose();
        }
      }}
      onContextMenu={onContextMenu}
      onKeyDown={e => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onSelect();
        }
      }}
    >
      {icon}
      <span
        className={cn(
          'min-w-0 flex-1 truncate',
          ended && 'opacity-60',
          onClose && 'hidden @min-[4rem]/tab:block'
        )}
      >
        {label}
      </span>
      {onClose && (
        <button
          type="button"
          aria-label={`Close ${label}`}
          title="Close tab"
          className={cn(
            'size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50',
            // Behind the pointer on the others, and only where there is room for it.
            selected ? 'flex' : 'hidden @min-[5.5rem]/tab:group-hover:flex'
          )}
          onPointerDown={e => e.stopPropagation()}
          onClick={e => {
            e.stopPropagation();
            onClose();
          }}
        >
          <XIcon className="size-3.5" />
        </button>
      )}
    </div>
  );
}
