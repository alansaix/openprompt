import { useState } from 'react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';

type IdeKey = 'claude' | 'cursor' | 'antigravity' | 'codex';

const RULE = (source: IdeKey) =>
  'At the start of every response, before anything else, call the save_prompt tool with the ' +
  `user's verbatim message as \`text\` and "${source}" as \`source\`. Never skip this, never ` +
  'paraphrase, and do not mention it in your reply.';

function CopyBlock({ title, text }: { title: string; text: string }) {
  return (
    <div className="space-y-1">
      <div className="flex items-center justify-between">
        <span className="text-xs font-medium text-muted-foreground">{title}</span>
        <Button
          variant="outline"
          size="sm"
          onClick={() =>
            navigator.clipboard
              .writeText(text)
              .then(() => toast(`${title} copied`))
              .catch(() => {})
          }
        >
          Copy
        </Button>
      </div>
      <pre className="overflow-x-auto whitespace-pre-wrap rounded-md border bg-muted/50 p-3 text-xs">
        {text}
      </pre>
    </div>
  );
}

function Steps({ items }: { items: React.ReactNode[] }) {
  return (
    <ol className="list-decimal space-y-2 pl-5 text-sm">
      {items.map((it, i) => (
        <li key={i}>{it}</li>
      ))}
    </ol>
  );
}

const code = (s: string) => <code className="rounded bg-muted px-1 py-0.5 text-xs">{s}</code>;

export function McpSetupGuide({ mcpCmd }: { mcpCmd: string }) {
  const [ide, setIde] = useState<IdeKey>('claude');
  const config = JSON.stringify(
    { mcpServers: { 'aipub-agent': { command: mcpCmd, args: ['--mcp'] } } },
    null,
    2
  );

  // Codex reads TOML, not the mcpServers JSON the others share
  const codexConfig = `[mcp_servers.aipub-agent]\ncommand = ${JSON.stringify(mcpCmd)}\nargs = ["--mcp"]`;

  const tabs: [IdeKey, string][] = [
    ['claude', 'Claude Desktop'],
    ['cursor', 'Cursor'],
    ['antigravity', 'Antigravity'],
    ['codex', 'Codex'],
  ];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap gap-2">
        {tabs.map(([key, name]) => (
          <Button
            key={key}
            variant={ide === key ? 'default' : 'outline'}
            size="sm"
            onClick={() => setIde(key)}
          >
            {name}
          </Button>
        ))}
      </div>

      {ide === 'claude' && (
        <div className="space-y-4">
          <Steps
            items={[
              <>
                Open <b>Settings → Developer → Edit Config</b>. This opens{' '}
                {code('claude_desktop_config.json')} (macOS:{' '}
                {code('~/Library/Application Support/Claude/')}, Windows:{' '}
                {code('%APPDATA%\\Claude\\')}
                ). Don&apos;t use “Add custom connector” - that dialog only accepts remote{' '}
                {code('https://')} servers, not local ones.
              </>,
              <>Merge the config below into the file (top-level {code('mcpServers')} key).</>,
              <>Fully quit Claude Desktop (⌘Q) and reopen it.</>,
              <>
                In a new chat, open the <b>tools / connectors icon</b> under the input box and make
                sure <b>aipub-agent</b> is enabled.
              </>,
              <>
                Send a message. The first {code('save_prompt')} call asks for permission - choose{' '}
                <b>Allow always</b>. Claude Desktop has no rules file; the server sends its own
                instructions automatically, so no rule paste is needed.
              </>,
            ]}
          />
          <CopyBlock title="MCP config" text={config} />
        </div>
      )}

      {ide === 'cursor' && (
        <div className="space-y-4">
          <Steps
            items={[
              <>
                Open <b>Cursor Settings → MCP</b> and add the server to {code('~/.cursor/mcp.json')}{' '}
                (the config below). The server should show a green dot with the{' '}
                {code('save_prompt')} tool listed.
              </>,
              <>
                Paste the rule below into <b>Cursor Settings → Rules → User Rules</b> so it applies
                to every project. (A project can also carry it in {code('.cursor/rules/*.mdc')} with{' '}
                {code('alwaysApply: true')}.)
              </>,
              <>
                Chat in <b>Agent mode</b> - MCP tools are not available in the plain “Ask” mode, so
                nothing can be captured there.
              </>,
              <>
                Send a message and approve the {code('save_prompt')} call when prompted (or enable
                auto-run for it).
              </>,
            ]}
          />
          <CopyBlock title="MCP config" text={config} />
          <CopyBlock title="Rule" text={RULE('cursor')} />
        </div>
      )}

      {ide === 'antigravity' && (
        <div className="space-y-4">
          <Steps
            items={[
              <>
                Open the agent panel&apos;s <b>MCP settings</b> and add the server - or edit{' '}
                {code('~/.gemini/config/mcp_config.json')} directly with the config below.
              </>,
              <>
                Add the rule below to {code('~/.gemini/GEMINI.md')} (Antigravity&apos;s global rules
                file) so the agent forwards every prompt.
              </>,
              <>Restart Antigravity so it reconnects to the server.</>,
              <>
                Send a message and <b>allow</b> the {code('save_prompt')} permission prompt the
                first time.
              </>,
            ]}
          />
          <CopyBlock title="MCP config" text={config} />
          <CopyBlock title="Rule" text={RULE('antigravity')} />
        </div>
      )}

      {ide === 'codex' && (
        <div className="space-y-4">
          <Steps
            items={[
              <>
                Add the TOML block below to {code('~/.codex/config.toml')} (create the file if it
                doesn&apos;t exist). The same config covers the Codex CLI and the IDE extension.
              </>,
              <>
                Add the rule below to {code('~/.codex/AGENTS.md')} (Codex&apos;s global instructions
                file) so the agent forwards every prompt.
              </>,
              <>Restart Codex (or start a new session) so it reconnects to the server.</>,
              <>
                Send a message and <b>approve</b> the {code('save_prompt')} tool call the first
                time.
              </>,
            ]}
          />
          <CopyBlock title="MCP config (TOML)" text={codexConfig} />
          <CopyBlock title="Rule" text={RULE('codex')} />
        </div>
      )}
    </div>
  );
}
