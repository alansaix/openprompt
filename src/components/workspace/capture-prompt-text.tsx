import { segmentPrompt, type PromptBlock } from '@/lib/prompt-format';

/** Captured prompt body: prose keeps its lines, code and paths sit in blocks. */
export function CapturePromptText({ text }: { text: string }) {
  const blocks = segmentPrompt(text);
  return (
    <div className="min-w-0 space-y-2">
      {blocks.map((block, i) => (
        <PromptBlockView key={i} block={block} />
      ))}
    </div>
  );
}

function PromptBlockView({ block }: { block: PromptBlock }) {
  if (block.kind === 'code') {
    return (
      <div className="min-w-0 overflow-hidden rounded-md border bg-background">
        {block.label ? (
          <div className="truncate border-b px-3 py-1.5 font-mono text-xs text-muted-foreground">
            {block.label}
          </div>
        ) : null}
        <pre className="max-h-80 overflow-auto px-3 py-2 font-mono text-xs leading-relaxed whitespace-pre">
          <code>{block.text}</code>
        </pre>
      </div>
    );
  }
  if (block.kind === 'path') {
    return (
      <p className="w-fit max-w-full rounded-md border bg-background px-2 py-1 font-mono text-xs break-all">
        {block.text}
      </p>
    );
  }
  if (block.kind === 'note') {
    return (
      <p className="max-h-24 overflow-y-auto border-l-2 pl-2 text-xs whitespace-pre-wrap text-muted-foreground">
        {block.text}
      </p>
    );
  }
  return <Prose text={block.text} />;
}

function Prose({ text }: { text: string }) {
  const parts = text.split(/(`[^`\n]+`)/g);
  return (
    <p className="whitespace-pre-wrap break-words">
      {parts.map((part, i) =>
        part.length > 2 && part.startsWith('`') && part.endsWith('`') ? (
          <code key={i} className="rounded-sm bg-background px-1 py-0.5 font-mono text-[0.85em]">
            {part.slice(1, -1)}
          </code>
        ) : (
          <span key={i}>{part}</span>
        )
      )}
    </p>
  );
}
