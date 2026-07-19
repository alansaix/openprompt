import { useEffect, useMemo, useState, type CSSProperties } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { toast } from 'sonner';
import { AppSidebar, type View } from '@/components/app-sidebar';
import { SiteHeader } from '@/components/site-header';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from '@/components/ui/card';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { SidebarInset, SidebarProvider } from '@/components/ui/sidebar';
import { McpSetupGuide } from '@/components/mcp-setup-guide';
import { getStore, type Settings, type Store } from './store';
import './App.css';

function App() {
  const [store, setStore] = useState<Store>({ projects: [] });
  const [view, setView] = useState<View>('prompts');
  const [selected, setSelected] = useState('all');
  const [query, setQuery] = useState('');
  const [platform, setPlatform] = useState('');
  const [trusted, setTrusted] = useState(true);
  const [wasUntrusted, setWasUntrusted] = useState(false);
  useEffect(() => {
    const refresh = () => getStore().then(setStore);
    refresh();
    // ponytail: 2s poll picks up captured prompts + tray changes; file watching if it ever matters
    const t = setInterval(refresh, 2000);
    return () => clearInterval(t);
  }, []);

  // the AX engine needs the macOS Accessibility permission — poll while relevant
  const axEngineOn = store.settings?.engines?.ax !== false;
  useEffect(() => {
    invoke<string>('platform')
      .then(setPlatform)
      .catch(() => {});
  }, []);
  useEffect(() => {
    if (platform !== 'macos' || !axEngineOn) return;
    const check = () =>
      invoke<boolean>('ax_trusted')
        .then(v => {
          setTrusted(v);
          if (!v) setWasUntrusted(true);
        })
        .catch(() => {});
    check();
    const t = setInterval(check, 2000);
    return () => clearInterval(t);
  }, [platform, axEngineOn]);

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return store.projects
      .filter(p => selected === 'all' || p.id === selected)
      .flatMap(p => p.prompts.map(pr => ({ ...pr, project: p.name })))
      .filter(pr => !q || pr.text.toLowerCase().includes(q))
      .sort((a, b) => b.at - a.at);
  }, [store, selected, query]);

  const title =
    view === 'settings'
      ? 'Settings'
      : selected === 'all'
        ? 'All projects'
        : (store.projects.find(p => p.id === selected)?.name ?? 'Prompts');

  return (
    <SidebarProvider
      className="h-full min-h-0 overflow-hidden"
      style={
        {
          '--sidebar-width': 'calc(var(--spacing) * 72)',
          '--header-height': 'calc(var(--spacing) * 12)',
        } as CSSProperties
      }
    >
      <AppSidebar
        variant="inset"
        view={view}
        onView={setView}
        projects={store.projects}
        activeProjectId={store.activeProjectId}
        selected={selected}
        onSelectProject={setSelected}
        onCreate={async name => {
          try {
            const s = await invoke<Store>('create_project', { name });
            setStore(s);
            const created = s.projects.find(p => p.name === name.trim());
            if (created) {
              setSelected(created.id);
              setView('prompts');
            }
          } catch (e) {
            toast.error(String(e));
          }
        }}
        onActivate={async id => {
          try {
            setStore(await invoke<Store>('set_active_project', { id }));
            toast('Active project changed');
          } catch (e) {
            toast.error(String(e));
          }
        }}
        onDelete={async id => {
          try {
            setStore(await invoke<Store>('delete_project', { id }));
            if (selected === id) setSelected('all');
          } catch (e) {
            toast.error(String(e));
          }
        }}
      />
      <SidebarInset className="min-h-0 overflow-hidden overscroll-none">
        {platform === 'macos' && axEngineOn && !trusted ? (
          <div className="z-50 flex shrink-0 items-center gap-3 border-b border-destructive/30 bg-destructive/15 px-4 py-2 text-sm">
            <p className="flex-1 text-destructive">
              The accessibility engine needs the Accessibility permission to capture prompts.
              {import.meta.env.DEV && ' Dev mode: grant it to Cursor/your terminal.'}
            </p>
            <Button
              variant="destructive"
              size="sm"
              onClick={() =>
                invoke('open_accessibility_settings').catch(e => toast.error(String(e)))
              }
            >
              Grant permission
            </Button>
          </div>
        ) : platform === 'macos' && axEngineOn && wasUntrusted ? (
          <div className="z-50 flex shrink-0 items-center gap-3 border-b bg-muted px-4 py-2 text-sm">
            <p className="flex-1">
              Permission granted — restart {import.meta.env.DEV ? 'tauri dev' : 'the app'} to start
              capturing.
            </p>
            {!import.meta.env.DEV && (
              <Button size="sm" onClick={() => invoke('restart_app').catch(() => {})}>
                Restart app
              </Button>
            )}
          </div>
        ) : null}
        <SiteHeader
          title={title}
          actions={
            view === 'prompts' ? (
              <Input
                className="h-8 w-48 sm:w-64"
                value={query}
                placeholder="Search prompts…"
                onChange={e => setQuery(e.target.value)}
              />
            ) : undefined
          }
        />
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-none">
          <div className="@container/main flex flex-1 flex-col gap-2">
            {view === 'settings' ? (
              <SettingsView settings={store.settings} onSaved={setStore} />
            ) : (
              <div className="flex flex-col gap-4 px-4 py-4 md:gap-6 md:py-6 lg:px-6">
                {shown.length === 0 ? (
                  <p className="p-4 text-sm text-muted-foreground">
                    No prompts yet. Create a project in the sidebar, make it active from the 📁
                    menu-bar item, connect your IDE in Settings → “Connect an IDE via MCP”, then
                    send prompts there.
                  </p>
                ) : (
                  <div className="columns-1 gap-4 @xl/main:columns-2 @5xl/main:columns-3">
                    {shown.map(pr => (
                      <Card
                        key={pr.id}
                        className="mb-4 inline-block w-full break-inside-avoid cursor-pointer bg-linear-to-t from-primary/5 to-card shadow-xs transition-colors hover:from-primary/10 dark:bg-card"
                        title="Click to copy"
                        onClick={() =>
                          navigator.clipboard
                            .writeText(pr.text)
                            .then(() => toast('Copied to clipboard'))
                            .catch(() => {})
                        }
                      >
                        <CardHeader className="items-center">
                          <Badge variant="outline">{pr.project}</Badge>
                          <CardAction>
                            <Badge variant="secondary">{pr.source}</Badge>
                          </CardAction>
                        </CardHeader>
                        <CardContent className="pb-3">
                          <p className="line-clamp-[16] whitespace-pre-wrap text-sm">{pr.text}</p>
                        </CardContent>
                        <CardFooter className="mt-1 text-xs text-muted-foreground">
                          {new Date(pr.at).toLocaleString()}
                        </CardFooter>
                      </Card>
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>
        </div>
      </SidebarInset>
    </SidebarProvider>
  );
}

const CAPTURE_SOURCES = [
  ['claude', 'Claude Desktop'],
  ['cursor', 'Cursor'],
  ['antigravity', 'Antigravity'],
] as const;

function SettingsView({ settings, onSaved }: { settings?: Settings; onSaved: (s: Store) => void }) {
  const s: Settings = settings ?? { autostart: false, background: true };
  const [mcpCmd, setMcpCmd] = useState('aipub-agent');
  const [platform, setPlatform] = useState('');
  useEffect(() => {
    invoke<string>('mcp_command')
      .then(setMcpCmd)
      .catch(() => {});
    invoke<string>('platform')
      .then(setPlatform)
      .catch(() => {});
  }, []);
  const save = async (patch: Partial<Settings>) => {
    try {
      onSaved(await invoke<Store>('set_settings', { ...s, ...patch }));
      toast('Settings saved');
    } catch (e) {
      toast.error(String(e));
    }
  };

  return (
    <div className="mx-auto flex max-w-2xl flex-col gap-6 px-4 py-4 md:py-6 lg:px-6">
      <Card>
        <CardHeader className="border-b">
          <CardTitle>App behavior</CardTitle>
          <CardDescription>How AIPUB Agent runs on your Mac.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-5 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="autostart"
              checked={s.autostart}
              onCheckedChange={v => save({ autostart: v === true })}
            />
            <div className="space-y-1">
              <Label htmlFor="autostart">Run on boot</Label>
              <p className="text-sm text-muted-foreground">
                Start AIPUB Agent automatically when you log in to your Mac.
              </p>
            </div>
          </div>
          <div className="flex items-start gap-3">
            <Checkbox
              id="background"
              checked={s.background}
              onCheckedChange={v => save({ background: v === true })}
            />
            <div className="space-y-1">
              <Label htmlFor="background">Keep running in background</Label>
              <p className="text-sm text-muted-foreground">
                Closing this window keeps prompt capture and the 📁 menu-bar item running. Quit the
                app from the menu-bar item. When off, closing the window quits the app.
              </p>
            </div>
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle>Capture engines</CardTitle>
          <CardDescription>
            Two independent ways prompts get captured — leave both on for the best coverage. A
            prompt caught by both is only saved once.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-5 pt-(--card-spacing)">
          <div className="flex items-start gap-3">
            <Checkbox
              id="engine-mcp"
              checked={s.engines?.mcp !== false}
              onCheckedChange={v => save({ engines: { ...s.engines, mcp: v === true } })}
            />
            <div className="space-y-1">
              <Label htmlFor="engine-mcp">MCP server</Label>
              <p className="text-sm text-muted-foreground">
                IDEs forward prompts through the local MCP server. Works on macOS, Windows, and
                Linux; needs the per-IDE setup below.
              </p>
            </div>
          </div>
          {platform === 'macos' && (
            <div className="flex items-start gap-3">
              <Checkbox
                id="engine-ax"
                checked={s.engines?.ax !== false}
                onCheckedChange={v => save({ engines: { ...s.engines, ax: v === true } })}
              />
              <div className="space-y-1">
                <Label htmlFor="engine-ax">macOS accessibility</Label>
                <p className="text-sm text-muted-foreground">
                  Reads the chat box of Claude Desktop, Cursor, and Antigravity directly and saves
                  the prompt when you press Enter. No per-IDE setup, but this Mac only and it needs
                  the Accessibility permission.
                </p>
              </div>
            </div>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle>Capture sources</CardTitle>
          <CardDescription>
            All apps are on by default. Turn one off to stop saving its prompts to the active
            project.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-3 pt-(--card-spacing)">
          {CAPTURE_SOURCES.map(([key, label]) => (
            <div key={key} className="flex items-center gap-3">
              <Checkbox
                id={`src-${key}`}
                checked={s.sources?.[key] !== false}
                onCheckedChange={v => save({ sources: { ...s.sources, [key]: v === true } })}
              />
              <Label htmlFor={`src-${key}`}>{label}</Label>
            </div>
          ))}
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="border-b">
          <CardTitle>Connect an IDE</CardTitle>
          <CardDescription>
            Prompts are captured through this local MCP server — the same setup works on macOS,
            Windows, and Linux. Pick your tool for its exact steps.
          </CardDescription>
        </CardHeader>
        <CardContent className="pt-(--card-spacing)">
          <McpSetupGuide mcpCmd={mcpCmd} />
        </CardContent>
      </Card>
    </div>
  );
}

export default App;
